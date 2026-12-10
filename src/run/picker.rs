//! The stage picker: `--from` with no stage lists the stages, and the operator picks where
//! the run starts. It runs before the runner exists, so cancelling it starts no preflight
//! and writes no journal.

use std::io::{IsTerminal as _, Write as _};
use std::time::Duration;

use super::process::Signals;
use super::{ARMING, Ending, Stop, print_stop, read_key_armed};
use crate::ir::Program;
use crate::theme::Theme;

/// A key the picker acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Up,
    Down,
    Start,
    Quit,
}

fn key(bytes: &[u8]) -> Option<(Key, &'static str)> {
    match bytes {
        [0x1b, b'[' | b'O', b'A', ..] | [b'k' | b'K', ..] => Some((Key::Up, "")),
        [0x1b, b'[' | b'O', b'B', ..] | [b'j' | b'J', ..] => Some((Key::Down, "")),
        [b'\r' | b'\n', ..] => Some((Key::Start, "")),
        [b'q' | b'Q', ..] | [0x1b] => Some((Key::Quit, "")),
        _ => None,
    }
}

/// The values a run starting at `stage` may ask for: what earlier stages would have made,
/// less the names given on the command line. A stage that a skip or a guard leaves out may
/// ask for fewer.
pub fn may_ask(program: &Program, stage: usize, given: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for reference in program.from_blockers(stage) {
        let name = &program.sym(reference.sym).name;
        if !given.contains(&name.as_str()) && !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// The picker's lines with `at` highlighted: a row per stage, what the highlighted start may
/// ask for, and the prompt last, where the cursor waits.
fn lines(program: &Program, at: usize, given: &[&str], theme: Theme) -> Vec<String> {
    let mut out = Vec::new();
    let width = program.stages.len().to_string().len();
    // A column of check counts, when the wizard has checks: where its QA steps are.
    let counts: Vec<usize> = program.stages.iter().map(super::checks::count).collect();
    let titles = program
        .stages
        .iter()
        .map(|s| s.title.chars().count())
        .max()
        .unwrap_or(0);
    for (stage, checks) in program.stages.iter().zip(&counts) {
        let count = match (counts.iter().any(|n| *n > 0), checks) {
            (false, _) | (true, 0) => String::new(),
            (true, 1) => "  1 check".to_string(),
            (true, n) => format!("  {n} checks"),
        };
        let pad = titles - stage.title.chars().count();
        let row = format!(
            "{:>width$}  {}{}",
            stage.number,
            stage.title,
            if count.is_empty() {
                String::new()
            } else {
                format!("{}{count}", " ".repeat(pad))
            }
        );
        if stage.number == at {
            out.push(theme.lines(&format!("❯ {row}")));
        } else {
            out.push(theme.faint(&format!("  {row}")));
        }
    }
    let needs = may_ask(program, at, given);
    let needs = if needs.is_empty() {
        "asks for nothing from earlier stages".to_string()
    } else {
        format!("may ask for: {}", needs.join(", "))
    };
    out.push(theme.faint(&format!("  {needs}")));
    out.push(theme.lines("? Start at which stage? [↑↓ move · ↵ start here · q quit] "));
    out
}

/// Lets the operator pick the stage a run starts at. Returns its number, or how the run
/// ends when the operator quits or the picker cannot show.
///
/// # Errors
///
/// Returns the ending, after printing why, when there is no terminal, or the operator quits
/// or interrupts.
pub fn pick_stage(program: &Program, given: &[&str], theme: Theme) -> Result<usize, Ending> {
    let fail = |stop: Stop| {
        print_stop(theme, &stop, None);
        stop.ending
    };
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(fail(
            Stop::failed("--from needs a stage without a terminal")
                .detail("give the stage's title or number: --from <stage>"),
        ));
    }
    if program.stages.is_empty() {
        return Err(fail(Stop::failed("the wizard has no stages to start at")));
    }
    let signals = Signals::install()
        .map_err(|e| fail(Stop::failed(format!("cannot watch for signals: {e}"))))?;
    let mut at = 1;
    let mut arming = ARMING;
    let mut drawn = 0;
    loop {
        let shown = lines(program, at, given, theme);
        let mut frame = if drawn > 0 {
            format!("\x1b[{drawn}A\x1b[J")
        } else {
            String::new()
        };
        frame.push_str(&shown.join("\n"));
        print!("{frame}");
        let _ = std::io::stdout().flush();
        // The cursor waits on the last line, and the reader ends each key with a newline, so
        // the frame's first line is this many lines up.
        drawn = shown.len();
        let (pressed, _) = read_key_armed(&signals, "", "", arming, key).map_err(fail)?;
        arming = Duration::ZERO;
        match pressed {
            Key::Up => {
                at = if at == 1 {
                    program.stages.len()
                } else {
                    at - 1
                }
            }
            Key::Down => {
                at = if at == program.stages.len() {
                    1
                } else {
                    at + 1
                }
            }
            Key::Start => {
                print!("\x1b[{drawn}A\x1b[J");
                println!(
                    "{}",
                    theme.lines(&format!(
                        "? Start at which stage? {} \"{}\"",
                        at,
                        program.stages[at - 1].title
                    ))
                );
                return Ok(at);
            }
            Key::Quit => {
                print!("\x1b[{drawn}A\x1b[J");
                return Err(fail(Stop::cancelled("no stage picked")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_start_and_quit() {
        assert_eq!(key(b"\x1b[A").map(|k| k.0), Some(Key::Up));
        assert_eq!(key(b"j").map(|k| k.0), Some(Key::Down));
        assert_eq!(key(b"\r").map(|k| k.0), Some(Key::Start));
        assert_eq!(key(b"\x1b").map(|k| k.0), Some(Key::Quit));
        assert_eq!(key(b"x"), None);
    }
}

//! `korin fmt`: canonical layout for `.korin` files.
//!
//! The formatter works line by line, so comments survive. It re-indents each block to two
//! spaces per level, trims trailing whitespace, keeps at most one blank line in a row, puts one
//! blank line before every top-level `preflight`, `stage` and `define`, and aligns the `=` in a
//! run of `capture` lines, and in a run of `expect` lines, at the same depth.
//!
//! Inside a line, it collapses each run of spaces and tabs to one space, and leaves one space
//! before a trailing comment. A change must never change what the file means, so each
//! collapse is kept only when the file still parses to the same tree, spans aside. That keeps
//! the inside of strings, regexes and jq filters as written. Comment text is never touched.

use crate::parser::{scan_line, span_blind};

/// Whether a file is a wizard: its first line of code is `korin <version>`. Comments may come
/// before it. Any other file is a module.
pub fn is_wizard(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .is_some_and(|l| l.split_whitespace().next() == Some("korin") && l.len() > "korin".len())
}

/// Formats a file that already parses.
pub fn format(text: &str) -> String {
    let wizard = is_wizard(text);
    let raw: Vec<&str> = text.lines().map(str::trim_end).collect();
    let Some(original) = span_blind(text, wizard) else {
        return layout(&raw.iter().map(|l| (*l).to_string()).collect::<Vec<_>>());
    };
    let same = |lines: &[String]| span_blind(&join(lines), wizard).as_ref() == Some(&original);
    let gaps: Vec<Vec<Gap>> = raw.iter().map(|line| line_gaps(line)).collect();

    // Most files are safe as a whole: one check.
    let all: Vec<String> = raw
        .iter()
        .zip(&gaps)
        .map(|(line, gaps)| apply(line, gaps))
        .collect();
    let formatted = layout(&all);
    if span_blind(&formatted, wizard).as_ref() == Some(&original) {
        return formatted;
    }

    // Otherwise check each changed line, and inside a line that fails, each gap. Lines do
    // not interact in the grammar, so each is checked against the original on its own.
    let mut kept: Vec<String> = raw.iter().map(|l| (*l).to_string()).collect();
    for (index, line_gaps) in gaps.iter().enumerate() {
        if line_gaps.is_empty() {
            continue;
        }
        let mut trial = kept.clone();
        trial[index] = apply(raw[index], line_gaps);
        if same(&trial) {
            kept = trial;
            continue;
        }
        let mut good: Vec<Gap> = Vec::new();
        for gap in line_gaps {
            let mut trial = kept.clone();
            trial[index] = apply(raw[index], &[*gap]);
            if same(&trial) {
                good.push(*gap);
            }
        }
        kept[index] = apply(raw[index], &good);
    }
    let formatted = layout(&kept);
    if span_blind(&formatted, wizard).as_ref() == Some(&original) {
        formatted
    } else {
        // The layout alone changed the tree: keep every line's own spacing.
        layout(&raw.iter().map(|l| (*l).to_string()).collect::<Vec<_>>())
    }
}

fn join(lines: &[String]) -> String {
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// A run of whitespace in a line that may collapse to one space: its byte range in the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Gap {
    start: usize,
    end: usize,
}

/// The gaps in one line, as byte ranges of the line itself (indent included). A gap is a run
/// of unescaped spaces and tabs before the comment, other than a single space. The run
/// before a trailing comment is a gap too, since it becomes one space.
fn line_gaps(line: &str) -> Vec<Gap> {
    let indent = line.len() - line.trim_start().len();
    let content = &line[indent..];
    if content.is_empty() || content.starts_with('#') {
        return Vec::new();
    }
    let scan = scan_line(content);
    let code = &content[..scan.comment.unwrap_or(content.len())];
    let mut gaps = Vec::new();
    let mut start: Option<usize> = None;
    let close = |from: usize, to: usize, gaps: &mut Vec<Gap>| {
        if &code[from..to] != " " {
            gaps.push(Gap {
                start: indent + from,
                end: indent + to,
            });
        }
    };
    for (index, ch) in code.char_indices() {
        let blank = (ch == ' ' || ch == '\t') && !scan.escaped.contains(&index);
        match (blank, start) {
            (true, None) => start = Some(index),
            (false, Some(from)) => {
                close(from, index, &mut gaps);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        close(from, code.len(), &mut gaps);
    }
    gaps
}

/// The line with each gap replaced by one space.
fn apply(line: &str, gaps: &[Gap]) -> String {
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for gap in gaps {
        out.push_str(&line[at..gap.start]);
        out.push(' ');
        at = gap.end;
    }
    out.push_str(&line[at..]);
    out
}

/// Indentation, blank lines and `=` alignment, on lines whose inner spacing is settled.
fn layout(raw: &[String]) -> String {
    let raw: Vec<&str> = raw.iter().map(|l| l.trim_end()).collect();
    let indents: Vec<Option<usize>> = raw
        .iter()
        .map(|line| {
            let content = line.trim_start();
            (!content.is_empty() && !content.starts_with('#')).then(|| line.len() - content.len())
        })
        .collect();

    // Depth of each code line, from the stack of enclosing indents.
    let mut depths: Vec<Option<usize>> = vec![None; raw.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (index, indent) in indents.iter().enumerate() {
        let Some(indent) = *indent else { continue };
        while stack.last().is_some_and(|top| *top > indent) {
            stack.pop();
        }
        if stack.last() != Some(&indent) {
            stack.push(indent);
        }
        depths[index] = Some(stack.len() - 1);
    }
    // A comment takes the depth of the next code line.
    let mut next = 0;
    for index in (0..raw.len()).rev() {
        match depths[index] {
            Some(depth) => next = depth,
            None if !raw[index].trim().is_empty() => depths[index] = Some(next),
            None => {}
        }
    }

    let mut lines: Vec<String> = Vec::new();
    for (index, line) in raw.iter().enumerate() {
        let content = line.trim();
        if content.is_empty() {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let depth = depths[index].unwrap_or(0);
        let top_block = depth == 0
            && (content.starts_with("stage ")
                || content.starts_with("define ")
                || content == "preflight"
                || content.starts_with("preflight "));
        if top_block && lines.last().is_some_and(|l| !l.is_empty()) {
            // Keep a comment that introduces the block attached to it.
            let mut insert_at = lines.len();
            while insert_at > 0 && lines[insert_at - 1].starts_with('#') {
                insert_at -= 1;
            }
            if insert_at > 0 && !lines[insert_at - 1].is_empty() {
                lines.insert(insert_at, String::new());
            }
        }
        lines.push(format!("{}{}", "  ".repeat(depth), capture_spaces(content)));
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    align_captures(&mut lines);
    join(&lines)
}

/// The keywords whose lines are `<keyword> <name> = <value>`, aligned at the `=` in a run.
const ASSIGNS: [&str; 2] = ["capture ", "expect "];

/// Writes a capture or expect line as `<keyword> <name> = <value>`, so alignment starts from
/// a clean slate. The name holds no `=`, so the line's first `=` is its assignment.
fn capture_spaces(content: &str) -> String {
    for keyword in ASSIGNS {
        if let Some(rest) = content.strip_prefix(keyword)
            && let Some((name, value)) = rest.split_once('=')
        {
            return format!("{keyword}{} = {}", name.trim(), value.trim());
        }
    }
    content.to_string()
}

/// A capture or expect line's keyword, and where its assignment `=` is: its first `=`, as
/// [`capture_spaces`] wrote it.
fn assignment(line: &str) -> Option<(&'static str, usize)> {
    let content = line.trim_start();
    let keyword = ASSIGNS.into_iter().find(|k| content.starts_with(k))?;
    let at = line.find('=')?;
    line[..at].ends_with(' ').then(|| (keyword, at - 1))
}

/// Aligns the `=` in each run of capture lines, and in each run of expect lines, at one
/// depth.
fn align_captures(lines: &mut [String]) {
    let mut start = 0;
    while start < lines.len() {
        let indent = |l: &str| l.len() - l.trim_start().len();
        let Some((keyword, _)) = assignment(&lines[start]) else {
            start += 1;
            continue;
        };
        let depth = indent(&lines[start]);
        let mut end = start;
        while end < lines.len()
            && assignment(&lines[end]).is_some_and(|(k, _)| k == keyword)
            && indent(&lines[end]) == depth
        {
            end += 1;
        }
        let width = lines[start..end]
            .iter()
            .filter_map(|l| assignment(l).map(|(_, at)| at))
            .max()
            .unwrap_or(0);
        for line in &mut lines[start..end] {
            if let Some((_, at)) = assignment(line) {
                let (head, tail) = line.split_at(at);
                *line = format!("{head:width$}{tail}");
            }
        }
        start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::{format, is_wizard};
    use crate::parser::span_blind;

    /// A wizard with one stage whose body is `body`, each line indented two spaces.
    fn wizard(body: &[&str]) -> String {
        let mut out = String::from("korin 1\ntitle \"t\"\n\nparam name required\n\nstage \"a\"\n");
        for line in body {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    /// Formats `input`, checks the result means the same and formats to itself, and returns it.
    fn formatted(input: &str) -> String {
        let out = format(input);
        assert_eq!(
            span_blind(&out, is_wizard(input)),
            span_blind(input, is_wizard(input)),
            "formatting changed the meaning of:\n{input}\ninto:\n{out}"
        );
        assert!(
            span_blind(input, is_wizard(input)).is_some(),
            "fixture does not parse:\n{input}"
        );
        assert_eq!(format(&out), out, "formatting is idempotent");
        out
    }

    #[test]
    fn spaces_inside_a_line_collapse_outside_strings_and_comments() {
        let input = wizard(&[
            "read  echo   a\tb",
            "note \"two  spaces\"",
            "read echo   \"x  y\"   # a  comment",
            "note \"3..5\"",
        ])
        .replace("title \"t\"", "title \"t\"\ngates      mutating");
        let expected = wizard(&[
            "read echo a b",
            "note \"two  spaces\"",
            "read echo \"x  y\" # a  comment",
            "note \"3..5\"",
        ])
        .replace("title \"t\"", "title \"t\"\ngates mutating");
        assert_eq!(formatted(&input), expected);
    }

    #[test]
    fn a_regex_keeps_its_spaces_however_it_is_written() {
        let lines = [
            "when name ~ /a  b/",
            "  note \"x\"",
            "when name~/a  b/",
            "  note \"x\"",
            "when name~ /a  b/",
            "  note \"x\"",
            "read echo x",
            "  expect hit = stdout~/a  b/",
            "  capture n = regex/a  b/",
            "  capture m = regex /a\\/  b/",
        ];
        let input = wizard(&lines);
        assert_eq!(formatted(&input), input);
    }

    #[test]
    fn the_guard_keeps_what_the_scanner_misreads() {
        // `regex /tmp` looks like a regex to the scanner; the quote after it still holds.
        let quoted = wizard(&["read echo regex /tmp \"x/y  z\""]);
        assert_eq!(formatted(&quoted), quoted);
        // ... and a separator after it still collapses.
        let input = wizard(&["read echo regex /tmp   next"]);
        assert_eq!(formatted(&input), wizard(&["read echo regex /tmp next"]));
    }

    #[test]
    fn jq_filter_text_stays_as_written() {
        let input = wizard(&[
            "read echo x",
            "  expect gone = exit 1",
            "  capture id = jq .id on  gone",
            "  capture   n = jq .a  |  .b",
            "  capture s = jq \"outer \\(\"a  b\")\"",
        ]);
        let expected = wizard(&[
            "read echo x",
            "  expect gone = exit 1",
            "  capture id = jq .id on  gone",
            "  capture n  = jq .a  |  .b",
            "  capture s  = jq \"outer \\(\"a  b\")\"",
        ]);
        assert_eq!(formatted(&input), expected);
    }

    #[test]
    fn an_escaped_space_is_data_not_a_gap() {
        let input = wizard(&["read echo a\\   b"]);
        assert_eq!(formatted(&input), wizard(&["read echo a\\  b"]));
    }

    #[test]
    fn captures_align_at_their_assignment_not_inside_a_value() {
        let input = wizard(&[
            "read echo x",
            "  # a comment = with an equals",
            "  capture x=jq \"a = b\"",
            "  capture longer_name = text",
        ]);
        let expected = wizard(&[
            "read echo x",
            "  # a comment = with an equals",
            "  capture x           = jq \"a = b\"",
            "  capture longer_name = text",
        ]);
        assert_eq!(formatted(&input), expected);
    }

    #[test]
    fn expects_align_like_captures_in_runs_of_their_own() {
        let input = wizard(&[
            "read echo x",
            "  expect pending = exit 8",
            "  expect failed = exit 1",
            "  capture waiting = text on pending",
            "  capture b   =   text on failed",
        ]);
        let expected = wizard(&[
            "read echo x",
            "  expect pending = exit 8",
            "  expect failed  = exit 1",
            "  capture waiting = text on pending",
            "  capture b       = text on failed",
        ]);
        assert_eq!(formatted(&input), expected);
    }

    #[test]
    fn a_tab_after_a_keyword_formats_in_one_pass() {
        let input = "korin\t1\ntitle \"t\"\nstage\t\"a\"\n  read true\n";
        assert!(is_wizard(input));
        assert_eq!(
            formatted(input),
            "korin 1\ntitle \"t\"\n\nstage \"a\"\n  read true\n"
        );
    }

    #[test]
    fn the_docs_formatting_examples_match_their_formatted_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("docs-site/examples/reference/formatting");
        for name in ["spacing", "kept"] {
            let before = std::fs::read_to_string(dir.join(format!("{name}.korin"))).unwrap();
            let after = std::fs::read_to_string(dir.join(format!("{name}.fmt.korin"))).unwrap();
            assert_eq!(formatted(&before), after, "{name}");
        }
    }

    #[test]
    fn every_example_formats_without_changing_its_meaning() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "korin") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for dir in ["examples", "docs-site/examples", "skills/korin/examples"] {
            walk(&root.join(dir), &mut files);
        }
        let mut checked = 0;
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            let wizard = is_wizard(&text);
            let Some(before) = span_blind(&text, wizard) else {
                continue; // examples of what `korin check` reports
            };
            let out = format(&text);
            assert_eq!(
                span_blind(&out, wizard).as_ref(),
                Some(&before),
                "{} changed meaning",
                path.display()
            );
            checked += 1;
        }
        assert!(checked > 20, "only {checked} examples checked");
    }

    #[test]
    fn reindents_aligns_and_keeps_comments() {
        let input = concat!(
            "korin 1   \n",
            "title \"t\"\n",
            "# The first stage.\n",
            "stage \"a\"\n",
            "    # read it\n",
            "    read tool\n",
            "        capture status =   jq .Status\n",
            "        capture security_groups = jq list .Groups[]\n",
            "\n",
            "\n",
            "    note \"x\"\n",
            "stage \"b\"\n",
            "      note \"y\"\n",
            "\n",
        );
        let expected = concat!(
            "korin 1\n",
            "title \"t\"\n",
            "\n",
            "# The first stage.\n",
            "stage \"a\"\n",
            "  # read it\n",
            "  read tool\n",
            "    capture status          = jq .Status\n",
            "    capture security_groups = jq list .Groups[]\n",
            "\n",
            "  note \"x\"\n",
            "\n",
            "stage \"b\"\n",
            "  note \"y\"\n",
        );
        assert_eq!(format(input), expected);
        assert_eq!(format(expected), expected, "formatting is idempotent");
    }

    #[test]
    fn a_preflight_gets_a_blank_line_like_a_stage() {
        let input = "korin 1\ntitle \"t\"\npreflight\n  read true\nstage \"a\"\n  read true\n";
        let expected =
            "korin 1\ntitle \"t\"\n\npreflight\n  read true\n\nstage \"a\"\n  read true\n";
        assert_eq!(format(input), expected);
    }
}

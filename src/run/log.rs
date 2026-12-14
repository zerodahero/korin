//! The run log's parts that need no terminal: hold scopes, the fold rules, and spools.
//!
//! A command's output reaches the run log as one block once the command ends. A poll holds
//! the blocks of each try in a scope until it knows the try's fate, so a block is rendered
//! only when it reaches the run log. Folded or full is decided then.
//!
//! The full output of a command lives in its spool: one file per command under the run's
//! own scratch root, holding the redacted output in the order it arrived, each line tagged
//! with its stream. Rendering in full streams the spool, so memory stays bounded however
//! long the output.

use std::fs::File;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A successful command's output folds when it has more lines than this.
pub const FOLD_AT: usize = 12;
/// How many lines a folded output keeps on show.
pub const HEAD: usize = 4;
/// How many lines of a running command the live window shows.
pub const WINDOW: usize = 8;

/// Blocks held back from the run log, innermost scope last.
#[derive(Debug)]
pub struct Scopes<B> {
    stack: Vec<Vec<B>>,
}

impl<B> Default for Scopes<B> {
    fn default() -> Self {
        Self { stack: Vec::new() }
    }
}

impl<B> Scopes<B> {
    /// Opens a scope: blocks emitted until [`Scopes::take`] collect in it.
    pub fn hold(&mut self) {
        self.stack.push(Vec::new());
    }

    /// Whether any scope is open.
    pub fn holding(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Adds a block to the innermost scope. With no scope open, hands it back to go to the
    /// run log now.
    pub fn emit(&mut self, block: B) -> Option<B> {
        match self.stack.last_mut() {
            Some(scope) => {
                scope.push(block);
                None
            }
            None => Some(block),
        }
    }

    /// Closes the innermost scope and hands back its blocks, in order. The caller emits them
    /// again to commit them, or emits something else in their place.
    pub fn take(&mut self) -> Vec<B> {
        self.stack.pop().unwrap_or_default()
    }
}

/// How a command's output shows in the run log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every line.
    Full,
    /// The first [`HEAD`] lines, then a note of how many more there are.
    Folded,
}

/// The mode for a command's output: a failed command, or one in a unit that failed or was
/// cancelled, always shows in full; a successful one folds once it is long.
pub fn mode(ok: bool, forced_full: bool, lines: usize) -> Mode {
    if ok && !forced_full && lines > FOLD_AT {
        Mode::Folded
    } else {
        Mode::Full
    }
}

/// How a command ended, as the run log's exit tag says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Exit 0.
    Ok,
    /// A non-zero exit that an `expect` accepted.
    Expected(i32),
    /// Ended by a signal, such as `TERM`.
    Signal(String),
    /// A non-zero exit that nothing accepted.
    Failed(i32),
    /// Stopped at its time limit.
    TimedOut,
    /// Stopped by the operator, such as with Ctrl-C.
    Cancelled,
}

/// A command's time as the `$` line shows it: `3.4s`, `12s`, `2m10s`; nothing under a
/// second.
pub fn took_text(took: Duration) -> Option<String> {
    let secs = took.as_secs_f64();
    if secs < 1.0 {
        None
    } else if secs < 10.0 {
        Some(format!("{:.1}s", (secs * 10.0).floor() / 10.0))
    } else {
        Some(super::pane::short_duration(took))
    }
}

/// The color an exit tag takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Error,
}

impl Exit {
    /// The tag's text: `exit 0`, `exit 1 (expected)`, `signal TERM`, `exit 22`, `timed out`.
    pub fn tag(&self) -> String {
        match self {
            Exit::Ok => "exit 0".into(),
            Exit::Expected(code) => format!("exit {code} (expected)"),
            Exit::Signal(name) => format!("signal {name}"),
            Exit::Failed(code) => format!("exit {code}"),
            Exit::TimedOut => "timed out".into(),
            Exit::Cancelled => "cancelled".into(),
        }
    }

    /// What the `$` line shows at its right edge: the tag for any ending but exit 0, and the
    /// time the command took once it passes a second. `(None, None)` shows nothing.
    pub fn status(&self, took: Duration) -> (Option<String>, Option<String>) {
        let tag = (*self != Exit::Ok).then(|| self.tag());
        (tag, took_text(took))
    }

    /// Green for 0, yellow for an accepted exit, a signal or a cancel, red for a failure.
    pub fn tone(&self) -> Tone {
        match self {
            Exit::Ok => Tone::Ok,
            Exit::Expected(_) | Exit::Signal(_) | Exit::Cancelled => Tone::Warn,
            Exit::Failed(_) | Exit::TimedOut => Tone::Error,
        }
    }
}

/// What an item in the `o` picker is, so it opens in the right program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenKind {
    Script,
    Json,
    Markdown,
    Text,
}

impl OpenKind {
    /// Its name in the config file's `open` block.
    pub fn name(self) -> &'static str {
        match self {
            OpenKind::Script => "script",
            OpenKind::Json => "json",
            OpenKind::Markdown => "markdown",
            OpenKind::Text => "text",
        }
    }

    /// The extension for the copy the opener reads, so it knows the format too.
    pub fn extension(self) -> &'static str {
        match self {
            OpenKind::Json => "json",
            OpenKind::Markdown => "md",
            OpenKind::Script | OpenKind::Text => "txt",
        }
    }
}

/// The most output korin checks for JSON. A larger output opens as text.
pub const JSON_LIMIT: usize = 16 * 1024 * 1024;

/// A script's kind: markdown for a `.md` file, else script.
pub fn script_kind(path: &Path) -> OpenKind {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    {
        OpenKind::Markdown
    } else {
        OpenKind::Script
    }
}

/// An output's kind. A command's `output` line decides; otherwise stdout that parses as JSON
/// is json, and the rest is text.
pub fn output_kind(hint: Option<crate::ast::OutputKind>, stdout: &str) -> OpenKind {
    match hint {
        Some(crate::ast::OutputKind::Markdown) => OpenKind::Markdown,
        Some(crate::ast::OutputKind::Json) => OpenKind::Json,
        None => {
            let text = stdout.trim();
            let looks = text.starts_with('{') || text.starts_with('[');
            if looks
                && text.len() <= JSON_LIMIT
                && serde_json::from_str::<serde_json::Value>(text).is_ok()
            {
                OpenKind::Json
            } else {
                OpenKind::Text
            }
        }
    }
}

/// Which stream a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

impl Stream {
    fn tag(self) -> char {
        match self {
            Stream::Out => 'o',
            Stream::Err => 'e',
        }
    }
}

/// One command's full output on disk, redacted, in the order its lines arrived.
#[derive(Debug)]
pub struct Spool {
    path: PathBuf,
    file: Option<File>,
}

impl Spool {
    /// Creates the spool file. It must already be redacted text that goes in.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be created.
    pub fn create(path: PathBuf) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path,
            file: Some(file),
        })
    }

    /// Adds whole, redacted lines from one stream. A spool that failed to write stops
    /// taking lines.
    pub fn push(&mut self, stream: Stream, text: &str) {
        let Some(file) = &mut self.file else {
            return;
        };
        let mut out = String::new();
        for line in text.split_inclusive('\n') {
            out.push(stream.tag());
            out.push_str(line.trim_end_matches('\n'));
            out.push('\n');
        }
        if file.write_all(out.as_bytes()).is_err() {
            self.file = None;
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Closes the file; the spool can still be read.
    pub fn close(&mut self) {
        self.file = None;
    }
}

/// Reads a spool back, line by line, calling `each` with the stream and the text.
///
/// # Errors
///
/// Returns an I/O error if the file cannot be read.
pub fn read_spool(path: &Path, mut each: impl FnMut(Stream, &str)) -> std::io::Result<()> {
    let reader = BufReader::new(File::open(path)?);
    for line in reader.lines() {
        let line = line?;
        let mut chars = line.chars();
        let stream = match chars.next() {
            Some('e') => Stream::Err,
            _ => Stream::Out,
        };
        each(stream, chars.as_str());
    }
    Ok(())
}

/// A spool's text with its stream tags removed, for a pager.
///
/// # Errors
///
/// Returns an I/O error if the file cannot be read.
pub fn spool_text(path: &Path) -> std::io::Result<String> {
    let mut out = String::new();
    read_spool(path, |_, line| {
        out.push_str(line);
        out.push('\n');
    })?;
    Ok(out)
}

/// A spool's stdout lines only, for an opener that reads one format, such as JSON.
///
/// # Errors
///
/// Returns an I/O error if the file cannot be read.
pub fn spool_stdout(path: &Path) -> std::io::Result<String> {
    let mut out = String::new();
    read_spool(path, |stream, line| {
        if stream == Stream::Out {
            out.push_str(line);
            out.push('\n');
        }
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_releases_its_blocks_in_order() {
        let mut scopes = Scopes::default();
        scopes.hold();
        assert_eq!(scopes.emit("one"), None);
        assert_eq!(scopes.emit("two"), None);
        assert_eq!(scopes.take(), ["one", "two"]);
        assert!(!scopes.holding());
        // With no scope open, a block goes straight on.
        assert_eq!(scopes.emit("three"), Some("three"));
    }

    #[test]
    fn a_nested_scope_commits_into_its_parent() {
        let mut scopes = Scopes::default();
        scopes.hold();
        scopes.emit("outer");
        scopes.hold();
        scopes.emit("inner");
        // Committing the inner scope emits its blocks again: they land in the outer scope,
        // not in the run log.
        for block in scopes.take() {
            assert_eq!(scopes.emit(block), None);
        }
        assert_eq!(scopes.take(), ["outer", "inner"]);
    }

    #[test]
    fn replace_puts_other_blocks_in_place_and_keeps_the_old_ones() {
        let mut scopes = Scopes::default();
        scopes.hold();
        scopes.hold();
        scopes.emit("try 1 output");
        let kept = scopes.take();
        scopes.emit("↻ try 1");
        assert_eq!(kept, ["try 1 output"]);
        assert_eq!(scopes.take(), ["↻ try 1"]);
    }

    #[test]
    fn success_folds_failure_stays_full_and_short_output_never_folds() {
        assert_eq!(mode(true, false, FOLD_AT + 1), Mode::Folded);
        assert_eq!(mode(false, false, FOLD_AT + 1), Mode::Full);
        assert_eq!(mode(true, true, FOLD_AT + 1), Mode::Full);
        assert_eq!(mode(true, false, FOLD_AT), Mode::Full);
    }

    #[test]
    fn an_item_opens_by_its_kind() {
        use crate::ast::OutputKind;
        assert_eq!(output_kind(None, "{\"a\": 1}\n"), OpenKind::Json);
        assert_eq!(output_kind(None, "  [1, 2]\n"), OpenKind::Json);
        assert_eq!(output_kind(None, "{not json"), OpenKind::Text);
        assert_eq!(output_kind(None, "plain"), OpenKind::Text);
        assert_eq!(
            output_kind(Some(OutputKind::Markdown), "{}"),
            OpenKind::Markdown
        );
        assert_eq!(output_kind(Some(OutputKind::Json), "x"), OpenKind::Json);
        assert_eq!(script_kind(Path::new("a/notes.MD")), OpenKind::Markdown);
        assert_eq!(script_kind(Path::new("run.sh")), OpenKind::Script);
    }

    #[test]
    fn json_is_checked_on_stdout_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0001.out");
        let mut spool = Spool::create(path.clone()).unwrap();
        spool.push(Stream::Err, "warning: slow\n");
        spool.push(Stream::Out, "{\"ok\": true}\n");
        spool.close();
        let stdout = spool_stdout(&path).unwrap();
        assert_eq!(stdout, "{\"ok\": true}\n");
        assert_eq!(output_kind(None, &stdout), OpenKind::Json);
    }

    #[test]
    fn exit_tags_say_how_a_command_ended() {
        let cases = [
            (Exit::Ok, "exit 0", Tone::Ok),
            (Exit::Expected(1), "exit 1 (expected)", Tone::Warn),
            (Exit::Signal("TERM".into()), "signal TERM", Tone::Warn),
            (Exit::Failed(22), "exit 22", Tone::Error),
            (Exit::TimedOut, "timed out", Tone::Error),
            (Exit::Cancelled, "cancelled", Tone::Warn),
        ];
        for (exit, tag, tone) in cases {
            assert_eq!(exit.tag(), tag);
            assert_eq!(exit.tone(), tone, "{tag}");
        }
    }

    #[test]
    fn a_spool_keeps_arrival_order_and_streams() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("0001.out");
        let mut spool = Spool::create(path.clone()).unwrap();
        spool.push(Stream::Out, "a\nb\n");
        spool.push(Stream::Err, "warn\n");
        spool.push(Stream::Out, "c\n");
        spool.close();
        let mut seen = Vec::new();
        read_spool(&path, |stream, line| seen.push((stream, line.to_string()))).unwrap();
        assert_eq!(
            seen,
            [
                (Stream::Out, "a".to_string()),
                (Stream::Out, "b".into()),
                (Stream::Err, "warn".into()),
                (Stream::Out, "c".into()),
            ]
        );
        assert_eq!(spool_text(&path).unwrap(), "a\nb\nwarn\nc\n");
    }
}

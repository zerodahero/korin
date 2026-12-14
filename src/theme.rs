//! Terminal colors and the shapes of korin's run output.
//!
//! The palette is nightfox.nvim's carbonfox, and each color takes the nvim role that does
//! the same job, as in velocipede's theme. Carbonfox has no warm yellow, so warnings use
//! magenta, as nvim does.
//!
//! Color is added last, to lines that are already redacted. An escape code inserted earlier
//! could split a secret so the redactor no longer matches it. The journal, the report and
//! any output that is not a terminal stay plain.

use std::fmt::Write as _;
use std::io::IsTerminal as _;
use std::sync::OnceLock;

use regex::Regex;

use crate::render::{
    ID_CLOSE, ID_OPEN, PREFIX_CLOSE, PREFIX_OPEN, VALUE_CLOSE, VALUE_OPEN, strip_marks,
};
use crate::run::Mark;
use crate::view::{Quote, quote_scan, quote_step};

/// A 24-bit color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Carbonfox colors, named by the role they play in nvim.
pub mod palette {
    use super::Rgb;

    /// fg1: main text, titles.
    pub const FG: Rgb = Rgb(0xf2, 0xf4, 0xf8);
    /// fg3: dim text: step numbers, the journal path, waiting lines.
    pub const FG_DIM: Rgb = Rgb(0x7b, 0x7c, 0x7e);
    /// bg4: frames and the output gutter.
    pub const BORDER: Rgb = Rgb(0x53, 0x53, 0x53);
    /// blue: the prompt, stage markers and keywords.
    pub const BLUE: Rgb = Rgb(0x78, 0xa9, 0xff);
    /// cyan: values korin put into a command, and placeholders for values still to come.
    pub const CYAN: Rgb = Rgb(0x33, 0xb1, 0xff);
    /// teal (git.changed): captures and expects.
    pub const TEAL: Rgb = Rgb(0x08, 0xbd, 0xba);
    /// green: success and strings.
    pub const GREEN: Rgb = Rgb(0x25, 0xbe, 0x6a);
    /// magenta (diag.warn): warnings and questions.
    pub const MAGENTA: Rgb = Rgb(0xbe, 0x95, 0xff);
    /// red (diag.error): errors and masked secrets.
    pub const RED: Rgb = Rgb(0xee, 0x53, 0x96);
    /// comment: steps still to run, shown as ghost lines.
    pub const COMMENT: Rgb = Rgb(0x6e, 0x6f, 0x70);
    /// orange (a bright aqua in carbonfox): messages from the wizard's author.
    pub const ACCENT: Rgb = Rgb(0x3d, 0xdb, 0xd9);
}

/// Whether to color output: `--color`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Choice {
    /// Color a terminal, unless `NO_COLOR` is set or `TERM` is `dumb`.
    #[default]
    Auto,
    Always,
    Never,
}

/// How many colors the terminal shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Depth {
    Plain,
    Ansi256,
    TrueColor,
}

/// What a piece of text is, which decides its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Frame,
    Brand,
    Title,
    Path,
    Dim,
    Keyword,
    Prompt,
    Value,
    Secret,
    Str,
    Ok,
    Warn,
    Error,
    Label,
    /// Text that should not draw the eye: korin's `#` lines and the plan pane's other steps.
    Faint,
    /// The program a command runs.
    Exe,
    /// A shortened path prefix, such as `<pwd>`.
    Prefix,
    /// A message from the wizard's author: a `note` step. Italic.
    Say,
}

impl Role {
    fn style(self) -> (Rgb, bool) {
        use palette::{ACCENT, BLUE, BORDER, COMMENT, CYAN, FG, FG_DIM, GREEN, MAGENTA, RED, TEAL};
        match self {
            Role::Frame => (BORDER, false),
            Role::Brand | Role::Prompt => (BLUE, true),
            Role::Title | Role::Exe => (FG, true),
            Role::Path | Role::Value => (CYAN, false),
            Role::Dim => (FG_DIM, false),
            Role::Keyword => (BLUE, false),
            Role::Secret => (RED, false),
            Role::Str => (GREEN, false),
            Role::Ok => (GREEN, true),
            Role::Warn => (MAGENTA, false),
            Role::Error => (RED, true),
            Role::Label | Role::Prefix => (TEAL, false),
            Role::Faint => (COMMENT, false),
            Role::Say => (ACCENT, false),
        }
    }
}

fn tone_role(tone: crate::run::Tone) -> Role {
    match tone {
        crate::run::Tone::Ok => Role::Ok,
        crate::run::Tone::Warn => Role::Warn,
        crate::run::Tone::Error => Role::Error,
    }
}

/// How [`Theme::inline`] colors the text between values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Text {
    /// Left as it is.
    Plain,
    /// Quoted strings are green.
    Strings,
    /// A command: flags take the keyword color, paths dim their directory part, and
    /// shell-quoted arguments are green.
    Command,
}

/// The colors for one output stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    depth: Depth,
    icons: Icons,
}

/// The glyphs the plan pane marks its lines with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Icons {
    /// Symbols any font has: `▶ ✓ ✗ ↷ ⚠`.
    #[default]
    Plain,
    /// Nerd Font glyphs, for terminals that use such a font.
    Nerd,
}

impl Icons {
    /// The glyph for a mark, or for a mutating step with `None`.
    fn glyph(self, mark: Option<Mark>) -> &'static str {
        match (self, mark) {
            (Icons::Plain, Some(Mark::Current)) => "▶",
            (Icons::Plain, Some(Mark::Done)) => "✓",
            (Icons::Plain, Some(Mark::Skipped)) => "↷",
            (Icons::Plain, Some(Mark::Failed)) => "✗",
            (Icons::Plain, None) => "⚠",
            (Icons::Nerd, Some(Mark::Current)) => "\u{f04b}",
            (Icons::Nerd, Some(Mark::Done)) => "\u{f00c}",
            (Icons::Nerd, Some(Mark::Skipped)) => "\u{f064}",
            (Icons::Nerd, Some(Mark::Failed)) => "\u{f00d}",
            (Icons::Nerd, None) => "\u{f071}",
            (_, Some(Mark::Pending | Mark::None)) => " ",
        }
    }
}

/// A step line as the progress line's `next:` shows it: whether it changes things, and its
/// text without its indent or its kind (`aws rds wait …`, not `  read ❯ aws rds wait …`).
pub fn next_step(line: &str) -> (bool, String) {
    let first = line.split('\n').next().unwrap_or_default();
    match patterns().planned_command.captures(first) {
        Some(c) => (c[2].ends_with("mutate"), c[3].to_string()),
        None => (false, first.trim_start().to_string()),
    }
}

impl Theme {
    /// No color at all.
    pub const PLAIN: Theme = Theme {
        depth: Depth::Plain,
        icons: Icons::Plain,
    };

    /// The same theme with another set of pane glyphs.
    #[must_use]
    pub fn with_icons(self, icons: Icons) -> Self {
        Self { icons, ..self }
    }

    /// The theme for stdout.
    pub fn stdout(choice: Choice) -> Self {
        Self::detect(choice, std::io::stdout().is_terminal())
    }

    /// The theme for stderr, where diagnostics go.
    pub fn stderr(choice: Choice) -> Self {
        Self::detect(choice, std::io::stderr().is_terminal())
    }

    /// Decides from `--color`, whether the stream is a terminal, and the environment:
    /// `NO_COLOR` turns color off, `CLICOLOR_FORCE` turns it on, and `COLORTERM` tells
    /// whether the terminal shows 24-bit color.
    pub fn detect(choice: Choice, terminal: bool) -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        let on = match choice {
            Choice::Always => true,
            Choice::Never => false,
            Choice::Auto if set("NO_COLOR") => false,
            Choice::Auto
                if std::env::var_os("CLICOLOR_FORCE")
                    .is_some_and(|v| v != "0" && !v.is_empty()) =>
            {
                true
            }
            Choice::Auto => terminal && std::env::var_os("TERM").is_none_or(|t| t != "dumb"),
        };
        if !on {
            return Self::PLAIN;
        }
        let truecolor =
            std::env::var("COLORTERM").is_ok_and(|v| matches!(v.as_str(), "truecolor" | "24bit"));
        Theme {
            depth: if truecolor {
                Depth::TrueColor
            } else {
                Depth::Ansi256
            },
            icons: Icons::Plain,
        }
    }

    pub fn enabled(self) -> bool {
        self.depth != Depth::Plain
    }

    fn paint(self, role: Role, text: &str, out: &mut String) {
        if text.is_empty() {
            return;
        }
        let (rgb, bold) = role.style();
        let attrs = match (bold, role == Role::Say) {
            (true, _) => "1;",
            (false, true) => "3;",
            (false, false) => "",
        };
        match self.depth {
            Depth::Plain => out.push_str(text),
            Depth::Ansi256 => {
                let _ = write!(out, "\x1b[{attrs}38;5;{}m{text}\x1b[0m", to_256(rgb));
            }
            Depth::TrueColor => {
                let Rgb(r, g, b) = rgb;
                let _ = write!(out, "\x1b[{attrs}38;2;{r};{g};{b}m{text}\x1b[0m");
            }
        }
    }

    /// Colors one or more lines of run or plan output. The text must already be redacted.
    /// Value marks from [`crate::render::argv`] become color, and are removed either way.
    /// A command broken across lines ([`crate::render::command_lines`]) must come in one
    /// call, so its later lines are colored as part of it.
    pub fn lines(self, text: &str) -> String {
        if !self.enabled() {
            return strip_marks(text);
        }
        let mut out = String::with_capacity(text.len() * 2);
        let mut continues = false;
        // After a `→` line of captures, the indent of the lines that hold more of them.
        let mut captures: Option<String> = None;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            // A step's id sits at the row's right edge, after padding: the row is colored
            // without them, and the id is dim.
            let (line, tail) = split_id(line);
            let more = captures.as_deref().and_then(|indent| {
                let rest = line.strip_prefix(indent)?;
                (!rest.starts_with(' ') && rest.contains(" = ")).then_some((indent, rest))
            });
            let command = if let Some((indent, rest)) = more {
                out.push_str(indent);
                self.captured(rest, &mut out);
                false
            } else if continues {
                self.continuation(line, &mut out)
            } else {
                self.line(line, &mut out)
            };
            captures = match patterns().captured.captures(line) {
                Some(c) if !continues => Some(format!("{}  ", &c[1])),
                _ if more.is_some() => captures,
                _ => None,
            };
            if let Some((gap, id)) = tail {
                out.push_str(gap);
                self.paint(Role::Faint, id, &mut out);
            }
            continues = command && strip_marks(line).ends_with(" \\");
        }
        out
    }

    /// Command output, already redacted and indented: shortened path prefixes take their
    /// color, and other marks are removed.
    pub fn output(self, text: &str) -> String {
        if !self.enabled() || !text.contains(PREFIX_OPEN) {
            return strip_marks(text);
        }
        let mut out = String::with_capacity(text.len() + 32);
        let mut rest = text;
        while let Some(start) = rest.find(PREFIX_OPEN) {
            out.push_str(&strip_marks(&rest[..start]));
            let after = &rest[start + PREFIX_OPEN.len_utf8()..];
            let Some(end) = after.find(PREFIX_CLOSE) else {
                rest = after;
                continue;
            };
            self.paint(Role::Prefix, &after[..end], &mut out);
            rest = &after[end + PREFIX_CLOSE.len_utf8()..];
        }
        out.push_str(&strip_marks(rest));
        out
    }

    /// A line that should not draw the eye, dimmed as one piece, such as a `… 3 more` line
    /// in the plan pane. The line must already be redacted.
    /// A command's `$`, in the color of how it ended, or the prompt color while it runs.
    pub fn shell_mark(self, tone: Option<crate::run::Tone>) -> String {
        let mut out = String::new();
        self.paint(tone.map_or(Role::Prompt, tone_role), "$", &mut out);
        out
    }

    /// The exit tag that ends a command's block: `· exit 0`, in its tone.
    pub fn exit_tag(self, tone: crate::run::Tone, tag: &str) -> String {
        let mut out = String::new();
        self.paint(Role::Frame, "·", &mut out);
        out.push(' ');
        self.paint(tone_role(tone), tag, &mut out);
        out
    }

    /// What a `$` line shows at its right edge, from [`crate::run::log::Exit::status`]: the
    /// tag in its tone, then the time, dim, as `exit 22 · 3.4s`.
    pub fn exit_status(
        self,
        tone: crate::run::Tone,
        tag: Option<&str>,
        took: Option<&str>,
    ) -> Option<String> {
        let mut out = String::new();
        if let Some(tag) = tag {
            self.paint(tone_role(tone), tag, &mut out);
        }
        if let Some(took) = took {
            if tag.is_some() {
                out.push(' ');
                self.paint(Role::Frame, "·", &mut out);
                out.push(' ');
            }
            self.paint(Role::Faint, took, &mut out);
        }
        (!out.is_empty()).then_some(out)
    }

    /// A border of the box around a live prompt: `╭───╮` or `╰───╯`, `width` columns wide.
    pub fn box_border(self, top: bool, width: usize) -> String {
        let (first, last) = if top { ('╭', '╮') } else { ('╰', '╯') };
        let mut line = String::new();
        line.push(first);
        line.push_str(&"─".repeat(width.saturating_sub(2)));
        line.push(last);
        let mut out = String::new();
        self.paint(Role::Prompt, &line, &mut out);
        out
    }

    /// A side of the box around a live prompt: `│`.
    pub fn box_side(self) -> String {
        let mut out = String::new();
        self.paint(Role::Prompt, "│", &mut out);
        out
    }

    pub fn faint(self, line: &str) -> String {
        let mut out = String::new();
        self.paint(Role::Faint, &strip_marks(line), &mut out);
        out
    }

    /// A stage's line in the plan pane: its mark, `2/4 Title`, then a dim tail such as the
    /// time it took. The text must already be redacted.
    pub fn pane_stage(self, mark: Mark, label: &str, tail: &str) -> String {
        let mut out = String::from(" ");
        let (sign_role, text_role) = match mark {
            Mark::Current => (Role::Prompt, Role::Title),
            Mark::Done => (Role::Ok, Role::Dim),
            Mark::Skipped => (Role::Warn, Role::Dim),
            Mark::Failed => (Role::Error, Role::Dim),
            Mark::Pending | Mark::None => (Role::Faint, Role::Faint),
        };
        let sign = self.icons.glyph(Some(mark));
        self.paint(sign_role, sign, &mut out);
        out.push(' ');
        self.paint(text_role, &strip_marks(label), &mut out);
        if !tail.is_empty() {
            out.push_str("  ");
            self.paint(Role::Faint, tail, &mut out);
        }
        out
    }

    /// The progress line, from its parts: the stage and title bright, the rest dim, a
    /// mutating next step marked `⚠`, a poll's try in the prompt color while it runs and in
    /// the warning color while it waits. The text must already be redacted.
    pub fn progress(self, parts: &[crate::run::Part]) -> String {
        use crate::run::Part;
        let mut out = String::new();
        for part in parts {
            match part {
                Part::Mark => self.paint(
                    Role::Prompt,
                    self.icons.glyph(Some(Mark::Current)),
                    &mut out,
                ),
                Part::Space(n) => out.push_str(&" ".repeat(*n)),
                Part::Sep => {
                    out.push(' ');
                    self.paint(Role::Frame, "·", &mut out);
                    out.push(' ');
                }
                Part::Stage(t) | Part::Title(t) => {
                    self.paint(Role::Title, &strip_marks(t), &mut out);
                }
                Part::Step(t) | Part::Time(t) => self.paint(Role::Dim, t, &mut out),
                Part::Next { text, mutates } => {
                    self.paint(Role::Faint, "next: ", &mut out);
                    if *mutates {
                        self.paint(Role::Warn, self.icons.glyph(None), &mut out);
                        out.push(' ');
                    }
                    self.paint(Role::Faint, &strip_marks(text), &mut out);
                }
                Part::Try { attempt, detail } => {
                    let running = detail.as_ref().is_none_or(|(running, _)| *running);
                    let role = if running { Role::Prompt } else { Role::Warn };
                    self.paint(role, attempt, &mut out);
                    if let Some((_, detail)) = detail.as_ref() {
                        out.push(' ');
                        self.paint(Role::Frame, "·", &mut out);
                        out.push(' ');
                        self.paint(Role::Dim, detail, &mut out);
                    }
                }
                Part::Bar(t) | Part::Id(t) => self.paint(Role::Faint, t, &mut out),
            }
        }
        out
    }

    /// The rule across the terminal between the run log and the live region under it: the
    /// live window, the plan pane, a gate or a dialog.
    pub fn separator(self, width: usize) -> String {
        let mut out = String::new();
        self.paint(Role::Frame, &"─".repeat(width), &mut out);
        out
    }

    /// The prefix for each line of a command's output.
    pub fn gutter(self) -> String {
        let mut out = String::from("      ");
        self.paint(Role::Frame, "│", &mut out);
        out.push(' ');
        out
    }

    /// A question with its keys, as at a stage gate (`[y/N · f full]`) or a guide pause.
    pub fn question(self, question: &str, hint: &str) -> String {
        let mut out = String::from("  ");
        self.paint(Role::Warn, "?", &mut out);
        out.push(' ');
        self.paint(Role::Title, &strip_marks(question), &mut out);
        out.push(' ');
        self.paint(Role::Dim, &format!("[{hint}]"), &mut out);
        out.push(' ');
        out
    }

    /// A guide's pause: `↵ continue · f full`, waiting for a key.
    pub fn pause(self, action: &str, hint: &str) -> String {
        let mut out = String::from("  ");
        self.paint(Role::Prompt, "↵", &mut out);
        out.push(' ');
        self.paint(Role::Title, action, &mut out);
        self.paint(Role::Frame, " · ", &mut out);
        self.paint(Role::Dim, hint, &mut out);
        out.push(' ');
        out
    }

    /// A prompt that asks for a value, such as an `ask` answer or a param.
    pub fn ask(self, label: &str) -> String {
        let mut out = String::from("  ");
        self.paint(Role::Warn, "?", &mut out);
        out.push(' ');
        self.paint(Role::Title, label, &mut out);
        out.push(' ');
        out
    }

    /// A legend line: each prefix label and the path it stands for, such as
    /// `  <build> = ~/project/build · <pwd> = ~/project`. With `width`, entries that do not
    /// fit are left out, and `…` says so.
    pub fn legend(self, entries: &[(String, String)], width: Option<usize>) -> String {
        use unicode_width::UnicodeWidthStr as _;
        let mut out = String::from("  ");
        let mut used = 2;
        for (index, (label, path)) in entries.iter().enumerate() {
            let sep = if index == 0 { "" } else { " · " };
            let plain = format!("{sep}{label} = {path}");
            if let Some(width) = width
                && used + plain.width() + 2 > width
            {
                self.paint(Role::Frame, if index == 0 { "…" } else { " …" }, &mut out);
                break;
            }
            used += plain.width();
            if index > 0 {
                self.paint(Role::Frame, sep, &mut out);
            }
            self.paint(Role::Prefix, label, &mut out);
            self.paint(Role::Dim, " = ", &mut out);
            self.paint(Role::Path, path, &mut out);
        }
        out
    }

    /// The live count after a hidden prompt, such as `· 52 chars`.
    pub fn hidden_count(self, count: usize) -> String {
        let mut out = String::new();
        self.paint(Role::Frame, "· ", &mut out);
        let unit = if count == 1 { "char" } else { "chars" };
        self.paint(Role::Dim, &format!("{count} {unit}"), &mut out);
        out
    }

    /// What a hidden prompt shows once answered, in place of the count.
    pub fn hidden_done(self) -> String {
        let mut out = String::new();
        self.paint(Role::Ok, "✓", &mut out);
        out
    }

    /// The theme for miette's diagnostics.
    pub fn diagnostics(self) -> miette::GraphicalTheme {
        use miette::{GraphicalTheme, ThemeCharacters, ThemeStyles};
        if !self.enabled() {
            return GraphicalTheme::unicode_nocolor();
        }
        let style = |rgb: Rgb| {
            let base = owo_colors::Style::new();
            match self.depth {
                Depth::TrueColor => base.truecolor(rgb.0, rgb.1, rgb.2),
                _ => base.color(owo_colors::XtermColors::from(to_256(rgb))),
            }
        };
        GraphicalTheme {
            characters: ThemeCharacters::unicode(),
            styles: ThemeStyles {
                error: style(palette::RED).bold(),
                warning: style(palette::MAGENTA).bold(),
                advice: style(palette::TEAL),
                help: style(palette::FG_DIM),
                link: style(palette::BLUE).underline().bold(),
                linum: style(palette::FG_DIM),
                highlights: vec![
                    style(palette::RED).bold(),
                    style(palette::MAGENTA).bold(),
                    style(palette::CYAN).bold(),
                ],
            },
        }
    }

    // ---- the line highlighter ----

    /// Colors one line, and tells whether it was a command, which a later line may continue.
    fn line(self, line: &str, out: &mut String) -> bool {
        let p = patterns();
        if let Some(rest) = line.strip_prefix("╭─ korin ─ ") {
            self.intro_top(rest, out);
        } else if let Some(rest) = line.strip_prefix("╰─❯ ") {
            self.paint(Role::Frame, "╰─", out);
            self.paint(Role::Prompt, "❯", out);
            out.push(' ');
            self.inline(rest, None, Text::Plain, out);
        } else if let Some(c) = p.shell.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Prompt, "$", out);
            out.push(' ');
            self.command(&c[2], true, out);
            return true;
        } else if let Some(c) = p.note.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Frame, "↳", out);
            out.push(' ');
            self.inline(&c[2], Some(Role::Dim), Text::Plain, out);
        } else if let Some(c) = p.banner.captures(line) {
            self.banner(&c, out);
        } else if let Some(c) = p.captured.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Frame, "→", out);
            out.push(' ');
            self.captured(&c[2], out);
        } else if let Some(c) = p.poll.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Prompt, "↻", out);
            out.push(' ');
            self.inline(&c[2], Some(Role::Dim), Text::Plain, out);
        } else if let Some(c) = p.comment.captures(line) {
            out.push_str(&c[1]);
            let role = if c[2].starts_with("warn:") {
                Role::Warn
            } else {
                Role::Faint
            };
            self.paint(role, &format!("# {}", strip_marks(&c[2])), out);
        } else if let Some(c) = p.stage.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Frame, "━━", out);
            out.push(' ');
            self.paint(Role::Dim, &c[2], out);
            self.paint(Role::Frame, " · ", out);
            self.paint(Role::Title, &c[3], out);
            out.push(' ');
            self.paint(Role::Frame, &c[4], out);
        } else if let Some(c) = p.tags.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Dim, &c[2], out);
        } else if let Some(c) = p.ran.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Dim, &c[2], out);
            out.push(' ');
            self.paint(Role::Prompt, "❯", out);
            out.push(' ');
            self.command(&c[3], true, out);
            return true;
        } else if let Some(c) = p.planned_command.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Keyword, &c[2], out);
            out.push(' ');
            self.paint(Role::Prompt, "❯", out);
            out.push(' ');
            self.command(&c[3], true, out);
            return true;
        } else if let Some(c) = p.planned_step.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Keyword, &c[2], out);
            self.inline(&c[3], None, Text::Strings, out);
        } else if let Some(c) = p.call.captures(line) {
            out.push_str(&c[1]);
            self.inline(&c[2], None, Text::Strings, out);
        } else if let Some(c) = p.detail.captures(line) {
            out.push_str(&c[1]);
            match &c[2] {
                "→" => {
                    self.paint(Role::Frame, "→", out);
                    self.paint(Role::Label, &c[3], out);
                }
                "?" | "expect:" => {
                    self.paint(Role::Dim, &c[2], out);
                    self.paint(Role::Label, &c[3], out);
                }
                keyword => {
                    self.paint(Role::Keyword, keyword, out);
                    self.inline(&c[3], None, Text::Strings, out);
                }
            }
        } else if let Some(c) = p.say.captures(line) {
            out.push_str(&c[1]);
            let role = match &c[2] {
                "⚠ " => Role::Warn,
                "✓ " => Role::Ok,
                _ => Role::Say,
            };
            self.paint(role, "▌", out);
            if c[2].trim().is_empty() {
                out.push(' ');
            } else {
                self.paint(role, &c[2], out);
            }
            self.paint(role, &strip_marks(&c[3]), out);
        } else if let Some(c) = p.stage_end.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Ok, "✓", out);
            out.push(' ');
            self.paint(Role::Dim, &c[2], out);
        } else if let Some(c) = p.status.captures(line) {
            out.push_str(&c[1]);
            let (mark_role, text_role) = match &c[2] {
                "✓" => (Role::Ok, Some(Role::Title)),
                "✗" => (Role::Error, Some(Role::Title)),
                "■" => (Role::Warn, Some(Role::Title)),
                _ => (Role::Warn, Some(Role::Warn)),
            };
            self.paint(mark_role, &c[2], out);
            out.push(' ');
            self.inline(&c[3], text_role, Text::Strings, out);
        } else if let Some(c) = p.quiet.captures(line) {
            out.push_str(&c[1]);
            self.paint(Role::Dim, &c[2], out);
            self.inline(&c[3], Some(Role::Dim), Text::Plain, out);
        } else {
            self.inline(line, None, Text::Strings, out);
        }
        false
    }

    /// A stage's banner: `━━ 2/4 Title ━━━━ approved ━━`, with the outcome in its color.
    fn banner(self, c: &regex::Captures<'_>, out: &mut String) {
        self.paint(Role::Frame, "━━ ", out);
        self.paint(Role::Dim, &c[1], out);
        out.push(' ');
        self.paint(Role::Title, &strip_marks(&c[2]), out);
        out.push(' ');
        self.paint(Role::Frame, &c[3], out);
        out.push(' ');
        let outcome = &c[4];
        let role =
            if outcome.starts_with("approved") || outcome == "continued" || outcome == "started" {
                Role::Ok
            } else if outcome.starts_with("not ") {
                Role::Error
            } else {
                Role::Warn
            };
        self.paint(role, outcome, out);
        self.paint(Role::Frame, " ━━", out);
    }

    /// Captured values: a `name = value` pair, or several apart by `  ·  `, with a dim tail
    /// such as `(asked)`. The padding before ` = ` that lines up a step's captures stays with
    /// the name.
    fn captured(self, text: &str, out: &mut String) {
        let (pairs, tail) = match text.rsplit_once("  (") {
            Some((pairs, tail)) if tail.ends_with(')') => (pairs, Some(tail)),
            _ => (text, None),
        };
        for (index, pair) in pairs.split("  ·  ").enumerate() {
            if index > 0 {
                self.paint(Role::Frame, "  ·  ", out);
            }
            match pair.split_once(" = ") {
                Some((name, value)) => {
                    self.paint(Role::Label, name, out);
                    self.paint(Role::Frame, " = ", out);
                    self.inline(value, Some(Role::Value), Text::Plain, out);
                }
                None => self.inline(pair, Some(Role::Label), Text::Plain, out),
            }
        }
        if let Some(tail) = tail {
            self.paint(Role::Faint, &format!("  ({tail}"), out);
        }
    }

    /// A later line of a command broken across lines: its indent, then more of the command.
    fn continuation(self, line: &str, out: &mut String) -> bool {
        let body = line.trim_start_matches(' ');
        out.push_str(&line[..line.len() - body.len()]);
        self.command(body, false, out);
        true
    }

    /// The words of a command, with the ` \` that ends a broken line in the frame color.
    /// On a command's `first` line, the first word is the executable.
    fn command(self, text: &str, first: bool, out: &mut String) {
        let (body, broken) = match text.strip_suffix(" \\") {
            Some(body) => (body, true),
            None => (text, false),
        };
        let mut rest = body;
        if first {
            // Only a plain word is colored as the executable; a value keeps its own color.
            let end = rest.find(' ').unwrap_or(rest.len());
            let word = &rest[..end];
            let plain = !word.is_empty()
                && !word.contains('=')
                && !word.starts_with(['\'', '$', '<', '«', VALUE_OPEN, PREFIX_OPEN]);
            if plain {
                match word.rfind('/') {
                    Some(slash) => {
                        self.paint(Role::Dim, &word[..=slash], out);
                        self.paint(Role::Exe, &word[slash + 1..], out);
                    }
                    None => self.paint(Role::Exe, word, out),
                }
                rest = &rest[end..];
            }
        }
        self.inline(rest, None, Text::Command, out);
        if broken {
            out.push(' ');
            self.paint(Role::Frame, "\\", out);
        }
    }

    /// Plain command text: a word that starts with `-` is a flag, and any word holding `/`
    /// dims its directory part. `word_start` tells whether `text` starts a word, as opposed
    /// to continuing one after a value.
    fn command_words(self, text: &str, word_start: bool, out: &mut String) {
        let text = strip_marks(text);
        for (index, word) in text.split(' ').enumerate() {
            if index > 0 {
                out.push(' ');
            }
            let starts = index > 0 || word_start;
            if starts && word.len() > 1 && word.starts_with('-') {
                match word.split_once('=') {
                    Some((flag, value)) => {
                        self.paint(Role::Keyword, &format!("{flag}="), out);
                        self.path(value, out);
                    }
                    None => self.paint(Role::Keyword, word, out),
                }
            } else {
                self.path(word, out);
            }
        }
    }

    /// A word that may be a path: everything up to the last `/` is dim.
    fn path(self, word: &str, out: &mut String) {
        match word.rfind('/') {
            Some(slash) => {
                self.paint(Role::Dim, &word[..=slash], out);
                out.push_str(&word[slash + 1..]);
            }
            None => out.push_str(word),
        }
    }

    /// `╭─ korin ─ <title> ─ <cwd> ─ <n> stages`. The title may itself hold ` ─ `, so the
    /// last two fields are split off from the right.
    fn intro_top(self, rest: &str, out: &mut String) {
        self.paint(Role::Frame, "╭─ ", out);
        self.paint(Role::Brand, "korin", out);
        let mut fields = rest.rsplitn(3, " ─ ");
        let (count, cwd, title) = (fields.next(), fields.next(), fields.next());
        if let (Some(count), Some(cwd), Some(title)) = (count, cwd, title) {
            self.paint(Role::Frame, " ─ ", out);
            self.paint(Role::Title, &strip_marks(title), out);
            self.paint(Role::Frame, " ─ ", out);
            self.paint(Role::Path, cwd, out);
            self.paint(Role::Frame, " ─ ", out);
            self.paint(Role::Dim, count, out);
        } else {
            self.paint(Role::Frame, " ─ ", out);
            self.inline(rest, None, Text::Plain, out);
        }
    }

    /// Colors the values, masked secrets and placeholders inside a piece of text, and the
    /// text between them as `mode` says. Other text takes `base`, or no color.
    fn inline(self, text: &str, base: Option<Role>, mode: Text, out: &mut String) {
        let mut last = 0;
        for m in patterns().inline.find_iter(text) {
            self.between(text, last, m.start(), base, mode, out);
            let token = m.as_str();
            if let Some(value) = token
                .strip_prefix(VALUE_OPEN)
                .and_then(|t| t.strip_suffix(VALUE_CLOSE))
            {
                self.paint(Role::Value, &strip_marks(value), out);
            } else if let Some(prefix) = token
                .strip_prefix(PREFIX_OPEN)
                .and_then(|t| t.strip_suffix(PREFIX_CLOSE))
            {
                self.paint(Role::Prefix, prefix, out);
            } else if token.starts_with('…') {
                self.paint(Role::Dim, token, out);
            } else if token.starts_with('«') {
                self.paint(Role::Secret, token, out);
            } else if token.starts_with('<') {
                self.paint(Role::Value, token, out);
            } else if mode == Text::Strings {
                // A quoted string: green, with any placeholders inside it still marked.
                self.inline(token, Some(Role::Str), Text::Plain, out);
            } else {
                self.between(text, m.start(), m.end(), base, mode, out);
            }
            last = m.end();
        }
        self.between(text, last, text.len(), base, mode, out);
    }

    /// The text from `start` to `end` that holds no value, colored as `mode` says.
    fn between(
        self,
        text: &str,
        start: usize,
        end: usize,
        base: Option<Role>,
        mode: Text,
        out: &mut String,
    ) {
        if mode == Text::Command {
            // Split the piece into runs inside and outside shell quotes. The quote state
            // comes from the whole text before the piece, values included, because a value
            // may hold quoting such as `'\''`.
            let mut state = quote_scan(Quote::None, &text[..start]);
            let mut run_start = start;
            let mut at = start;
            while at < end {
                let (next, len) = quote_step(state, &text[at..end]);
                let inside_before = state != Quote::None;
                let inside_after = next != Quote::None;
                if inside_after && !inside_before {
                    self.command_run(text, run_start, at, false, out);
                    run_start = at;
                } else if inside_before && !inside_after {
                    self.command_run(text, run_start, at + len, true, out);
                    run_start = at + len;
                }
                state = next;
                at += len;
            }
            self.command_run(text, run_start, end, state != Quote::None, out);
        } else {
            self.plain(&text[start..end], base, out);
        }
    }

    /// One run of command text, inside shell quotes (green) or outside them.
    fn command_run(self, text: &str, start: usize, end: usize, quoted: bool, out: &mut String) {
        if start >= end {
            return;
        }
        if quoted {
            self.paint(Role::Str, &strip_marks(&text[start..end]), out);
        } else {
            let word_start = text[..start].is_empty() || text[..start].ends_with(' ');
            self.command_words(&text[start..end], word_start, out);
        }
    }

    fn plain(self, text: &str, base: Option<Role>, out: &mut String) {
        let text = strip_marks(text);
        match base {
            Some(role) => self.paint(role, &text, out),
            None => out.push_str(&text),
        }
    }
}

struct Patterns {
    shell: Regex,
    note: Regex,
    comment: Regex,
    banner: Regex,
    captured: Regex,
    say: Regex,
    poll: Regex,
    stage: Regex,
    tags: Regex,
    stage_end: Regex,
    ran: Regex,
    planned_command: Regex,
    planned_step: Regex,
    call: Regex,
    detail: Regex,
    status: Regex,
    quiet: Regex,
    inline: Regex,
}

/// A row and the step id at its right edge, if it has one: `(row, Some((gap, id)))`, where
/// `gap` is the padding before the id, as [`crate::render::with_ids`] writes it.
fn split_id(line: &str) -> (&str, Option<(&str, &str)>) {
    let Some(open) = line.find(ID_OPEN) else {
        return (line, None);
    };
    let id = line[open + ID_OPEN.len_utf8()..].trim_end_matches(ID_CLOSE);
    let row = line[..open].trim_end_matches(' ');
    (row, Some((&line[row.len()..open], id)))
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let re = |s: &str| Regex::new(s).expect("theme pattern compiles");
        Patterns {
            // A command in the run log, as a shell shows it: `$ echo hi`.
            shell: re(r"^(\s*)\$ (.*)$"),
            // A note under a command: `  ↳ status = available`.
            note: re(r"^(\s*)↳ (.*)$"),
            // korin's own line in the run log: `# note: snapshot started`.
            comment: re(r"^(\s*)# (.*)$"),
            // A stage's banner in the run log: `━━ 2/4 Title ━━━━ approved ━━`.
            banner: re(r"^━━ (\d+/\d+|preflight ·) (.*) (━+) ([^━]+?) ━━$"),
            // Captured or given values: `  → ready = 3  ·  wanted = 3`.
            captured: re(r"^(\s*)→ (.*)$"),
            // A message from the wizard's author: `  ▌ text`, `  ▌⚠ text`, `  ▌✓ text`.
            say: re(r"^(\s*)▌(⚠ |✓ | )(.*)$"),
            // A poll's lines: `  ↻ try 2 · 1s  n = 2`.
            poll: re(r"^(\s*)↻ (.*)$"),
            // The rule that starts a stage: `━━ Stage 1/2 · Title ━━━━`.
            stage: re(r"^(\s*)━━ (Stage \d+/\d+) · (.*?) (━+)$"),
            // The plan's tags under a stage rule: `  read-only, gate; valid --from start`.
            tags: re(r"^(\s+)((?:read-only|mutating), (?:gate|no gate|pause); .*)$"),
            // The stage-end line: `  ✓ stage 2 done · 4 commands`.
            stage_end: re(r"^(\s*)✓ ((?:stage \d+|preflight) done(?: · .*)?)$"),
            // A command as it runs: `  2.1 ❯ echo hi`.
            ran: re(r"^(\s*)(\d+(?:\.\d+)*) ❯ (.*)$"),
            // A command in a plan or at a gate: `  read ❯ echo hi`. Its id is not in the text.
            planned_command: re(
                r"^(\s*)(read|mutate|script read|script mutate|interactive) ❯ (.*)$",
            ),
            // Any other step in a plan or at a gate: `  when x == "y"`.
            planned_step: re(
                r"^(\s*)(when|each|poll|note|warn|record|confirm|ask|assert)\b(.*)$",
            ),
            // A template call: `  aws.identity() as me`.
            call: re(r"^(\s*)([A-Za-z_][A-Za-z0-9_]*\.[A-Za-z_][A-Za-z0-9_]*\(.*)$"),
            // Lines under a step: captures, expects, `env`, a poll's `until` and `fail`.
            detail: re(r"^(\s+)(→|\?|expect:|env|until|fail)(\s.*)$"),
            // Outcomes: `✓ done`, `✗ failed`, `■ cancelled`, `⚠ warning`.
            status: re(r"^(\s*)(✓|✗|■|⚠) (.*)$"),
            // Bookkeeping lines that should not draw the eye.
            quiet: re(
                r"^(\s+)(journal:|approved by --yes|… waiting|next:|output withheld:|used at|nothing ran)(.*)$",
            ),
            inline: re(&format!(
                r#"{PREFIX_OPEN}[^{PREFIX_CLOSE}]*{PREFIX_CLOSE}|…\(\+[0-9.]+k?\)|{VALUE_OPEN}[^{VALUE_CLOSE}]*{VALUE_CLOSE}|«[^»]*»|<[A-Za-z_][\w.]*(?: ← [0-9.]+)?>|"(?:[^"\\]|\\.)*""#
            )),
        }
    })
}

/// The nearest color in the xterm 256-color palette: the 6×6×6 cube or the gray ramp.
fn to_256(Rgb(r, g, b): Rgb) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest = |c: u8| -> u8 {
        let mut best = 0u8;
        for (i, step) in (0u8..).zip(STEPS) {
            if c.abs_diff(step) < c.abs_diff(STEPS[usize::from(best)]) {
                best = i;
            }
        }
        best
    };
    let (ri, gi, bi) = (nearest(r), nearest(g), nearest(b));
    let cube = (
        STEPS[usize::from(ri)],
        STEPS[usize::from(gi)],
        STEPS[usize::from(bi)],
    );
    let average = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let gray_index = u8::try_from(average.saturating_sub(8) / 10)
        .unwrap_or(23)
        .min(23);
    let gray = 8 + 10 * gray_index;
    let distance = |(x, y, z): (u8, u8, u8)| {
        u32::from(r.abs_diff(x)).pow(2)
            + u32::from(g.abs_diff(y)).pow(2)
            + u32::from(b.abs_diff(z)).pow(2)
    };
    if distance(cube) <= distance((gray, gray, gray)) {
        16 + 36 * ri + 6 * gi + bi
    } else {
        232 + gray_index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRUE: Theme = Theme {
        depth: Depth::TrueColor,
        icons: Icons::Plain,
    };

    fn strip_ansi(text: &str) -> String {
        Regex::new("\x1b\\[[0-9;]*m")
            .unwrap()
            .replace_all(text, "")
            .into_owned()
    }

    #[test]
    fn color_never_changes_the_visible_text() {
        let lines = [
            "╭─ korin ─ Say ─ hello ─ ~/demo ─ 2 stages",
            "╰─❯ korin run w.korin",
            "━━ Stage 1/2 · Greet ━━━━━━━━━━",
            "  read-only, gate; valid --from start",
            "  ✓ stage 1 done · 2 commands",
            "  2.1 ❯ aws s3 cp \\\n          --profile \u{e000}prod\u{e001} \\\n          /a/b/c.json",
            "  2.2  read ❯ x --out=/tmp/y \u{e000}dir\u{e001}/rest-of \\\n    ./rel 'a b/c'",
            "  1.1  read ❯ echo 'hi' <message ← 2.1> «secret:pw»",
            "  1.2  note \"greeted {x}\"",
            "  2.1 ❯ echo \u{e000}'hi susan'\u{e001}",
            "        → message, items [list]",
            "    expect: gone",
            "✓ done",
            "  journal: /tmp/x",
            "  ⚠ careful",
            "  3  aws.identity() as me",
            "  4.1 ❯ git tag --message 'Release v0.2.0' $'a\\'b' 'it'\\''s'",
            "  4.2 ❯ ./scripts/run.sh \u{e002}<pwd>\u{e003}/a.txt '\u{e002}<work>\u{e003}/my file'",
            "  4.3 ❯ \u{e000}tool\u{e001} 'hi \u{e000}susan\u{e001}'",
            "━━ 2/4 Snapshot the cluster ━━━━━━━━━━ approved ━━",
            "━━ preflight · Look around ━━━━━━━━ skipped: reads `id` ━━",
            "    → ready = 3  ·  wanted = \u{e000}3\u{e001}  (asked)",
            "    → title  = Keep the cart\n      author = grace\n      files  = (absent)",
            "  ↻ try 2 · 1s  n = 2",
            "  $ echo \"${TOKEN}\" \\\n      --flag",
        ];
        for line in lines {
            assert_eq!(strip_ansi(&TRUE.lines(line)), strip_marks(line), "{line}");
            assert_eq!(Theme::PLAIN.lines(line), strip_marks(line), "{line}");
        }
    }

    #[test]
    fn each_capture_line_paints_its_name_and_value() {
        let shown = TRUE.lines("    → title  = Keep\n      author = grace\n      plain text = no");
        let label = "\x1b[38;2;8;189;186m";
        for name in ["title ", "author"] {
            assert!(
                shown.contains(&format!("{label}{name}\x1b[0m")),
                "{shown:?}"
            );
        }
        // A line indented further is not one of the captures.
        let shown = TRUE.lines("    → title = Keep\n        deeper = x");
        assert!(!shown.contains(&format!("{label}deeper")), "{shown:?}");
    }

    #[test]
    fn substituted_values_and_secrets_are_colored() {
        let shown = TRUE.lines("  2.1 ❯ echo \u{e000}susan\u{e001} «secret:pw»");
        assert!(
            shown.contains("\x1b[38;2;51;177;255msusan\x1b[0m"),
            "{shown:?}"
        );
        assert!(
            shown.contains("\x1b[38;2;238;83;150m«secret:pw»\x1b[0m"),
            "{shown:?}"
        );
    }

    #[test]
    fn broken_commands_color_flags_paths_and_continuations() {
        let shown = TRUE.lines("  2.1 ❯ aws s3 cp \\\n      --file /a/b/c.json");
        let dim = "\x1b[38;2;123;124;126m";
        let keyword = "\x1b[38;2;120;169;255m";
        assert!(
            shown.contains(&format!("{keyword}--file\x1b[0m")),
            "{shown:?}"
        );
        assert!(
            shown.contains(&format!("{dim}/a/b/\x1b[0mc.json")),
            "{shown:?}"
        );
        assert!(shown.contains("\x1b[38;2;83;83;83m\\\x1b[0m"), "{shown:?}");
        // A dash after a value continues the value's word; it is not a flag.
        let shown = TRUE.lines("  2.1 ❯ echo \u{e000}x\u{e001}-backup");
        assert!(!shown.contains(keyword), "{shown:?}");
    }

    #[test]
    fn the_executable_is_bold_and_a_value_keeps_its_color() {
        let exe = "\x1b[1;38;2;242;244;248m";
        let shown = TRUE.lines("  2.1 ❯ git status");
        assert!(shown.contains(&format!("{exe}git\x1b[0m")), "{shown:?}");
        let shown = TRUE.lines("  read ❯ ./scripts/run.sh x");
        assert!(
            shown.contains(&format!(
                "\x1b[38;2;123;124;126m./scripts/\x1b[0m{exe}run.sh"
            )),
            "{shown:?}"
        );
        let shown = TRUE.lines("  2.1 ❯ \u{e000}tool\u{e001} x");
        assert!(!shown.contains(exe), "{shown:?}");
        // A continuation line has no executable.
        let shown = TRUE.lines("  2.1 ❯ aws s3 cp \\\n      next");
        assert_eq!(shown.matches(exe).count(), 1, "{shown:?}");
    }

    #[test]
    fn shell_quoted_arguments_are_green() {
        let green = "\x1b[38;2;37;190;106m";
        let shown = TRUE.lines("  4.1 ❯ git tag --message 'Release v0.2.0'");
        assert!(
            shown.contains(&format!("{green}'Release v0.2.0'\x1b[0m")),
            "{shown:?}"
        );
        let shown = TRUE.lines("  4.1 ❯ echo $'a\\'b'");
        assert!(
            shown.contains(&format!("{green}$'a\\'b'\x1b[0m")),
            "{shown:?}"
        );
        // A value inside quotes keeps the value color; the quotes around it are green.
        let shown = TRUE.lines("  4.1 ❯ echo 'hi \u{e000}susan\u{e001}'");
        assert!(shown.contains(&format!("{green}'hi \x1b[0m")), "{shown:?}");
        assert!(
            shown.contains("\x1b[38;2;51;177;255msusan\x1b[0m"),
            "{shown:?}"
        );
        // A flag after a closed quote is still a flag.
        let shown = TRUE.lines("  4.1 ❯ x 'a b' --flag");
        assert!(
            shown.contains("\x1b[38;2;120;169;255m--flag\x1b[0m"),
            "{shown:?}"
        );
    }

    #[test]
    fn a_shortened_prefix_has_its_own_color() {
        let shown = TRUE.lines("  2.1 ❯ cat \u{e002}<pwd>\u{e003}/a.txt");
        assert!(
            shown.contains("\x1b[38;2;8;189;186m<pwd>\x1b[0m"),
            "{shown:?}"
        );
        let shown = TRUE.lines("      │ wrote \u{e002}<tmp>\u{e003}/x.log");
        assert!(
            shown.contains("\x1b[38;2;8;189;186m<tmp>\x1b[0m"),
            "{shown:?}"
        );
    }

    #[test]
    fn the_progress_line_marks_the_stage_and_a_mutating_next_step() {
        use crate::run::Part;
        let parts = [
            Part::Space(1),
            Part::Mark,
            Part::Space(1),
            Part::Stage("2/4".into()),
            Part::Sep,
            Part::Next {
                text: "touch x".into(),
                mutates: true,
            },
        ];
        assert_eq!(
            strip_ansi(&TRUE.progress(&parts)),
            " ▶ 2/4 · next: ⚠ touch x"
        );
        let nerd = TRUE.with_icons(Icons::Nerd);
        assert_eq!(
            strip_ansi(&nerd.progress(&parts)),
            " \u{f04b} 2/4 · next: \u{f071} touch x"
        );
        // A next step drops its kind and indent; a step that is not a command keeps its words.
        assert_eq!(next_step("    mutate ❯ touch x"), (true, "touch x".into()));
        assert_eq!(
            next_step("    script mutate ❯ ./x.sh"),
            (true, "./x.sh".into())
        );
        assert_eq!(next_step("    read ❯ echo hi"), (false, "echo hi".into()));
        assert_eq!(next_step("    when ok"), (false, "when ok".into()));
        assert_eq!(
            Theme::PLAIN.pane_stage(Mark::Done, "1/4 Check", "3s"),
            " ✓ 1/4 Check  3s"
        );
        assert_eq!(
            Theme::PLAIN.pane_stage(Mark::Current, "2/4 Snapshot", ""),
            " ▶ 2/4 Snapshot"
        );
    }

    #[test]
    fn the_256_color_fallback_picks_close_colors() {
        assert_eq!(to_256(Rgb(0, 0, 0)), 16);
        assert_eq!(to_256(Rgb(255, 255, 255)), 231);
        assert_eq!(to_256(Rgb(0x7b, 0x7c, 0x7e)), 243);
    }
}

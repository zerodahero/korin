//! The progress line: the plan pane while a stage runs.
//!
//! The pane sits between the run log and the live window. While a stage runs it is one line:
//! the stage, the step running now, what comes next or how a poll stands, the step's id and
//! the stage's time. This module chooses the line's parts for the terminal's width; the theme
//! colors them. It never sees a secret: every text it gets is already redacted.

use std::time::Duration;

use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::render::{PREFIX_CLOSE, PREFIX_OPEN, VALUE_CLOSE, VALUE_OPEN};

/// Below this many rows there is no pane at all.
pub const TINY: usize = 6;

/// Where a stage or step stands, as its mark shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Running now: `▶`.
    Current,
    /// Ended well: `✓`.
    Done,
    /// Still to come: no mark.
    Pending,
    /// Skipped: `↷`.
    Skipped,
    /// Failed or stopped: `✗`.
    Failed,
    /// A line under a step, such as its captures: no mark.
    None,
}

/// What a poll is doing, for its part of the progress line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollView {
    pub attempt: usize,
    /// Time since the poll started.
    pub elapsed: Duration,
    /// The time the poll may take in all.
    pub limit: Duration,
    pub phase: Phase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// A try runs, and has run this long.
    Running(Duration),
    /// Waiting this long for the next try.
    Waiting(Duration),
}

/// Bar cells for the time a poll used against its deadline.
const BAR: usize = 10;

/// The narrowest a title gets before it drops.
const TITLE_MIN: usize = 8;

/// The progress line's content, before it is fitted to the terminal.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// `2/4`, or `preflight`.
    pub stage: String,
    pub title: String,
    /// The current top-level step and how many the stage has.
    pub step: Option<(usize, usize)>,
    /// The next step's text, which may hold value and prefix marks.
    pub next: Option<String>,
    /// Whether the next step changes things.
    pub next_mutates: bool,
    pub poll: Option<PollView>,
    /// The running step's id.
    pub id: Option<String>,
    /// How long the stage has run.
    pub elapsed: Duration,
}

/// One part of the progress line, for the theme to color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// The `▶` mark.
    Mark,
    /// A run of spaces.
    Space(usize),
    /// The ` · ` between parts.
    Sep,
    Stage(String),
    Title(String),
    /// `step 2 of 3`.
    Step(String),
    /// `next:`, the next step, and whether it changes things.
    Next {
        text: String,
        mutates: bool,
    },
    /// A poll's try, `try 3`, and how it stands, `1.2s` or `next in 7s`.
    Try {
        attempt: String,
        detail: Option<(bool, String)>,
    },
    /// A poll's time bar: `███░░ 2m10s of 15m`.
    Bar(String),
    Id(String),
    Time(String),
}

/// A part's width in columns. Marks inside text take none.
fn part_width(part: &Part) -> usize {
    let text = |t: &str| {
        t.chars()
            .filter(|c| !matches!(*c, VALUE_OPEN | VALUE_CLOSE | PREFIX_OPEN | PREFIX_CLOSE))
            .map(|c| c.width().unwrap_or(0))
            .sum::<usize>()
    };
    match part {
        Part::Mark => 1,
        Part::Space(n) => *n,
        Part::Sep => 3,
        Part::Stage(t)
        | Part::Title(t)
        | Part::Step(t)
        | Part::Bar(t)
        | Part::Id(t)
        | Part::Time(t) => text(t),
        Part::Next { text: t, mutates } => "next: ".len() + text(t) + if *mutates { 2 } else { 0 },
        Part::Try { attempt, detail } => {
            attempt.width() + detail.as_ref().map_or(0, |(_, d)| 3 + d.width())
        }
    }
}

/// The width of a line of parts.
pub fn width_of(parts: &[Part]) -> usize {
    parts.iter().map(part_width).sum()
}

/// A stage clock: `0:42`, `12:05`, `1:02:03`.
pub fn clock(d: Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// How far the line has been cut down to fit.
#[derive(Debug, Clone, Copy)]
struct Cut {
    /// How many parts dropped, in order: `next:` (or a poll's detail), the poll's bar, the
    /// id, the step.
    dropped: usize,
    /// The most columns the title may take, or `None` for all of it.
    title: Option<usize>,
}

impl Cut {
    fn next(self) -> bool {
        self.dropped < 1
    }
    fn bar(self) -> bool {
        self.dropped < 2
    }
    fn id(self) -> bool {
        self.dropped < 3
    }
    fn step(self) -> bool {
        self.dropped < 4
    }
}

/// The progress line's parts for `width` columns. It is always one row: parts drop in a
/// fixed order until it fits, and the last form, `▶ 2/4 0:42`, is clipped.
pub fn progress_line(p: &Progress, width: usize) -> Vec<Part> {
    let mut cut = Cut {
        dropped: 0,
        title: None,
    };
    let fits = |cut: &Cut| width_of(&layout(p, *cut, width)) <= width;
    while cut.dropped < 4 {
        if fits(&cut) {
            return layout(p, cut, width);
        }
        cut.dropped += 1;
    }
    if fits(&cut) {
        return layout(p, cut, width);
    }
    // The title gives up columns down to its minimum, then drops. Laid out for no width,
    // the line has its narrowest gap, so this is what it needs without a title.
    let fixed = width_of(&layout(
        p,
        Cut {
            title: Some(0),
            ..cut
        },
        0,
    ));
    let room = width.saturating_sub(fixed + 1);
    cut.title = Some(if room >= TITLE_MIN { room } else { 0 });
    let parts = layout(p, cut, width);
    if width_of(&parts) <= width {
        return parts;
    }
    // Even `▶ 2/4 0:42` does not fit: clip it as one piece of text.
    let plain = format!("▶ {} {}", p.stage, clock(p.elapsed));
    vec![Part::Stage(clip(&plain, width.max(1)))]
}

fn layout(p: &Progress, cut: Cut, width: usize) -> Vec<Part> {
    let mut left = vec![
        Part::Space(1),
        Part::Mark,
        Part::Space(1),
        Part::Stage(p.stage.clone()),
    ];
    match cut.title {
        None => {
            left.push(Part::Space(1));
            left.push(Part::Title(p.title.clone()));
        }
        Some(0) => {}
        Some(room) => {
            left.push(Part::Space(1));
            left.push(Part::Title(clip(&p.title, room)));
        }
    }
    if cut.step() {
        if let Some((n, m)) = p.step {
            left.push(Part::Sep);
            left.push(Part::Step(format!("step {n} of {m}")));
        }
        if let Some(poll) = &p.poll {
            left.push(Part::Sep);
            let detail = cut.next().then(|| match poll.phase {
                Phase::Running(took) => (true, format!("{:.1}s", took.as_secs_f64())),
                Phase::Waiting(left) => (
                    false,
                    format!("next in {}s", left.as_millis().div_ceil(1000)),
                ),
            });
            left.push(Part::Try {
                attempt: format!("try {}", poll.attempt),
                detail,
            });
        }
    }
    if let Some(poll) = &p.poll {
        if cut.bar() {
            left.push(Part::Sep);
            left.push(Part::Bar(bar(poll)));
        }
    } else if cut.next()
        && let Some(next) = &p.next
    {
        left.push(Part::Sep);
        left.push(Part::Next {
            text: next.clone(),
            mutates: p.next_mutates,
        });
    }
    let mut right = Vec::new();
    if cut.id()
        && let Some(id) = &p.id
    {
        right.push(Part::Id(id.clone()));
        right.push(Part::Space(2));
    }
    right.push(Part::Time(clock(p.elapsed)));
    let used = width_of(&left) + width_of(&right);
    // The `next:` text gives up columns before anything drops, down to a few words.
    if used + 2 > width
        && let Some(Part::Next { text, mutates }) = left.last().cloned()
    {
        let have = part_width(&Part::Next {
            text: text.clone(),
            mutates: false,
        }) - "next: ".len();
        let over = used + 2 - width;
        if have >= over + TITLE_MIN {
            left.pop();
            left.push(Part::Next {
                text: clip(&text, have - over),
                mutates,
            });
        }
    }
    let used = width_of(&left) + width_of(&right);
    let gap = width.saturating_sub(used).max(2);
    left.push(Part::Space(gap));
    left.extend(right);
    left
}

/// A poll's time bar: the time used against its deadline, then the times.
fn bar(view: &PollView) -> String {
    let used = view.elapsed.as_millis();
    let limit = view.limit.as_millis().max(1);
    // Rounded to the nearest cell, and never past the end.
    let filled = usize::try_from((used * BAR as u128 * 2 + limit) / (limit * 2))
        .unwrap_or(BAR)
        .min(BAR);
    format!(
        "{}{} {} of {}",
        "█".repeat(filled),
        "░".repeat(BAR - filled),
        short_duration(view.elapsed),
        short_duration(view.limit)
    )
}

/// A duration as a poll shows it: `7s`, `2m10s`, `15m`, `1h`.
pub fn short_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m{s:02}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h{m:02}m"),
    }
}

/// Cuts a line that may hold value and prefix marks to `width` columns, ending it with `…`.
/// An open mark is closed, so the theme still pairs them. The line must not hold escape
/// sequences yet.
pub fn clip(line: &str, width: usize) -> String {
    let is_mark = |c: char| matches!(c, VALUE_OPEN | VALUE_CLOSE | PREFIX_OPEN | PREFIX_CLOSE);
    let visible: usize = line
        .chars()
        .filter(|c| !is_mark(*c))
        .map(|c| c.width().unwrap_or(0))
        .sum();
    if visible <= width {
        return line.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let mut open: Option<char> = None;
    for c in line.chars() {
        if is_mark(c) {
            open = match c {
                VALUE_OPEN => Some(VALUE_CLOSE),
                PREFIX_OPEN => Some(PREFIX_CLOSE),
                _ => None,
            };
            out.push(c);
            continue;
        }
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        used += w;
        out.push(c);
    }
    if let Some(close) = open {
        out.push(close);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress() -> Progress {
        Progress {
            stage: "2/4".into(),
            title: "Snapshot the cluster".into(),
            step: Some((2, 3)),
            next: Some("aws rds wait db-cluster-snapshot-available".into()),
            next_mutates: true,
            poll: None,
            id: Some("2.2".into()),
            elapsed: Duration::from_secs(42),
        }
    }

    /// The line as plain text, with `▶` for the mark.
    fn text(parts: &[Part]) -> String {
        parts
            .iter()
            .map(|part| match part {
                Part::Mark => "▶".to_string(),
                Part::Space(n) => " ".repeat(*n),
                Part::Sep => " · ".to_string(),
                Part::Next { text, mutates } => {
                    format!("next: {}{text}", if *mutates { "⚠ " } else { "" })
                }
                Part::Try { attempt, detail } => match detail {
                    Some((_, d)) => format!("{attempt} · {d}"),
                    None => attempt.clone(),
                },
                Part::Stage(t)
                | Part::Title(t)
                | Part::Step(t)
                | Part::Bar(t)
                | Part::Id(t)
                | Part::Time(t) => t.clone(),
            })
            .collect()
    }

    #[test]
    fn a_wide_line_shows_every_part_with_id_and_time_at_the_right() {
        let parts = progress_line(&progress(), 120);
        let line = text(&parts);
        assert_eq!(width_of(&parts), 120, "{line}");
        assert!(
            line.starts_with(
                " ▶ 2/4 Snapshot the cluster · step 2 of 3 · next: ⚠ aws rds wait db-cluster-snapshot-available"
            ),
            "{line}"
        );
        assert!(line.ends_with("2.2  0:42"), "{line}");
    }

    #[test]
    fn a_narrow_line_drops_parts_in_order_and_stays_one_row() {
        let p = progress();
        let at = |w: usize| text(&progress_line(&p, w));
        // The next step's text is cut first, then it drops.
        assert!(
            at(80).contains("next: ⚠ aws rds wait db-…  2.2  0:42"),
            "{}",
            at(80)
        );
        assert_eq!(
            at(55),
            " ▶ 2/4 Snapshot the cluster · step 2 of 3     2.2  0:42"
        );
        // Then the id, then the step.
        assert_eq!(at(50), " ▶ 2/4 Snapshot the cluster · step 2 of 3     0:42");
        assert_eq!(at(44), " ▶ 2/4 Snapshot the cluster             0:42");
        // Then the title is cut, then it drops; the last form is clipped.
        assert_eq!(at(24), " ▶ 2/4 Snapshot t…  0:42");
        assert_eq!(at(20), " ▶ 2/4          0:42");
        assert_eq!(at(10), "▶ 2/4 0:42");
        assert_eq!(at(5), "▶ 2/…");
        for width in 1..=130 {
            let parts = progress_line(&p, width);
            assert!(
                width_of(&parts) <= width.max(1),
                "{width}: {}",
                text(&parts)
            );
        }
    }

    #[test]
    fn a_poll_shows_its_try_and_time_bar_in_place_of_next() {
        let mut p = progress();
        p.poll = Some(PollView {
            attempt: 3,
            elapsed: Duration::from_secs(130),
            limit: Duration::from_mins(15),
            phase: Phase::Waiting(Duration::from_millis(6200)),
        });
        let line = text(&progress_line(&p, 120));
        assert!(
            line.contains("step 2 of 3 · try 3 · next in 7s · █░░░░░░░░░ 2m10s of 15m"),
            "{line}"
        );
        assert!(!line.contains("next:"), "{line}");
        p.poll.as_mut().unwrap().phase = Phase::Running(Duration::from_millis(1200));
        assert!(text(&progress_line(&p, 120)).contains("try 3 · 1.2s"));
        // Narrow: the try's detail goes first, then the bar.
        let line = text(&progress_line(&p, 70));
        assert!(line.contains("try 3"), "{line}");
        assert!(!line.contains("1.2s"), "{line}");
    }

    #[test]
    fn without_a_next_step_or_an_id_the_line_says_less() {
        let mut p = progress();
        p.next = None;
        p.id = None;
        p.step = None;
        let line = text(&progress_line(&p, 60));
        assert!(line.starts_with(" ▶ 2/4 Snapshot the cluster "), "{line}");
        assert!(line.ends_with(" 0:42"), "{line}");
        assert!(!line.contains('·'), "{line}");
    }

    #[test]
    fn the_clock_reads_minutes_and_hours() {
        assert_eq!(clock(Duration::from_secs(42)), "0:42");
        assert_eq!(clock(Duration::from_secs(725)), "12:05");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn clip_cuts_to_the_width_and_closes_marks() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(clip("abcdefghij", 5), "abcd…");
        let marked = format!("ab{VALUE_OPEN}cdefgh{VALUE_CLOSE}");
        assert_eq!(clip(&marked, 5), format!("ab{VALUE_OPEN}cd{VALUE_CLOSE}…"));
    }
}

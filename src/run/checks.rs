//! The marks the operator gives `check` steps in a run, and how the report shows them.
//!
//! A mark belongs to an occurrence: the step's id plus the index of each `each` around it,
//! such as `2.3[1]`. A check that holds no mark at the end of the run was not reached.

use crate::ir::{Program, Stage, Step, StepKind};

/// What the operator answered at a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    Skip,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
            Outcome::Skip => "skip",
        }
    }
}

/// The word for a mark's outcome, or for none.
pub fn word(outcome: Option<Outcome>) -> &'static str {
    outcome.map_or("not reached", Outcome::word)
}

/// One occurrence of a check, as shown to the operator.
#[derive(Debug, Clone)]
pub struct Mark {
    /// The occurrence key, such as `2.3[1]`.
    pub key: String,
    /// The check step's id, such as `2.3`.
    pub step: String,
    /// The stage's number.
    pub stage: usize,
    /// The index of the stage's top-level step that holds the check, so a retry knows
    /// which marks it replays.
    pub top: usize,
    /// The title as shown: redacted and on one line.
    pub title: String,
    /// `None` until the operator marks it, and again once a retry replays it.
    pub outcome: Option<Outcome>,
    /// The operator's note, redacted and on one line. Empty for none.
    pub note: String,
}

/// Every mark of a run, in the order the checks were shown.
#[derive(Debug, Default)]
pub struct Marks {
    marks: Vec<Mark>,
}

impl Marks {
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Mark> {
        self.marks.iter_mut().find(|m| m.key == key)
    }

    /// Records that a check is shown, with no mark yet. A mark the same occurrence held,
    /// from an attempt a retry replays, is replaced.
    pub fn shown(&mut self, mark: Mark) {
        match self.marks.iter_mut().find(|m| m.key == mark.key) {
            Some(old) => *old = mark,
            None => self.marks.push(mark),
        }
    }

    /// A retry runs stage `stage` again from its top-level step `from`: the marks it
    /// replays no longer count until the new attempt marks them again.
    pub fn supersede(&mut self, stage: usize, from: usize) {
        for mark in &mut self.marks {
            if mark.stage == stage && mark.top >= from {
                mark.outcome = None;
            }
        }
    }

    /// Whether any check holds a mark.
    pub fn any_marked(&self) -> bool {
        self.marks.iter().any(|m| m.outcome.is_some())
    }

    /// Whether any check failed.
    pub fn any_failed(&self) -> bool {
        self.marks.iter().any(|m| m.outcome == Some(Outcome::Fail))
    }

    /// One row per occurrence, in program order: `(key, title, outcome, note)`. A check
    /// never shown, such as one in a skipped stage or an `each` that never ran, has one row.
    pub fn rows(&self, program: &Program) -> Vec<(String, String, Option<Outcome>, String)> {
        let mut rows = Vec::new();
        for (step, check) in static_checks(program) {
            let mut found = false;
            for mark in self.marks.iter().filter(|m| m.step == step.id) {
                found = true;
                rows.push((
                    mark.key.clone(),
                    mark.title.clone(),
                    mark.outcome,
                    mark.note.clone(),
                ));
            }
            if !found {
                let title = crate::render::interpolated(
                    program,
                    &check.title,
                    &crate::render::Placeholders,
                    false,
                );
                rows.push((step.id.clone(), one_line(&title), None, String::new()));
            }
        }
        rows
    }

    /// The counts, such as `checks: 9 pass · 1 fail · 2 skip · 1 not reached`, leaving out
    /// zeros. `None` when the program has no check.
    pub fn summary(&self, program: &Program) -> Option<String> {
        let rows = self.rows(program);
        if rows.is_empty() {
            return None;
        }
        let count = |o: Option<Outcome>| rows.iter().filter(|r| r.2 == o).count();
        let parts: Vec<String> = [
            (count(Some(Outcome::Pass)), "pass"),
            (count(Some(Outcome::Fail)), "fail"),
            (count(Some(Outcome::Skip)), "skip"),
            (count(None), "not reached"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        Some(format!("checks: {}", parts.join(" · ")))
    }

    /// The report's `## Checks` table. `None` when the program has no check.
    pub fn table(&self, program: &Program) -> Option<String> {
        use std::fmt::Write as _;
        let rows = self.rows(program);
        if rows.is_empty() {
            return None;
        }
        let mut out =
            String::from("\n## Checks\n\n| Check | Title | Outcome | Note |\n|---|---|---|---|\n");
        for (key, title, outcome, note) in rows {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                cell(&key),
                cell(&title),
                word(outcome),
                cell(&note)
            );
        }
        Some(out)
    }
}

/// Every `check` step of the program, in program order, inside blocks and templates too.
pub fn static_checks(program: &Program) -> Vec<(&Step, &crate::ir::Check)> {
    let mut out = Vec::new();
    for stage in program.preflight.iter().chain(program.stages.iter()) {
        walk(&stage.steps, &mut out);
    }
    out
}

/// How many `check` steps a stage holds, at any depth.
pub fn count(stage: &Stage) -> usize {
    let mut out = Vec::new();
    walk(&stage.steps, &mut out);
    out.len()
}

fn walk<'p>(steps: &'p [Step], out: &mut Vec<(&'p Step, &'p crate::ir::Check)>) {
    for step in steps {
        match &step.kind {
            StepKind::Check(check) => out.push((step, check)),
            StepKind::When { body, .. }
            | StepKind::Each { body, .. }
            | StepKind::Poll { body, .. }
            | StepKind::Call { body, .. } => walk(body, out),
            _ => {}
        }
    }
}

/// The occurrence key of a check: its id, then each `[n]` in its run path. The path
/// `s2.3[1].1` of step `2.3.1` gives `2.3.1[1]`.
pub fn occurrence(id: &str, path: &str) -> String {
    let mut key = id.to_string();
    let mut rest = path;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find(']') else {
            break;
        };
        key.push_str(&rest[open..=open + close]);
        rest = &rest[open + close + 1..];
    }
    key
}

/// The index of the stage's top-level step in a run path: `s2.3[1].1` gives 2.
pub fn top_index(path: &str) -> usize {
    let after = path.split_once('.').map_or("", |(_, rest)| rest);
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<usize>().unwrap_or(1).saturating_sub(1)
}

/// Text on one line: line breaks and tabs become spaces, and other control characters go.
/// Redact before this, so a secret that spans a line break is still found.
pub fn one_line(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// A Markdown table cell: `|` escaped, so the text stays in its cell.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occurrence_keys_hold_each_index() {
        assert_eq!(occurrence("2.3", "s2.3"), "2.3");
        assert_eq!(occurrence("2.3.1", "s2.3[1].1"), "2.3.1[1]");
        assert_eq!(occurrence("2.3.1.1", "s2.3[0].1[2].1"), "2.3.1.1[0][2]");
        assert_eq!(top_index("s2.3[1].1"), 2);
        assert_eq!(top_index("p.1"), 0);
    }

    #[test]
    fn text_goes_on_one_line_and_stays_in_its_cell() {
        assert_eq!(one_line("a\nb\tc\u{1b}[31md"), "a b c[31md");
        assert_eq!(cell("a | b"), "a \\| b");
    }

    fn mark(key: &str, stage: usize, top: usize, outcome: Option<Outcome>) -> Mark {
        Mark {
            key: key.into(),
            step: key.into(),
            stage,
            top,
            title: String::new(),
            outcome,
            note: String::new(),
        }
    }

    #[test]
    fn a_retry_supersedes_only_the_marks_it_replays() {
        let mut marks = Marks::default();
        marks.shown(mark("2.1", 2, 0, Some(Outcome::Fail)));
        marks.shown(mark("2.3", 2, 2, Some(Outcome::Pass)));
        marks.shown(mark("1.1", 1, 0, Some(Outcome::Pass)));
        marks.supersede(2, 1);
        let outcomes: Vec<_> = marks.marks().iter().map(|m| m.outcome).collect();
        assert_eq!(outcomes, [Some(Outcome::Fail), None, Some(Outcome::Pass)]);
        assert!(marks.any_failed());
        marks.supersede(2, 0);
        assert!(!marks.any_failed());
    }
}

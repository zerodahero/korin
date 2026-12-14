//! Tests that need a real terminal: gates, `interactive` handoffs and job control. korin runs
//! in a new session with a pty as its controlling terminal.

mod common;

use std::fmt::Write as _;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::pty::Session;
use portable_pty::CommandBuilder;

fn start(dir: &Path, args: &[&str]) -> Session {
    start_with_env(dir, args, &[])
}

fn start_with_env(dir: &Path, args: &[&str], env: &[(&str, PathBuf)]) -> Session {
    start_sized(dir, args, env, 40, 200)
}

fn start_sized(
    dir: &Path,
    args: &[&str],
    env: &[(&str, PathBuf)],
    rows: u16,
    cols: u16,
) -> Session {
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_korin"));
    cmd.args(args);
    cmd.cwd(dir);
    cmd.env(
        "PATH",
        format!(
            "{}:{}",
            dir.join("bin").display(),
            std::env::var("PATH").unwrap()
        ),
    );
    cmd.env("TMPDIR", dir.join("tmp"));
    // Color follows the test, not the developer's shell.
    cmd.env_remove("NO_COLOR");
    cmd.env_remove("CLICOLOR_FORCE");
    cmd.env("TERM", "xterm-256color");
    // The developer's own config must never change a result.
    cmd.env("KORIN_CONFIG", "/nonexistent/korin/config.kdl");
    // Nor the developer's own trust store.
    cmd.env("KORIN_STATE", dir.join("state"));
    // Commands take no time, so a slow machine never adds one to a `$` line. A test of the
    // times sets it to "".
    cmd.env("KORIN_TEST_ELAPSED", "0");
    for (key, value) in env {
        cmd.env(key, value);
    }
    Session::spawn(cmd, rows, cols)
}

fn setup(wizard: &str, scripts: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("bin")).unwrap();
    std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
    std::fs::write(
        dir.path().join("w.korin"),
        format!("korin 1\ntitle \"t\"\n{wizard}"),
    )
    .unwrap();
    for (name, body) in scripts {
        let path = dir.path().join("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn strip_ansi(text: &str) -> String {
    regex::Regex::new("\x1b\\[[0-9;?]*[A-Za-z]")
        .unwrap()
        .replace_all(text, "")
        .into_owned()
}

fn marker(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

fn events(dir: &Path) -> String {
    let runs = dir.join(".korin/runs");
    let run = std::fs::read_dir(runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::read_to_string(run.join("events.jsonl")).unwrap()
}

#[test]
fn declined_gate_runs_nothing() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\n",
        &[("touchit", "touch \"$PWD/touched\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(!marker(dir.path(), "touched").exists());
    assert!(s.text().contains("was not approved"), "{}", s.text());
}

#[test]
fn approved_gate_runs_and_yes_is_rejected_with_a_terminal() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\n",
        &[("touchit", "touch \"$PWD/touched\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(marker(dir.path(), "touched").exists());

    let mut s = start(dir.path(), &["run", "w.korin", "--yes"]);
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(
        s.text().contains("`--yes` is for runs without a terminal"),
        "{}",
        s.text()
    );
}

#[test]
fn interactive_handoff_with_file_capture() {
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  interactive fakeui\n",
            "    capture notes = file {korin.out}/notes.md text\n",
            "  record \"notes: {notes}\"\n",
        ),
        &[("fakeui", "echo 'looks good' > \"$KORIN_OUT/notes.md\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("notes: looks good"), "{}", s.text());
    let events = events(dir.path());
    assert!(
        events.contains("\"handoff_start\"") && events.contains("\"handoff_end\""),
        "{events}"
    );
}

const SUSPENDABLE: &str = concat!(
    "stage \"a\"\n",
    "  interactive fakeui\n",
    "  mutate touchit\n",
);

fn suspendable() -> tempfile::TempDir {
    setup(
        SUSPENDABLE,
        &[
            ("fakeui", "echo ui-ready\nsleep 2\necho ui-done"),
            ("touchit", "touch \"$PWD/next-step-ran\""),
        ],
    )
}

#[test]
fn ctrl_z_then_resume_continues() {
    let dir = suspendable();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("ui-ready");
    s.send("\x1a");
    s.wait_for("is suspended");
    s.send("r\r");
    s.wait_for("ui-done");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(marker(dir.path(), "next-step-ran").exists(), "{}", s.text());
}

#[test]
fn ctrl_z_then_kill_cancels() {
    let dir = suspendable();
    let mut s = start(dir.path(), &["run", "w.korin", "--kill-grace", "1"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("ui-ready");
    s.send("\x1a");
    s.wait_for("is suspended");
    s.send("k\r");
    assert_eq!(s.wait(), 130, "{}", s.text());
    assert!(!marker(dir.path(), "next-step-ran").exists());
    assert!(
        s.text().contains("killed at the suspend prompt"),
        "{}",
        s.text()
    );
}

#[test]
fn sigterm_during_handoff_restores_and_stops() {
    for stop_first in [false, true] {
        let dir = setup(
            SUSPENDABLE,
            &[
                (
                    "fakeui",
                    "echo ui-ready\necho $$ > \"$PWD/ui.pid\"\nsleep 30",
                ),
                ("touchit", "touch \"$PWD/next-step-ran\""),
            ],
        );
        let mut s = start(dir.path(), &["run", "w.korin", "--kill-grace", "1"]);
        s.wait_for("Run stage 1?");
        s.answer("y");
        s.wait_for("ui-ready");
        if stop_first {
            s.send("\x1a");
            s.wait_for("is suspended");
        }
        let pid = nix::unistd::Pid::from_raw(s.pid());
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).unwrap();
        assert_eq!(s.wait(), 130, "stop_first={stop_first}: {}", s.text());
        assert!(!marker(dir.path(), "next-step-ran").exists());
        let ui = std::fs::read_to_string(dir.path().join("ui.pid")).unwrap();
        let ui = nix::unistd::Pid::from_raw(ui.trim().parse().unwrap());
        assert!(
            nix::sys::signal::kill(ui, None).is_err(),
            "the interactive program is still alive"
        );
    }
}

/// The v1 acceptance test: the RDS rehearsal example, end to end, against fake-aws.
#[test]
fn rds_rehearsal_example_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for sub in ["bin", "tmp", "aws"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    std::fs::copy("tests/fixtures/fake-aws", root.join("bin/aws")).unwrap();
    std::fs::set_permissions(root.join("bin/aws"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::copy("examples/rds-rehearsal.korin", root.join("w.korin")).unwrap();

    let counter = std::cell::Cell::new(0);
    let respond = |argv: &str, n: Option<u32>, stdout: &str, stderr: &str, exit: i32| {
        let response = root
            .join("aws/responses")
            .join(format!("{:03}", counter.get()));
        counter.set(counter.get() + 1);
        std::fs::create_dir_all(&response).unwrap();
        std::fs::write(response.join("argv"), argv).unwrap();
        if let Some(n) = n {
            std::fs::write(response.join("call"), n.to_string()).unwrap();
        }
        std::fs::write(response.join("stdout"), stdout).unwrap();
        std::fs::write(response.join("stderr"), stderr).unwrap();
        std::fs::write(response.join("exit"), exit.to_string()).unwrap();
    };
    let cluster = |id: &str, status: &str| {
        format!(
            r#"{{"DBClusters":[{{"Status":"{status}","DBClusterArn":"arn:aws:rds:us-east-1:123456789012:cluster:{id}","EngineVersion":"16.4","Endpoint":"{id}.cluster-x.us-east-1.rds.amazonaws.com","DBClusterMembers":[],"VpcSecurityGroups":[{{"VpcSecurityGroupId":"sg-0a"}},{{"VpcSecurityGroupId":"sg-0b"}}]}}]}}"#
        )
    };
    let scratch = "main-db-cluster-rehearsal";
    respond(
        "sts get-caller-identity --output json",
        None,
        r#"{"Account":"123456789012","Arn":"arn:aws:iam::123456789012:user/operator"}"#,
        "",
        0,
    );
    respond(
        "rds describe-db-clusters --db-cluster-identifier main-db-cluster --output json",
        None,
        &cluster("main-db-cluster", "available"),
        "",
        0,
    );
    respond(
        &format!(
            "rds create-db-cluster-snapshot --db-cluster-identifier main-db-cluster --db-cluster-snapshot-identifier {scratch}-snap --output json"
        ),
        None,
        &format!(
            r#"{{"DBClusterSnapshot":{{"DBClusterSnapshotArn":"arn:aws:rds:us-east-1:123456789012:cluster-snapshot:{scratch}-snap"}}}}"#
        ),
        "",
        0,
    );
    respond(
        &format!(
            "rds describe-db-cluster-snapshots --db-cluster-snapshot-identifier {scratch}-snap --output json"
        ),
        None,
        r#"{"DBClusterSnapshots":[{"Status":"available"}]}"#,
        "",
        0,
    );
    let describe_scratch =
        format!("rds describe-db-clusters --db-cluster-identifier {scratch} --output json");
    respond(
        &describe_scratch,
        Some(1),
        "",
        "An error occurred (DBClusterNotFoundFault): DBClusterNotFound",
        254,
    );
    respond(
        &describe_scratch,
        Some(2),
        &cluster(scratch, "available"),
        "",
        0,
    );
    respond(
        &describe_scratch,
        Some(3),
        &cluster(scratch, "available"),
        "",
        0,
    );
    respond(
        &format!(
            "rds restore-db-cluster-from-snapshot --db-cluster-identifier {scratch} --snapshot-identifier arn:aws:rds:us-east-1:123456789012:cluster-snapshot:{scratch}-snap --engine aurora-postgresql --vpc-security-group-ids sg-0a sg-0b --output json"
        ),
        None,
        "{}",
        "",
        0,
    );
    respond(
        &format!(
            "rds delete-db-cluster --db-cluster-identifier {scratch} --skip-final-snapshot --output json"
        ),
        None,
        "{}",
        "",
        0,
    );

    let mut s = start_with_env(
        root,
        &["run", "w.korin", "--param", "cluster=main-db-cluster"],
        &[("FAKE_AWS_DIR", root.join("aws"))],
    );
    // Stages 1, 2 and 5 only read: under `gates mutating` they pause, and Enter continues.
    let mut pauses = 0;
    for stage in 1..=6 {
        if [3, 4, 6].contains(&stage) {
            s.wait_for(&format!("Run stage {stage}?"));
            s.answer("y");
        } else {
            pauses += 1;
            s.wait_for_nth("↵ continue", pauses);
            s.answer("");
        }
    }
    assert_eq!(s.wait(), 0, "{}", s.text());
    let calls = std::fs::read_to_string(root.join("aws/calls.log")).unwrap();
    assert!(
        calls.contains("--vpc-security-group-ids sg-0a sg-0b"),
        "{calls}"
    );
    assert_eq!(calls.lines().count(), 9, "{calls}");
    let runs = root.join(".korin/runs");
    let run = std::fs::read_dir(runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let report = std::fs::read_to_string(run.join("report.md")).unwrap();
    assert!(
        report.contains("restored main-db-cluster-rehearsal: engine 16.4"),
        "{report}"
    );
    assert!(
        report.contains("deleted main-db-cluster-rehearsal"),
        "{report}"
    );
}

// ---- review fixes ----

impl Session {
    /// Answers a prompt as a human would: after the prompt's arming delay, a key and Enter.
    /// A single-key prompt takes the key and ignores the Enter; a line prompt takes both.
    fn answer(&mut self, key: &str) {
        std::thread::sleep(Duration::from_millis(400));
        self.send(&format!("{key}\r"));
    }

    /// Waits until `text` has appeared `n` times, such as the nth pause of a run.
    fn wait_for_nth(&self, text: &str, n: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while self.text().matches(text).count() < n {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {text:?} #{n}; output:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The pty's foreground process group, as the terminal driver sees it.
    fn foreground(&self) -> Option<i32> {
        self.master.process_group_leader()
    }

    /// The terminal's modes, compared by their debug form. `PENDIN` is left out: the kernel
    /// sets it on its own when line mode comes back with input still pending.
    fn modes(&self) -> String {
        let modes = format!("{:?}", self.master.get_termios());
        regex::Regex::new(r"c_lflag: \d+, | \| PENDIN")
            .unwrap()
            .replace_all(&modes, "")
            .into_owned()
    }
}

fn stopped(pid: i32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains('T')
}

#[test]
fn type_ahead_never_answers_a_gate() {
    let dir = setup(
        "stage \"a\"\n  mutate sleepy\nstage \"b\"\n  mutate touchit\n",
        &[("sleepy", "sleep 1"), ("touchit", "touch \"$PWD/touched\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    // Typed while stage 1 runs, before stage 2 is shown.
    std::thread::sleep(Duration::from_millis(300));
    s.send("y\r");
    s.wait_for("Run stage 2?");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !marker(dir.path(), "touched").exists(),
        "type-ahead approved stage 2"
    );
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(!marker(dir.path(), "touched").exists());
}

#[test]
fn handoff_returns_the_terminal_and_its_modes() {
    let dir = setup(
        "stage \"a\"\n  interactive fakeui\nstage \"b\"\n  mutate touchit\n",
        &[("fakeui", "stty raw -echo; sleep 0.3"), ("touchit", "true")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    let before = s.modes();
    assert_eq!(s.foreground(), Some(s.pid()));
    s.answer("y");
    s.wait_for("Run stage 2?");
    // The program changed the modes; korin restored its own and took the terminal back.
    assert_eq!(
        s.foreground(),
        Some(s.pid()),
        "korin is not the foreground group"
    );
    assert_eq!(s.modes(), before, "terminal modes were not restored");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn korin_is_not_stopped_while_the_program_is_suspended() {
    let dir = suspendable();
    let mut s = start(dir.path(), &["run", "w.korin", "--kill-grace", "1"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("ui-ready");
    s.send("\x1a");
    s.wait_for("is suspended");
    assert!(!stopped(s.pid()), "korin itself was stopped");
    assert_eq!(
        s.foreground(),
        Some(s.pid()),
        "korin did not take the terminal back"
    );
    s.send("k\r");
    assert_eq!(s.wait(), 130, "{}", s.text());
}

#[test]
fn nested_confirm_shows_the_rest_of_the_stage() {
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  read tool\n",
            "    expect missing = exit 1\n",
            "  when not missing\n",
            "    confirm \"Continue?\"\n",
            "  note \"after-the-block\"\n",
        ),
        &[("tool", "true")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Continue? [y/N · ? keys]");
    let text = s.text();
    let next = &text[text.rfind("next:").expect("confirm lists what comes next")..];
    assert!(next.contains("after-the-block"), "{next}");
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
}

#[test]
fn deeply_nested_confirm_shows_every_remaining_step() {
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  read tool\n",
            "    expect missing = exit 1\n",
            "  when not missing\n",
            "    each f in [\"one\"]\n",
            "      confirm \"Continue?\"\n",
            "      note \"inner-rest\"\n",
            "    note \"middle-rest\"\n",
            "  note \"outer-rest\"\n",
        ),
        &[("tool", "true")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Continue? [y/N · ? keys]");
    let text = s.text();
    let next = &text[text.rfind("next:").expect("confirm lists what comes next")..];
    for expected in ["inner-rest", "middle-rest", "outer-rest"] {
        assert!(next.contains(expected), "{expected} missing from:\n{next}");
    }
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
}

#[test]
fn a_terminal_gets_carbonfox_colors_unless_no_color_is_set() {
    for (no_color, colored) in [(None, true), (Some("1"), false)] {
        let dir = setup("stage \"a\"\n  read tool\n", &[("tool", "true")]);
        let env: Vec<(&str, PathBuf)> = match no_color {
            Some(v) => vec![
                ("NO_COLOR", PathBuf::from(v)),
                ("COLORTERM", "truecolor".into()),
            ],
            None => vec![("COLORTERM", "truecolor".into())],
        };
        let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
        s.wait_for("Run stage 1?");
        // Blue (78a9ff) for the prompt mark, as in carbonfox.
        assert_eq!(
            s.raw().contains("\x1b[1;38;2;120;169;255m❯"),
            colored,
            "{:?}",
            s.raw()
        );
        assert_eq!(s.raw().contains('\x1b'), colored, "{:?}", s.raw());
        s.answer("y");
        assert_eq!(s.wait(), 0, "{}", s.text());
    }
}

#[test]
fn a_live_prompt_sits_in_a_box_that_goes_with_it() {
    let dir = setup("stage \"a\"\n  read echo hi\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    std::thread::sleep(Duration::from_millis(200));
    let screen = s.screen();
    let lines: Vec<&str> = screen.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("│ ? Run stage 1?"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(
        lines[at - 1].starts_with('╭') && lines[at - 1].ends_with('╮'),
        "{screen}"
    );
    assert!(lines[at].trim_end().ends_with('│'), "{screen}");
    assert!(
        lines[at + 1].starts_with('╰') && lines[at + 1].ends_with('╯'),
        "{screen}"
    );
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // Once answered, no row of the box stays behind.
    let screen = s.screen();
    assert!(!screen.contains('╮') && !screen.contains('╯'), "{screen}");
}

#[test]
fn the_progress_line_marks_a_mutating_next_step_and_drops_the_kind() {
    let dir = setup(
        "stage \"a\"\n  read slow\n  mutate echo next\n",
        &[("slow", "echo started; sleep 1; echo finished")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    let before = s.raw().len();
    s.answer("y");
    s.wait_for("started");
    let text = strip_ansi(&s.raw()[before..]);
    assert!(
        text.contains("step 1 of 2 · next: ⚠ echo next "),
        "{text:?}"
    );
    assert!(!text.contains("next: mutate"), "{text:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn the_progress_line_counts_a_nested_step_as_its_top_level_step() {
    let dir = setup(
        &poll_wizard("    read slow\n      capture n = text\n    until n == \"done\"\n"),
        &[("slow", "sleep 1; echo done")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    let before = s.raw().len();
    s.answer("y");
    s.wait_for("try 1 · ");
    let text = strip_ansi(&s.raw()[before..]);
    assert!(text.contains("step 1 of 1 · try 1 · "), "{text:?}");
    assert!(text.contains(" of 1m"), "{text:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn live_view_erases_the_preview_and_draws_the_progress_line() {
    let dir = setup(
        "stage \"a\"\n  read slow\n  note \"still-to-come\"\n",
        &[("slow", "echo started; sleep 1; echo finished")],
    );
    let env = vec![("COLORTERM", PathBuf::from("truecolor"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    let before = s.raw().len();
    s.answer("y");
    s.wait_for("started");
    let running = s.raw()[before..].to_string();
    // The gate's pane (the separator, the stage rule, a blank line, two step lines), the top
    // of the prompt's box, and the prompt are erased, and the run log keeps one line for the
    // gate. The box's bottom border sits under the cursor, so the erase clears it too.
    assert!(running.contains("\x1b[7A\x1b[J"), "{running:?}");
    // A rule in the frame color sets the pane apart from the run log.
    assert!(running.contains("\x1b[38;2;83;83;83m────"), "{running:?}");
    assert!(strip_ansi(&running).contains("━━ 1/1 a ━"), "{running:?}");
    // The progress line names the stage, the step, the step to come, the id and the time.
    let prompt = "\x1b[1;38;2;120;169;255m▶\x1b[0m";
    assert!(running.contains(&format!(" {prompt} ")), "{running:?}");
    let text = strip_ansi(&running);
    assert!(
        text.contains(" ▶ 1/1 a · step 1 of 2 · next: note \"still-to-come\""),
        "{text:?}"
    );
    assert!(text.contains(" 1.1  0:0"), "{text:?}");
    // The note still to come is drawn in carbonfox's comment color.
    let faint = "\x1b[38;2;110;111;112mnote \"still-to-come\"\x1b[0m";
    assert!(running.contains(faint), "{running:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // By the end the note has run for real, and the pane is gone.
    let raw = s.raw();
    // The progress line's next step, which the run log never prints.
    let last_pane = raw.rfind("note \"still-to-come\"").unwrap();
    assert!(
        raw[last_pane..].contains("\x1b[J"),
        "the pane was never erased"
    );
    assert!(s.text().contains("\n  ▌ still-to-come"), "{}", s.text());
}

#[test]
fn a_gate_leaves_one_line_in_the_run_log() {
    let dir = setup(
        "stage \"a\"\n  read echo first\nstage \"b\"\n  read echo second\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert!(
        screen.contains(" approved ━━\n$ echo first\n  first"),
        "{screen}"
    );
    assert!(screen.contains("━━ 2/2 b ━"), "{screen}");
    // The gate's content and its prompt are gone from the run log.
    assert!(!screen.contains("Run stage"), "{screen}");
    assert!(!screen.contains("read ❯"), "{screen}");
    assert!(!screen.contains("━━ Stage"), "{screen}");
}

#[test]
fn a_gate_taller_than_the_terminal_scrolls() {
    let body: String = (1..=60).fold(String::new(), |mut body, n| {
        let _ = writeln!(body, "  read echo line-{n}");
        body
    });
    let dir = setup(&format!("stage \"tall\"\n{body}"), &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↑↓ scroll · ? keys]");
    let screen = s.screen();
    assert!(screen.contains("lines below"), "{screen}");
    assert!(!screen.contains("echo line-60"), "{screen}");
    std::thread::sleep(Duration::from_millis(400));
    // A key scrolls half a page.
    s.send("j");
    s.wait_for("20 lines above");
    // The arrow keys scroll too, and down stops at the end, where the last step shows.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(400));
        s.send("\x1b[B");
    }
    s.wait_for("(end)");
    // A key that came after the end redraws the same page; let it finish.
    s.settle(Duration::from_millis(500));
    let screen = s.screen();
    assert!(screen.contains("echo line-60"), "{screen}");
    assert!(!screen.contains("━━ Stage"), "{screen}");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert!(screen.contains("$ echo line-60\n  line-60"), "{screen}");
    assert!(!screen.contains("lines below"), "{screen}");
}

#[test]
fn a_confirm_shows_the_rest_in_the_pane_and_leaves_one_line() {
    let dir = setup(
        "stage \"a\"\n  confirm \"Go on?\"\n  read echo after\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Go on? [y/N");
    assert!(s.screen().contains("next:"), "{}", s.screen());
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert!(screen.contains("  ✓ confirmed: Go on?"), "{screen}");
    assert!(!screen.contains("next:"), "{screen}");
}

#[test]
fn without_color_a_gate_prints_its_commands_before_it_asks() {
    let dir = setup(
        "stage \"a\"\n  confirm \"Go on?\"\n  read echo plain-run\n",
        &[],
    );
    let env = vec![("NO_COLOR", PathBuf::from("1"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin", "--require-enter"], &env);
    s.wait_for("Run stage 1?");
    // Nothing is asked about before it shows: the commands are there before any answer.
    let before = s.text();
    let asked = before.find("Run stage 1?").unwrap();
    assert!(
        before[..asked].contains("read ❯ echo plain-run"),
        "{before}"
    );
    s.send("y\r");
    s.wait_for("Go on? [y/N");
    let text = s.text();
    let confirm = text.rfind("Go on? [").unwrap();
    let next = text.rfind("next:").unwrap();
    assert!(next < confirm, "{text}");
    assert!(
        text[next..confirm].contains("read ❯ echo plain-run"),
        "{text}"
    );
    s.send("y\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let text = s.text();
    assert!(text.contains("━━ 1/1 a ━"), "{text}");
    assert!(!text.contains('\x1b'), "{text:?}");
}

#[test]
fn a_value_set_in_the_values_view_leaves_one_record() {
    let dir = setup(
        "param name = \"world\"\nstage \"a\"\n  read greet {name}\n",
        &[("greet", "echo \"hello $1\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("v");
    s.wait_for("number to change");
    s.send("1\r");
    s.wait_for("r replace · Enter keep");
    std::thread::sleep(Duration::from_millis(400));
    s.send("r");
    s.wait_for("? name:");
    s.send("mars\r");
    s.wait_for_nth("number to change", 2);
    s.send("\r");
    s.wait_for_nth("Run stage 1?", 2);
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert_eq!(
        screen.matches("→ name = mars  (by hand)").count(),
        1,
        "{screen}"
    );
    // The dialog itself stayed in the pane and went with it.
    assert!(!screen.contains("number to change"), "{screen}");
    assert!(!screen.contains("capture"), "{screen}");
    assert!(screen.contains("hello mars"), "{screen}");
}

#[test]
fn without_color_the_values_view_prints_its_rows_before_it_asks() {
    let dir = setup(
        "param name = \"world\"\nstage \"a\"\n  read greet {name}\n",
        &[("greet", "echo \"hello $1\"")],
    );
    let env = vec![("NO_COLOR", PathBuf::from("1"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin", "--require-enter"], &env);
    s.wait_for("Run stage 1?");
    s.send("v\r");
    s.wait_for("number to change");
    let text = s.text();
    let asked = text.rfind("number to change").unwrap();
    let row = text.rfind("name  world").unwrap();
    assert!(row < asked, "{text}");
    s.send("\r");
    s.wait_for_nth("Run stage 1?", 2);
    s.send("y\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn the_dollar_and_the_tag_take_the_color_of_the_exit() {
    let dir = setup(
        "stage \"a\"\n  read ok\n  read gone\n    expect missing = exit 1\n  read quiet\n  read bad\n",
        &[
            ("ok", "echo fine"),
            ("gone", "echo nope; exit 1"),
            ("quiet", "true"),
            ("bad", "echo broken; exit 22"),
        ],
    );
    let env = vec![("COLORTERM", PathBuf::from("truecolor"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = squeeze(&s.screen());
    // Exit 0 gets no tag; the green `$` says it.
    assert!(screen.contains("$ ok\n  fine\n"), "{screen}");
    // Any other ending sits at the right edge of the `$` line.
    assert!(
        screen.contains("$ gone | exit 1 (expected)\n  nope\n"),
        "{screen}"
    );
    assert!(screen.contains("$ quiet\n"), "{screen}");
    assert!(screen.contains("$ bad | exit 22\n  broken\n"), "{screen}");
    let raw = s.raw();
    let green = "\x1b[1;38;2;37;190;106m$";
    let warn = "\x1b[38;2;190;149;255m$";
    let red = "\x1b[1;38;2;238;83;150m$";
    for (mark, what) in [(green, "green"), (warn, "warn"), (red, "red")] {
        assert!(raw.contains(mark), "no {what} $ in {raw:?}");
    }
}

#[test]
fn a_long_output_folds_on_success_and_stays_full_on_failure() {
    let dir = setup(
        "stage \"a\"\n  read many\n  read many-fail\n    expect gone = exit 9\n  read many-fail\n",
        &[("many", "seq 1 40"), ("many-fail", "seq 101 140; exit 3")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = squeeze(&s.screen());
    // Success folds to its first lines, and says where the rest is.
    assert!(
        screen.contains("$ many\n  1\n  2\n  3\n  4\n    ↳ +36 lines · ./.korin/runs/"),
        "{screen}"
    );
    assert!(!screen.contains("\n  40\n"), "{screen}");
    // Failure keeps every line, with its ending on the `$` line.
    assert!(screen.contains("$ many-fail | exit 3\n  101\n"), "{screen}");
    assert!(screen.contains("\n  139\n  140\n"), "{screen}");
}

#[test]
fn a_huge_failing_output_shows_in_full_once_in_arrival_order() {
    let script = concat!(
        "i=1; while [ $i -le 5000 ]; do ",
        "if [ $i -eq 2500 ]; then echo MARKER-2500; ",
        "elif [ $((i % 3)) -eq 0 ]; then echo \"err $i\" >&2; ",
        "else echo \"out $i\"; fi; i=$((i + 1)); done; exit 1",
    );
    let dir = setup("stage \"a\"\n  read noisy\n", &[("noisy", script)]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = s.screen();
    assert_eq!(screen.matches("MARKER-2500").count(), 1, "the marker");
    // Each stream keeps its own order, and both are complete.
    // The run log, without the failure message, which repeats the last lines as excerpts.
    let log = &screen[..screen.rfind("✗ step").unwrap_or(screen.len())];
    let numbers = |prefix: &str| -> Vec<u32> {
        log.lines()
            .filter_map(|l| {
                let rest = l.trim_start().strip_prefix(prefix)?;
                // The last line ends with the exit tag.
                rest.split_whitespace().next()?.parse().ok()
            })
            .collect()
    };
    let out = numbers("out ");
    let err = numbers("err ");
    let bad = out.windows(2).find(|w| w[0] >= w[1]);
    assert!(bad.is_none(), "stdout out of order at {bad:?}");
    assert!(err.windows(2).all(|w| w[0] < w[1]), "stderr out of order");
    assert_eq!(out.len() + err.len(), 4999, "lines lost");
}

const HELD_SECRET: &str = "s3cr3t-held-token-value";

#[test]
fn a_secret_producing_command_holds_its_output_until_its_secrets_resolve() {
    let script =
        format!("echo '{{\"token\":\"{HELD_SECRET}\"}}'; echo 'more {HELD_SECRET}' >&2; sleep 1");
    let dir = setup(
        "stage \"a\"\n  read issue\n    capture secret tok = jq .token\n",
        &[("issue", &script)],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("output held until its secret captures resolve");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(!s.raw().contains(HELD_SECRET), "{}", s.raw());
    let screen = s.screen();
    assert!(screen.contains("more «secret:tok»"), "{screen}");
}

#[test]
fn an_unpublished_output_never_shows() {
    let script = format!("echo 'raw {HELD_SECRET}'; sleep 0.5");
    let dir = setup(
        "stage \"a\"\n  read issue\n    capture secret tok = jq .token\n",
        &[("issue", &script)],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(!s.raw().contains(HELD_SECRET), "{}", s.raw());
    assert!(s.screen().contains("↳ output withheld"), "{}", s.screen());
}

#[test]
fn a_secret_producing_output_shows_stdout_then_stderr_redacted() {
    let script = format!(
        concat!(
            "echo '{{\"token\":\"{secret}\"}}'; ",
            "i=1; while [ $i -le 5 ]; do echo \"out $i {secret}\"; echo \"err $i\" >&2; i=$((i + 1)); done; ",
            "exit 4"
        ),
        secret = HELD_SECRET
    );
    let dir = setup(
        "stage \"a\"\n  read issue\n    expect odd = exit 4\n    capture secret tok = regex /\"token\":\"([^\"]+)\"/ on odd\n  read false\n",
        &[("issue", &script)],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    let _ = s.wait();
    assert!(!s.raw().contains(HELD_SECRET), "{}", s.raw());
    let screen = s.screen();
    // Its streams were collected apart, so it shows stdout, then stderr.
    let last_out = screen
        .find("out 5 «secret:tok»")
        .unwrap_or_else(|| panic!("{screen}"));
    let first_err = screen.find("err 1\n").unwrap_or_else(|| panic!("{screen}"));
    assert!(last_out < first_err, "{screen}");
}

/// A script that counts its runs in `$PWD/<name>.count` and prints `n=<count>`.
fn counter(name: &str) -> String {
    format!(
        "f=\"$PWD/{name}.count\"; n=$(( $(cat \"$f\" 2>/dev/null || echo 0) + 1 )); echo $n > \"$f\"; echo \"n=$n\""
    )
}

fn poll_wizard(body: &str) -> String {
    format!("stage \"p\"\n  poll every 1s for 60s\n{body}")
}

#[test]
fn a_poll_shows_one_line_per_try_and_the_matching_try_in_full() {
    let dir = setup(
        &poll_wizard(concat!(
            "    read tick\n",
            "      capture n = regex /n=(\\d+)/\n",
            "    read echo second\n",
            "    until n == \"3\"\n",
        )),
        &[("tick", &counter("tick"))],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for(" · next in ");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert!(screen.contains("↻ try 1 · 0s  n = 1"), "{screen}");
    assert!(screen.contains("↻ try 2 · 1s  n = 2"), "{screen}");
    // Only the matching try prints its commands, both of them, in order.
    assert_eq!(screen.matches("$ tick").count(), 1, "{screen}");
    let tick = screen
        .find("$ tick\n  n=3")
        .unwrap_or_else(|| panic!("{screen}"));
    let second = screen
        .find("$ echo second")
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(tick < second, "{screen}");
    assert!(screen.contains("↻ matched after 3 tries"), "{screen}");
    // The progress line's poll state is gone with the pane.
    assert!(!screen.contains(" · next in "), "{screen}");
    let events = events(dir.path());
    assert_eq!(events.matches("\"poll_try\"").count(), 3, "{events}");
}

#[test]
fn a_nested_poll_lands_inside_the_outer_try() {
    let dir = setup(
        &poll_wizard(concat!(
            "    read outer\n",
            "      capture o = regex /n=(\\d+)/\n",
            "    poll every 1s for 30s\n",
            "      read inner\n",
            "        capture i = regex /n=(\\d+)/\n",
            "      until i == \"2\" or i == \"4\"\n",
            "    until o == \"2\"\n",
        )),
        &[("outer", &counter("outer")), ("inner", &counter("inner"))],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    // The outer try 1 left only its `↻` line; the inner poll's lines are in try 2's block.
    // The inner poll waited a second inside it, so the outer try ended at 1s.
    let outer_line = screen
        .find("↻ try 1 · 1s  o = 1")
        .unwrap_or_else(|| panic!("{screen}"));
    let inner_line = screen
        .rfind("↻ try 1 ")
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(outer_line < inner_line, "{screen}");
    assert_eq!(screen.matches("$ inner").count(), 1, "{screen}");
    assert!(screen.contains("$ outer\n  n=2"), "{screen}");
}

#[test]
fn ctrl_c_during_a_try_keeps_that_try_in_full() {
    let dir = setup(
        &poll_wizard(concat!(
            "    read long\n",
            "    read slow\n",
            "      capture n = text\n",
            "    until n == \"never\"\n",
        )),
        &[("long", "seq 1 40"), ("slow", "echo waiting-now; sleep 30")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("waiting-now");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\x03");
    let _ = s.wait();
    let screen = s.screen();
    // The successful long command of the stopped try shows in full, not folded.
    assert!(screen.contains("$ long\n  1\n  2\n"), "{screen}");
    assert!(screen.contains("\n  40\n"), "{screen}");
    let squeezed = squeeze(&screen);
    assert!(squeezed.contains("$ slow | cancelled"), "{screen}");
    assert!(screen.contains("\n  waiting-now"), "{screen}");
    assert!(screen.contains("✗ try 1 stopped:"), "{screen}");
}

#[test]
fn ctrl_c_while_waiting_shows_the_last_try_in_full() {
    let dir = setup(
        "stage \"p\"\n  poll every 30s for 5m\n    read long\n      capture n = text\n    until n == \"never\"\n",
        &[("long", "seq 1 40")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for(" · next in ");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\x03");
    let _ = s.wait();
    let screen = s.screen();
    let replay = screen
        .find("↻ last try (try 1), in full:")
        .unwrap_or_else(|| panic!("{screen}"));
    let rest = &screen[replay..];
    assert!(rest.contains("$ long\n  1\n  2\n"), "{screen}");
    assert!(rest.contains("\n  40\n"), "{screen}");
    assert!(
        rest.contains("✗ poll stopped: interrupted with Ctrl-C"),
        "{screen}"
    );
}

#[test]
fn a_huge_try_replays_once_in_full_after_the_scratch_directory_is_gone() {
    // The command also writes into its scratch directory, which is gone once it ends; the
    // replay reads the run's own spool.
    let script = concat!(
        "echo kept > \"$KORIN_OUT/f\"; ",
        "i=1; while [ $i -le 5000 ]; do ",
        "if [ $i -eq 2500 ]; then echo MARKER-2500; ",
        "elif [ $((i % 3)) -eq 0 ]; then echo \"err $i\" >&2; ",
        "else echo \"out $i\"; fi; i=$((i + 1)); done",
    );
    let dir = setup(
        "stage \"p\"\n  poll every 30s for 5m\n    read noisy\n    read tick\n      capture n = text\n    until n == \"never\"\n",
        &[("noisy", script), ("tick", "echo not-yet")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for(" · next in ");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\x03");
    let _ = s.wait();
    let screen = s.screen();
    assert_eq!(screen.matches("MARKER-2500").count(), 1, "the marker");
    let out: Vec<u32> = screen
        .lines()
        .filter_map(|l| {
            let rest = l.trim_start().strip_prefix("out ")?;
            rest.split_whitespace().next()?.parse().ok()
        })
        .collect();
    assert!(out.windows(2).all(|w| w[0] < w[1]), "stdout out of order");
    assert_eq!(out.len(), 3333, "stdout lines lost");
}

#[test]
fn a_fail_condition_and_a_deadline_leave_their_try() {
    let dir = setup(
        &poll_wizard(concat!(
            "    read tick\n",
            "      capture n = regex /n=(\\d+)/\n",
            "    until n == \"never\"\n",
            "    fail n == \"2\"\n",
        )),
        &[("tick", &counter("tick"))],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = s.screen();
    assert!(screen.contains("↻ try 1 · 0s  n = 1"), "{screen}");
    assert!(screen.contains("$ tick\n  n=2"), "{screen}");
    assert!(
        screen.contains("✗ try 2 stopped: poll at step 1.1 hit its failure condition"),
        "{screen}"
    );
    // Close the first pty before opening another; the suite runs many at once.
    drop(s);

    let dir = setup(
        "stage \"p\"\n  poll every 1s for 2s\n    read tick\n      capture n = regex /n=(\\d+)/\n    until n == \"never\"\n",
        &[("tick", &counter("tick"))],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = s.screen();
    assert!(screen.contains("↻ last try (try 2), in full:"), "{screen}");
    assert!(screen.contains("$ tick\n  n=2"), "{screen}");
    assert!(
        screen.contains("✗ poll stopped: poll at step 1.1 timed out"),
        "{screen}"
    );
}

/// The screen's last `n` lines that hold text.
fn last_lines(screen: &str, n: usize) -> Vec<String> {
    let lines: Vec<String> = screen
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim_end().to_string())
        .collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

#[test]
fn a_clean_run_ends_with_one_line_and_the_journal() {
    let dir = setup(
        "stage \"one\"\n  read true\nstage \"two\"\n  read true\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    let last = last_lines(&screen, 3);
    assert_eq!(last[1], "✓ t · 2 stages · 0s", "{screen}");
    assert!(last[2].starts_with("  journal: ./.korin/runs/"), "{screen}");
    // No stage list and no rule.
    assert!(!screen.contains("1/2 one  "), "{screen}");
    assert!(!screen.contains("── "), "{screen}");
}

#[test]
fn a_skipped_stage_brings_back_the_stage_list() {
    let dir = setup(
        "stage \"one\"\n  read true\nstage \"two\"\n  read true\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    key(&mut s, "s");
    s.wait_for("skip");
    let _ = s.wait();
    let screen = s.screen();
    let at = screen
        .find("✓ t · 1 stage · 0s")
        .unwrap_or_else(|| panic!("{screen}"));
    let rest = &screen[at..];
    assert!(rest.contains(" ✓ 1/2 one  0s"), "{rest}");
    assert!(rest.contains(" ↷ 2/2 two  skipped"), "{rest}");
    assert!(
        last_lines(&screen, 1)[0].starts_with("  journal: "),
        "{screen}"
    );
}

#[test]
fn a_failed_run_ends_with_the_stop_the_heading_the_stages_and_the_journal() {
    let dir = setup(
        "stage \"one\"\n  read true\nstage \"two\"\n  read false\nstage \"three\"\n  read true\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = s.screen();
    let stop = screen.rfind("\n✗ ").unwrap_or_else(|| panic!("{screen}"));
    let heading = screen
        .find("✗ t failed · exit 1 · 0s")
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(
        stop < heading || screen[..heading].contains("\n✗ "),
        "{screen}"
    );
    let summary = &screen[heading..];
    assert!(summary.contains(" ✓ 1/3 one  0s"), "{summary}");
    assert!(summary.contains(" ✗ 2/3 two  failed"), "{summary}");
    assert!(summary.contains("   3/3 three  not run"), "{summary}");
    assert!(
        last_lines(&screen, 1)[0].starts_with("  journal: "),
        "{screen}"
    );
    // The stop's own lines come before the heading.
    let before = &screen[..heading];
    assert!(before.matches("\n✗ ").count() >= 1, "{screen}");
}

#[test]
fn a_cancelled_run_ends_with_its_heading_and_the_journal() {
    let dir = setup("stage \"one\"\n  read sleep 30\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("$ sleep 30");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\x03");
    assert_eq!(s.wait(), 130, "{}", s.text());
    let screen = s.screen();
    let heading = screen
        .find("■ t cancelled · exit 130 · ")
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(
        screen[..heading].contains("■ "),
        "the stop's own line: {screen}"
    );
    assert!(
        screen[heading..].contains(" ✗ 1/1 one  stopped"),
        "{screen}"
    );
    assert!(
        last_lines(&screen, 1)[0].starts_with("  journal: "),
        "{screen}"
    );
}

#[test]
fn passed_checks_print_before_the_heading() {
    let dir = setup(CHECKS, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    for n in 1..=3 {
        s.wait_for(&format!("Check 1.{n}:"));
        key(&mut s, "p");
    }
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    let last = last_lines(&screen, 3);
    assert_eq!(last[0], "checks: 3 pass", "{screen}");
    assert_eq!(last[1], "✓ t · 1 stage · 0s", "{screen}");
    assert!(last[2].starts_with("  journal: "), "{screen}");
}

#[test]
fn an_interactive_step_takes_the_pane_away_and_gives_it_back() {
    let dir = setup(
        "stage \"a\"\n  interactive fakeui\n  read echo after\n",
        &[("fakeui", "echo IN-PROGRAM")],
    );
    let env = vec![("COLORTERM", PathBuf::from("truecolor"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let raw = s.raw();
    let program = raw.find("IN-PROGRAM").unwrap();
    let before = &raw[..program];
    let after = &raw[program..];
    // The pane was erased before the program ran, and drawn again after it.
    let erase = before.rfind("\x1b[J").unwrap();
    let pane_line = "m1.2\x1b[0m";
    assert!(!before[erase..].contains(pane_line), "{before:?}");
    assert!(after.contains(pane_line), "{after:?}");
    assert!(
        s.screen().contains("$ fakeui\nIN-PROGRAM"),
        "{}",
        s.screen()
    );
}

#[test]
fn check_shows_graphical_diagnostics_in_a_terminal() {
    let dir = setup("stage \"a\"\n  note \"{nope}\"\n", &[]);
    let mut s = start(dir.path(), &["check", "w.korin"]);
    assert_eq!(s.wait(), 1, "{}", s.text());
    let text = s.text();
    // Graphical diagnostics draw the source with a frame; narrated ones spell it out.
    assert!(text.contains("unknown name `nope`"), "{text}");
    assert!(!text.contains("Diagnostic severity"), "{text}");
    assert!(text.contains("╭─["), "{text}");
}

#[test]
fn one_key_answers_a_gate_and_keys_while_arming_are_ignored() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\n",
        &[("touchit", "touch \"$PWD/touched\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    // Pressed as the prompt appears: ignored.
    s.send("y");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !marker(dir.path(), "touched").exists(),
        "an early key approved"
    );
    // Any key but y, n, Enter or Esc is ignored too, including an arrow key.
    s.send("x");
    s.send("\x1b[A");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!marker(dir.path(), "touched").exists());
    // One key, no Enter, approves.
    s.send("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(marker(dir.path(), "touched").exists());
    assert!(
        s.text().contains("Run stage 1? [y/N · ? keys] y"),
        "{}",
        s.text()
    );
}

#[test]
fn enter_alone_declines_and_the_terminal_modes_come_back() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\nstage \"b\"\n  mutate touchit\n",
        &[("touchit", "true")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    std::thread::sleep(Duration::from_millis(400));
    // While the prompt waits for a key, korin has turned off line mode and echo.
    let waiting = s.modes();
    s.send("y");
    s.wait_for("Run stage 2?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("\r");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(
        s.text().contains("Run stage 2? [y/N · ? keys] n"),
        "{}",
        s.text()
    );
    assert_ne!(
        s.modes(),
        waiting,
        "korin left the terminal in single-key mode"
    );
}

#[test]
fn ctrl_c_at_a_single_key_prompt_cancels_and_restores_the_terminal() {
    let dir = setup(
        "stage \"a\"\n  read slow\nstage \"b\"\n  mutate touchit\n",
        &[("slow", "echo started; sleep 0.5"), ("touchit", "true")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    // While stage 1 runs, the terminal is back in its usual line mode.
    s.wait_for("started");
    let line_mode = s.modes();
    s.wait_for("Run stage 2?");
    std::thread::sleep(Duration::from_millis(400));
    assert_ne!(
        s.modes(),
        line_mode,
        "the prompt did not switch to single keys"
    );
    s.send("\x03");
    assert_eq!(s.wait(), 130, "{}", s.text());
    assert_eq!(
        s.modes(),
        line_mode,
        "the terminal's modes were not restored"
    );
}

#[test]
fn require_enter_needs_a_whole_line() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\n",
        &[("touchit", "touch \"$PWD/touched\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin", "--require-enter"]);
    s.wait_for("Run stage 1?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y");
    std::thread::sleep(Duration::from_millis(400));
    assert!(!marker(dir.path(), "touched").exists(), "y alone approved");
    s.send("\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(marker(dir.path(), "touched").exists());
}

// ---- the compact view ----

fn run_dir(dir: &Path) -> PathBuf {
    std::fs::read_dir(dir.join(".korin/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}

/// A wizard that lists a file under a directory param, and the directory: deep enough to
/// become `<target>`. The path is canonical, as the cwd korin sees is.
fn target_setup(body: &str) -> (tempfile::TempDir, String) {
    let dir = setup(
        &format!("param target required\nstage \"a\"\n{body}"),
        &[("lister", "echo \"listed $1\"")],
    );
    let target = dir.path().canonicalize().unwrap().join("data/deep");
    (dir, target.display().to_string())
}

#[test]
fn f_at_a_gate_redraws_the_preview_in_full() {
    let (dir, target) = target_setup("  read lister {target}/a.txt\n");
    let param = format!("target={target}");
    let mut s = start(dir.path(), &["run", "w.korin", "--param", &param]);
    s.wait_for("[y/N · ? keys]");
    assert!(s.text().contains("lister <target>/a.txt"), "{}", s.text());
    key(&mut s, "?");
    s.wait_for("[y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("f");
    s.wait_for("[y/N · Y all reads · s skip · v values · f compact]");
    let after = s.text();
    let toggled = after.find("v values · f compact]").unwrap();
    let full = format!("lister {target}/a.txt");
    assert!(after.find(&full).is_some_and(|i| i < toggled), "{after}");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // The rest of the run stays in the full view.
    assert!(
        s.text().contains(&format!("listed {target}/a.txt")),
        "{}",
        s.text()
    );
    let events = std::fs::read_to_string(run_dir(dir.path()).join("events.jsonl")).unwrap();
    assert!(events.contains(&format!("{target}/a.txt")), "{events}");
    assert!(!events.contains("<target>"), "{events}");
}

#[test]
fn f_and_enter_toggles_with_require_enter() {
    let (dir, target) = target_setup("  read lister {target}/a.txt\n");
    let param = format!("target={target}");
    let mut s = start(
        dir.path(),
        &["run", "w.korin", "--require-enter", "--param", &param],
    );
    s.wait_for("[y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    // `?` and Enter show every key.
    s.send("?\r");
    s.wait_for("[y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("f\r");
    s.wait_for("[y/N · Y all reads · s skip · v values · f compact]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(
        s.text().contains(&format!("listed {target}/a.txt")),
        "{}",
        s.text()
    );
}

#[test]
fn the_run_log_shows_full_paths_and_the_journal_never_shortens() {
    let (dir, target) = target_setup(concat!(
        "  read lister {target}/a.txt\n",
        "  record \"wrote {target}/a.txt\"\n",
    ));
    let param = format!("target={target}");
    let mut s = start(dir.path(), &["run", "w.korin", "--param", &param]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let text = s.text();
    // The run log reads like a shell session, so its paths are real and pasteable.
    assert!(text.contains(&format!("$ lister {target}/a.txt")), "{text}");
    assert!(
        text.contains(&format!("\n  listed {target}/a.txt")),
        "{text}"
    );
    assert!(text.contains(&format!("✓ wrote {target}/a.txt")), "{text}");
    assert!(text.contains("journal: ./.korin/runs/"), "{text}");
    let run = run_dir(dir.path());
    let report = std::fs::read_to_string(run.join("report.md")).unwrap();
    assert!(
        report.contains(&format!("- wrote {target}/a.txt")),
        "{report}"
    );
    let events = std::fs::read_to_string(run.join("events.jsonl")).unwrap();
    assert!(
        !events.contains("<target>") && !events.contains("<pwd>"),
        "{events}"
    );
}

#[test]
fn a_huge_value_is_cut_at_a_gate_and_a_confirm() {
    let dir = setup(
        "param big required\nstage \"a\"\n  confirm \"go on?\"\n  read echo {big}\n",
        &[],
    );
    let big = "x".repeat(400);
    let param = format!("big={big}");
    let mut s = start(dir.path(), &["run", "w.korin", "--param", &param]);
    s.wait_for("Run stage 1?");
    // The intro echoes the command line; the preview starts at the stage rule.
    let text = s.text();
    let preview = &text[text.find("Stage 1/1").unwrap()..];
    assert!(preview.contains("read ❯ echo"), "{preview}");
    assert!(preview.contains("…(+"), "{preview}");
    assert!(!preview.contains(&big), "the gate showed the whole value");
    s.answer("y");
    s.wait_for("go on? [y/N");
    let at_confirm = s.text();
    let after_gate = at_confirm.find("Run stage 1?").unwrap();
    assert!(at_confirm[after_gate..].contains("…(+"), "{at_confirm}");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let events = std::fs::read_to_string(run_dir(dir.path()).join("events.jsonl")).unwrap();
    assert!(events.contains(&big), "the journal lost the full value");
}

#[test]
fn a_prefix_follows_the_current_value_of_its_name() {
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  read pick /x/y/z\n",
            "    capture p = text\n",
            "stage \"b\"\n",
            "  read echo /a/b/c/old /x/y/z/q {p}/new\n",
        ),
        &[("pick", "echo \"$1\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    // At the second gate p is /x/y/z: only paths under it shorten.
    let text = s.text();
    let gate = &text[text.rfind("Stage 2/2").unwrap()..];
    assert!(gate.contains("/a/b/c/old <p>/q <p>/new"), "{gate}");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // The run log keeps the real paths.
    assert!(
        s.text().contains("$ echo /a/b/c/old /x/y/z/q /x/y/z/new"),
        "{}",
        s.text()
    );
}

// ---- guide mode ----

fn guide_setup(body: &str, scripts: &[(&str, &str)]) -> tempfile::TempDir {
    setup(&format!("mode guide\n{body}"), scripts)
}

#[test]
fn a_guide_pauses_before_each_stage_and_shows_no_preview() {
    let dir = guide_setup(
        concat!(
            "stage \"one\"\n  read echo first-ran\n",
            "stage \"two\"\n  note \"between\"\n  read echo second-ran\n",
        ),
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ continue · ? keys");
    // No preview: the step is not on screen before it runs.
    assert!(!s.text().contains("echo first-ran"), "{}", s.text());
    assert!(!s.text().contains("Run stage"), "{}", s.text());
    std::thread::sleep(Duration::from_millis(400));
    // A key that is not Enter, Space or f is ignored.
    s.send("x");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!s.text().contains("first-ran"), "x continued: {}", s.text());
    s.send("\r");
    s.wait_for("$ echo first-ran");
    s.wait_for("Stage 2/2");
    std::thread::sleep(Duration::from_millis(400));
    s.send(" ");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("$ echo second-ran"), "{}", s.text());
    let events = events(dir.path());
    assert_eq!(events.matches("\"pause\"").count(), 2, "{events}");
    assert!(!events.contains("\"gate\""), "{events}");
}

#[test]
fn a_guide_pause_takes_a_line_with_require_enter() {
    let dir = guide_setup("stage \"one\"\n  read echo ran\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin", "--require-enter"]);
    s.wait_for("↵ continue · ? keys");
    std::thread::sleep(Duration::from_millis(400));
    s.send("?\r");
    s.wait_for("↵ continue · Y all reads · s skip · v values · f full");
    std::thread::sleep(Duration::from_millis(400));
    s.send("f\r");
    s.wait_for("↵ continue · Y all reads · s skip · v values · f compact");
    std::thread::sleep(Duration::from_millis(400));
    s.send("\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("$ echo ran"), "{}", s.text());
}

#[test]
fn y_continues_a_pause_with_a_key_or_a_line() {
    let dir = guide_setup(
        "stage \"one\"\n  read echo first-ran\nstage \"two\"\n  read echo second-ran\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ continue");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y");
    s.wait_for("$ echo first-ran");
    s.wait_for("Stage 2/2");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("$ echo second-ran"), "{}", s.text());
    // `y` is not advertised.
    assert!(!s.text().contains("y continue"), "{}", s.text());

    let mut s = start(dir.path(), &["run", "w.korin", "--require-enter"]);
    s.wait_for("↵ continue");
    std::thread::sleep(Duration::from_millis(400));
    s.send("yes\r");
    s.wait_for("Stage 2/2");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_guide_pauses_before_an_interactive_step() {
    let dir = guide_setup(
        "stage \"one\"\n  interactive fakeui\n",
        &[("fakeui", "touch \"$PWD/opened\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ continue");
    s.answer("");
    s.wait_for("↵ open · Ctrl-C cancel");
    assert!(s.text().contains("$ fakeui"), "{}", s.text());
    // A prompt with no keys beyond its answers offers no `?`.
    assert!(!s.text().contains("open · ? keys"), "{}", s.text());
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        !marker(dir.path(), "opened").exists(),
        "opened before the pause"
    );
    s.send("\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(marker(dir.path(), "opened").exists());
}

// ---- hidden input ----

/// What the terminal shows once every byte so far is drawn, row by row.
fn screen(s: &Session) -> String {
    let rows = std::num::NonZero::new(40).unwrap();
    let cols = std::num::NonZero::new(200).unwrap();
    let mut parser = vt100::Parser::new(rows, cols, 0);
    parser.process(&s.bytes());
    parser.screen().contents()
}

#[test]
fn hidden_input_counts_characters_and_leaves_only_a_tick() {
    let dir = setup(
        "stage \"a\"\n  ask secret token \"Token?\"\n  read showlen {token}\n",
        &[("showlen", "echo \"len=${#1}\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y");
    s.wait_for("token (hidden):");
    s.send("ab");
    s.wait_for("· 2 chars");
    // A paste arrives as one read; é is two bytes but one character.
    s.send("cdé");
    s.wait_for("· 5 chars");
    s.send("\x7f");
    s.wait_for("· 4 chars");
    // An arrow key is ignored, and Ctrl-U clears the line.
    s.send("\x1b[D\x15");
    s.wait_for("· 0 chars");
    s.send("s3cret");
    s.wait_for("· 6 chars");
    s.send("\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let shown = screen(&s);
    // The prompt goes with the pane; the run log keeps one record, with no length.
    assert!(shown.contains("→ token = ••••  (asked)"), "{shown}");
    assert!(!shown.contains("token (hidden):"), "{shown}");
    assert!(
        !shown.contains("chars"),
        "the length stayed on screen:\n{shown}"
    );
    assert!(!s.text().contains("s3cret"), "{}", s.text());
    // The command got the whole value, and the journal holds no length.
    assert!(s.text().contains("len=6"), "{}", s.text());
    assert!(!events(dir.path()).contains("chars"));
}

// ---- the config file ----

#[test]
fn the_config_file_sets_the_starting_view_and_require_enter() {
    let dir = setup("stage \"a\"\n  read true\n", &[]);
    let config = dir.path().join("config.kdl");
    std::fs::write(&config, "view full\nrequire-enter #true\n").unwrap();
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &[("KORIN_CONFIG", config)]);
    s.wait_for("[y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("?\r");
    s.wait_for("v values · f compact]");
    std::thread::sleep(Duration::from_millis(400));
    // With require-enter, y alone does not answer the gate.
    s.send("y");
    std::thread::sleep(Duration::from_millis(400));
    assert!(!s.text().contains("$ true"), "{}", s.text());
    s.send("\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

// ---- the legend ----

#[test]
fn the_legend_explains_each_prefix_and_l_hides_it() {
    let (dir, target) = target_setup("  read lister {target}/a.txt\n");
    let param = format!("target={target}");
    let mut s = start(dir.path(), &["run", "w.korin", "--param", &param]);
    s.wait_for("[y/N · ? keys]");
    let entry = format!("<target> = {target}");
    let before = s.text();
    // Under the preview that shows it. The run log shows full paths, so it needs none.
    assert_eq!(before.matches(&entry).count(), 1, "{before}");
    // The run log shows full paths, so the intro has no legend either.
    assert!(!before.contains("<pwd> = "), "{before}");
    std::thread::sleep(Duration::from_millis(400));
    s.send("l");
    s.wait_for_nth("[y/N · ? keys]", 2);
    let after = s.text();
    let redrawn = &after[after.find("? keys] l").unwrap()..];
    assert!(redrawn.contains("lister <target>/a.txt"), "{redrawn}");
    assert!(
        !redrawn.contains(&entry),
        "the legend is still shown:\n{redrawn}"
    );
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let events = std::fs::read_to_string(run_dir(dir.path()).join("events.jsonl")).unwrap();
    assert!(!events.contains(" = "), "{events}");
}

#[test]
fn the_config_file_can_start_with_the_legend_hidden() {
    let (dir, target) = target_setup("  read lister {target}/a.txt\n");
    let config = dir.path().join("config.kdl");
    std::fs::write(&config, "legend #false\n").unwrap();
    let param = format!("target={target}");
    let mut s = start_with_env(
        dir.path(),
        &["run", "w.korin", "--param", &param],
        &[("KORIN_CONFIG", config)],
    );
    s.wait_for("[y/N · ? keys]");
    assert!(!s.text().contains(" = "), "{}", s.text());
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn the_last_row_during_a_slow_command_is_its_output() {
    let dir = setup(
        "stage \"a\"\n  read slow\n  read echo after\n",
        &[("slow", "echo first-line; echo newest-line; sleep 2")],
    );
    let mut s = start_sized(dir.path(), &["run", "w.korin"], &[], 24, 80);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("newest-line");
    std::thread::sleep(Duration::from_millis(300));
    let shown = viewport(&s, 24, 80);
    let rows: Vec<&str> = shown
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    assert!(rows.last().unwrap().contains("newest-line"), "{shown}");
    let progress = rows.iter().position(|r| r.contains("▶ 1/1 a")).unwrap();
    let head = rows.iter().position(|r| r.contains("$ slow")).unwrap();
    assert!(progress < head, "{shown}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn the_legend_explains_korin_out_at_the_gate_and_leaves_the_running_pane() {
    let dir = setup(
        "stage \"a\"\n  mutate touch {korin.out}/marker\n  read sleep 0.5\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    let gate = s.text();
    assert!(gate.contains("touch <korin.out>/marker"), "{gate}");
    assert!(gate.contains("<korin.out> = "), "{gate}");
    assert!(gate.contains("/<step>"), "{gate}");
    let before = s.text().len();
    s.answer("y");
    s.wait_for("$ sleep 0.5");
    let running = s.text()[before..].to_string();
    assert!(!running.contains("<korin.out> = "), "{running}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

// ---- the values view ----

#[test]
fn v_at_a_gate_changes_a_value_and_redraws_the_preview() {
    let dir = setup(
        "param name = \"world\"\nstage \"a\"\n  read greet {name}\n",
        &[("greet", "echo \"hello $1\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("[y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("v");
    s.wait_for("number to change");
    assert!(s.text().contains("1  name  world  param"), "{}", s.text());
    s.send("1\r");
    s.wait_for("r replace · Enter keep");
    std::thread::sleep(Duration::from_millis(400));
    s.send("r");
    s.wait_for_nth("? name:", 2);
    s.send("mars\r");
    s.wait_for_nth("number to change", 2);
    s.send("\r");
    s.wait_for_nth("[y/N · ? keys]", 2);
    let text = s.text();
    let redrawn = &text[text.rfind("number to change").unwrap()..];
    assert!(redrawn.contains("greet mars"), "{redrawn}");
    std::thread::sleep(Duration::from_millis(400));
    s.send("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("hello mars"), "{}", s.text());
    let events = events(dir.path());
    assert!(
        events.contains(r#""by":"operator","kind":"value_set","name":"name""#)
            && events.contains(r#""value":"mars""#),
        "{events}"
    );
}

#[test]
fn a_withheld_value_shows_only_its_placeholder_until_replaced() {
    const SECRET: &str = "hunter2-very-secret";
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  read issue\n",
            "    expect o = exit 2\n",
            "    capture secret tok = jq .token\n",
            "    capture report = file {korin.out}/r.json jq json . on o\n",
            "stage \"b\"\n",
            "  note \"between\"\n",
            "stage \"c\"\n",
            "  when o\n",
            "    read show {report}\n",
        ),
        &[
            (
                "issue",
                &format!(
                    "echo '{{\"token\":\"{SECRET}\"}}' > \"$KORIN_OUT/r.json\"; echo 'raw {SECRET}'; exit 2"
                ),
            ),
            ("show", "echo \"got $1\""),
        ],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("v");
    s.wait_for("number to change");
    let text = s.text();
    let row = text
        .lines()
        .find(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            words.len() > 1 && words[0].parse::<usize>().is_ok() && words[1] == "report"
        })
        .unwrap_or_else(|| panic!("no report row:\n{text}"));
    assert!(row.contains("«withheld:report»"), "{row}");
    let number = row.split_whitespace().next().unwrap().to_string();
    s.send(&format!("{number}\r"));
    s.wait_for("report: r replace");
    // The edit prompt never offers the old value.
    assert!(!s.text().contains(SECRET), "{}", s.text());
    std::thread::sleep(Duration::from_millis(400));
    s.send("r");
    s.wait_for("report (JSON):");
    s.send("not json\r");
    s.wait_for("not a value for `report`");
    s.send("\"fixed\"\r");
    // The listing comes back with the new value; the dialog redraws its lines in the pane,
    // so earlier prompts show again in the raw output.
    s.wait_for("report  \"fixed\"");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\r");
    s.wait_for_nth("Run stage 2?", 2);
    s.answer("y");
    s.wait_for("Run stage 3?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("got \"fixed\""), "{}", s.text());
    assert!(!s.text().contains(SECRET), "{}", s.text());
}

/// The number of a name's row in the values view, from the last listing shown.
fn row_number(text: &str, name: &str) -> String {
    let listing = &text[text.rfind("  values").unwrap()..];
    listing
        .lines()
        .find_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            (words.len() > 1 && words[0].parse::<usize>().is_ok() && words[1] == name)
                .then(|| words[0].to_string())
        })
        .unwrap_or_else(|| panic!("no row for {name}:\n{listing}"))
}

#[test]
fn values_made_in_the_stage_can_be_edited_by_type_at_a_confirm() {
    let dir = setup(
        concat!(
            "stage \"a\"\n",
            "  read printf \"one\\ntwo\\n\"\n",
            "    capture items = lines\n",
            "  read echo tag=x\n",
            "    capture tag? = regex /tag=(\\w+)/\n",
            "  read echo hi\n",
            "    capture word = text\n",
            "  confirm \"Continue?\"\n",
            "  read showargs {items...}\n",
            "  each it in items\n",
            "    read showone {it}\n",
            "  when exists tag\n",
            "    note \"tag is {tag}\"\n",
            "  read showargs \"[{word}]\"\n",
        ),
        &[
            ("showargs", "echo \"$# args: $*\""),
            ("showone", "echo \"one:$1\""),
        ],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Continue?");
    std::thread::sleep(Duration::from_millis(400));
    s.send("v");
    s.wait_for("number to change");
    let text = s.text();
    assert!(text.contains(r#"["one","two"]"#), "{text}");
    // A list: one item per line, then an empty line.
    s.send(&format!("{}\r", row_number(&text, "items")));
    s.wait_for("items: r replace");
    std::thread::sleep(Duration::from_millis(400));
    s.send("r");
    s.wait_for("one item per line");
    s.send("a b\r");
    s.wait_for_nth("…", 1);
    s.send("c\r");
    s.wait_for_nth("…", 2);
    s.send("\r");
    // The empty string.
    s.wait_for_nth("number to change", 2);
    s.send(&format!("{}\r", row_number(&s.text(), "word")));
    s.wait_for("word: r replace");
    std::thread::sleep(Duration::from_millis(400));
    s.send("r");
    s.wait_for_nth("? word:", 2);
    s.send("\r");
    // Clearing an optional capture.
    s.wait_for_nth("number to change", 3);
    s.send(&format!("{}\r", row_number(&s.text(), "tag")));
    s.wait_for("tag: r replace · c clear");
    std::thread::sleep(Duration::from_millis(400));
    s.send("c");
    s.wait_for_nth("number to change", 4);
    let text = s.text();
    let listing = &text[text.rfind("  values").unwrap()..];
    assert!(listing.contains(r#"["a b","c"]"#), "{listing}");
    assert!(listing.contains("absent"), "{listing}");
    s.send("\r");
    s.wait_for_nth("Continue?", 2);
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let text = s.text();
    assert!(text.contains("2 args: a b c"), "{text}");
    assert!(text.contains("one:a b") && text.contains("one:c"), "{text}");
    assert!(text.contains("1 args: []"), "{text}");
    assert!(!events(dir.path()).contains("tag is x"), "{text}");
}

// ---- skipping ----

/// Presses one key at a single-key prompt, after its arming delay.
fn key(s: &mut Session, key: &str) {
    std::thread::sleep(Duration::from_millis(400));
    s.send(key);
}

const SKIP_WIZARD: &str = concat!(
    "stage \"one\"\n  read true\n",
    "stage \"make\"\n  read make-id\n    capture id = text\n",
    "stage \"use\"\n  read use {id}\n",
    "stage \"last\"\n  read true\n",
);

fn skip_setup(body: &str) -> tempfile::TempDir {
    setup(
        body,
        &[
            ("make-id", "echo id-7"),
            ("use", "echo \"using $*\""),
            ("mark", "touch \"$PWD/marked-$1\""),
        ],
    )
}

#[test]
fn s_at_a_gate_skips_the_stage_and_its_dependents() {
    let dir = skip_setup(SKIP_WIZARD);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2? [y/N · ? keys]");
    key(&mut s, "s");
    s.wait_for("also skips:");
    assert!(
        s.text().contains("stage 3 \"use\"  reads `id` (2.1)"),
        "{}",
        s.text()
    );
    s.wait_for("a skip all · v set values by hand · Esc back");
    key(&mut s, "a");
    s.wait_for("Run stage 4?");
    let text = s.text();
    assert!(
        text.contains("━ skipped: reads `id` from stage 2 ━━"),
        "{text}"
    );
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(!s.text().contains("using"), "{}", s.text());
    let events = events(dir.path());
    assert!(
        events.contains(r#""by":"operator","kind":"stage_skip","needs":[],"stage":2"#),
        "{events}"
    );
    assert!(
        events.contains(r#""by":"dependency","kind":"stage_skip","needs":["id"],"stage":3"#),
        "{events}"
    );
}

#[test]
fn a_value_set_by_hand_keeps_the_dependent_and_esc_throws_it_away() {
    let dir = skip_setup(SKIP_WIZARD);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    // First set a value, then go back: nothing changes.
    key(&mut s, "s");
    s.wait_for("v set values by hand");
    key(&mut s, "v");
    s.wait_for("number to set");
    s.send("1\r");
    s.wait_for("? id:");
    s.send("thrown-away\r");
    // The dialog redraws its lines in the pane, so earlier prompts show again in the raw
    // output; wait for korin to go quiet at its next prompt instead of counting them.
    s.settle(Duration::from_millis(400));
    s.send("\r");
    s.wait_for("now skips nothing else");
    key(&mut s, "\x1b");
    s.wait_for_nth("Run stage 2?", 2);
    assert!(!events(dir.path()).contains("value_set"));
    // Then set it, and skip.
    key(&mut s, "s");
    s.wait_for_nth("v set values by hand", 2);
    key(&mut s, "v");
    s.settle(Duration::from_millis(400));
    s.send("1\r");
    s.settle(Duration::from_millis(400));
    s.send("hand-9\r");
    s.settle(Duration::from_millis(400));
    s.send("\r");
    s.wait_for_nth("now skips nothing else", 2);
    key(&mut s, "s");
    s.wait_for("Run stage 3?");
    s.answer("y");
    s.wait_for("Run stage 4?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("using hand-9"), "{}", s.text());
    assert!(!s.text().contains("using thrown-away"), "{}", s.text());
    let events = events(dir.path());
    assert_eq!(events.matches("value_set").count(), 1, "{events}");
}

#[test]
fn s_at_a_pause_and_at_a_confirm() {
    let dir = skip_setup(concat!(
        "gates mutating\n",
        "stage \"look\"\n  read mark look\n",
        "stage \"change\"\n  mutate mark a\n  confirm \"Go on?\"\n  mutate mark b\n",
        "stage \"after\"\n  read mark after\n",
    ));
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ continue · ? keys");
    key(&mut s, "s");
    s.wait_for("Run stage 2?");
    assert!(s.text().contains("━ skipped ━━"), "{}", s.text());
    s.answer("y");
    s.wait_for("Go on? [y/N · ? keys]");
    key(&mut s, "s");
    s.wait_for("the rest of stage 2 was skipped");
    s.wait_for_nth("↵ continue", 2);
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(!dir.path().join("marked-look").exists());
    assert!(dir.path().join("marked-a").exists());
    assert!(!dir.path().join("marked-b").exists());
    assert!(dir.path().join("marked-after").exists());
    assert!(events(dir.path()).contains(r#""from_step":"2.2""#));
}

#[test]
fn skipping_a_skip_ends_stage_asks_and_ends_the_run() {
    let dir = skip_setup(concat!(
        "stage \"cutover\"\n  skip ends\n  mutate mark cutover\n",
        "stage \"after\"\n  mutate mark after\n",
    ));
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    key(&mut s, "s");
    s.wait_for("Skipping stage 1 ends the run. End now?");
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(
        s.text().contains("ended: stage 1 was skipped"),
        "{}",
        s.text()
    );
    assert!(!dir.path().join("marked-after").exists());
}

#[test]
fn a_skip_never_stage_offers_no_skip() {
    let dir = skip_setup("stage \"a\"\n  skip never\n  read true\n");
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1? [y/N · ? keys]");
    // `?` shows every key: `s` is not one of them.
    key(&mut s, "?");
    s.wait_for("Run stage 1? [y/N · Y all reads · v values · f full · l legend]");
    key(&mut s, "s");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!s.text().contains("skipped"), "{}", s.text());
    s.send("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

const ASK_WIZARD: &str = concat!(
    "stage \"make\"\n  read make-id\n    capture id = text\n",
    "stage \"asks\"\n  ask name \"Name?\"\n  read use {id}\n",
    "stage \"last\"\n  read use {name}\n",
);

#[test]
fn esc_leaves_answers_from_param_unstored() {
    let dir = skip_setup(ASK_WIZARD);
    let mut s = start(dir.path(), &["run", "w.korin", "--param", "name=ada"]);
    s.wait_for("Run stage 1?");
    key(&mut s, "s");
    s.wait_for("also skips:");
    key(&mut s, "\x1b");
    s.wait_for_nth("Run stage 1?", 2);
    assert!(!events(dir.path()).contains("value_set"));
    s.answer("y");
    s.wait_for("Run stage 2?");
    s.answer("y");
    s.wait_for("Run stage 3?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("using ada"), "{}", s.text());
    assert!(!events(dir.path()).contains("value_set"));
}

#[test]
fn a_revived_stage_runs_its_ask_as_usual() {
    for supplied in [true, false] {
        let dir = skip_setup(ASK_WIZARD);
        let mut args = vec!["run", "w.korin"];
        if supplied {
            args.extend(["--param", "name=ada"]);
        }
        let mut s = start(dir.path(), &args);
        s.wait_for("Run stage 1?");
        key(&mut s, "s");
        s.wait_for("v set values by hand");
        key(&mut s, "v");
        s.wait_for("number to set");
        let text = s.text();
        let listing = &text[text.rfind("values to set by hand").unwrap()..];
        let number = listing
            .lines()
            .find(|l| l.split_whitespace().nth(1) == Some("id"))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_else(|| panic!("{listing}"))
            .to_string();
        s.send(&format!("{number}\r"));
        s.wait_for("? id:");
        s.send("hand-1\r");
        s.wait_for_nth("number to set", 2);
        s.send("\r");
        s.wait_for("now skips nothing else");
        key(&mut s, "s");
        s.wait_for("Run stage 2?");
        s.answer("y");
        if !supplied {
            s.wait_for("Name?");
            s.wait_for("? name:");
            s.send("bo\r");
        }
        s.wait_for("Run stage 3?");
        s.answer("y");
        assert_eq!(s.wait(), 0, "{supplied}: {}", s.text());
        let who = if supplied { "ada" } else { "bo" };
        assert!(s.text().contains(&format!("using {who}")), "{}", s.text());
        assert!(s.text().contains("using hand-1"), "{}", s.text());
        let events = events(dir.path());
        assert_eq!(
            events.matches("value_set").count(),
            1,
            "{supplied}: {events}"
        );
        assert!(!events.contains(r#""by":"--param""#), "{events}");
    }
}

#[test]
fn a_bare_from_picks_the_stage_and_shows_what_it_may_ask_for() {
    let dir = skip_setup(SKIP_WIZARD);
    // The wizard sits in the stage's place: there is no file of its own.
    let mut s = start(dir.path(), &["run", "--from", "w.korin"]);
    s.wait_for("Start at which stage?");
    s.wait_for("asks for nothing from earlier stages");
    key(&mut s, "j");
    key(&mut s, "\x1b[B");
    s.wait_for("may ask for: id");
    key(&mut s, "\r");
    s.wait_for("Start at which stage? 3 \"use\"");
    s.wait_for("Skipping the stages before the run also skips:");
    s.send("\x03");
    assert_eq!(s.wait(), 130, "{}", s.text());
}

#[test]
fn quitting_the_picker_starts_nothing() {
    let dir = skip_setup(&format!("preflight\n  read mark preflight\n{SKIP_WIZARD}"));
    let mut s = start(dir.path(), &["run", "w.korin", "--from"]);
    s.wait_for("Start at which stage?");
    key(&mut s, "q");
    assert_eq!(s.wait(), 130, "{}", s.text());
    assert!(s.text().contains("no stage picked"), "{}", s.text());
    assert!(!dir.path().join("marked-preflight").exists());
    assert!(!dir.path().join(".korin").exists());
}

#[test]
fn the_picker_leaves_out_values_the_command_line_gives() {
    let dir = skip_setup(SKIP_WIZARD);
    let mut s = start(
        dir.path(),
        &["run", "w.korin", "--from", "--set", "id=old-3"],
    );
    s.wait_for("Start at which stage?");
    key(&mut s, "k");
    key(&mut s, "k");
    s.wait_for("❯ 3  use");
    assert!(!s.text().contains("may ask for"), "{}", s.text());
    s.send("\x03");
    assert_eq!(s.wait(), 130, "{}", s.text());
}

#[test]
fn from_in_a_terminal_asks_for_values_after_the_preflight() {
    let dir = skip_setup(&format!("preflight\n  read mark preflight\n{SKIP_WIZARD}"));
    let mut s = start(dir.path(), &["run", "w.korin", "--from", "use"]);
    s.wait_for("Run the preflight?");
    s.answer("y");
    s.wait_for("Skipping the stages before the run also skips:");
    assert!(dir.path().join("marked-preflight").exists());
    s.wait_for("v set values by hand · Esc stop");
    key(&mut s, "v");
    s.wait_for("number to set");
    s.send("1\r");
    s.wait_for("? id:");
    s.send("old-3\r");
    s.wait_for_nth("number to set", 2);
    s.send("\r");
    s.wait_for("now skips nothing else");
    key(&mut s, "s");
    s.wait_for("Run stage 3?");
    s.answer("y");
    s.wait_for("Run stage 4?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("using old-3"), "{}", s.text());
}

#[test]
fn the_plan_pane_redacts_a_secret_that_spans_two_rows() {
    let dir = setup(
        "param token secret\nstage \"a\"\n  read slow\n  note \"x tok-ab\\ncd-99\"\n",
        &[("slow", "echo started; sleep 1; echo finished")],
    );
    let env = vec![("KORIN_SECRET_TOKEN", PathBuf::from("tok-ab\ncd-99"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    let before = s.raw().len();
    s.answer("y");
    s.wait_for("started");
    let running = strip_ansi(&s.raw()[before..]);
    assert!(running.contains("step 1 of 2 · next: note"), "{running:?}");
    assert!(running.contains("«secret:token»"), "{running:?}");
    assert!(!running.contains("tok-ab"), "{running:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

// ---- scripts ----

const TOKEN: &str = "tok-4815162342";

/// A wizard with two scripts beside it, and a fake pager that copies what it is given.
fn script_setup(body: &str) -> tempfile::TempDir {
    let dir = setup(
        &format!("param token secret\n{body}"),
        &[(
            "fake-pager",
            "cat \"$1\" >> \"$(dirname \"$0\")/../paged.txt\"; echo --- >> \"$(dirname \"$0\")/../paged.txt\"",
        )],
    );
    for (name, text) in [
        (
            "short.sh",
            format!("#!/bin/sh\necho short\n# token {TOKEN}\n"),
        ),
        (
            "long.sh",
            "#!/bin/sh\necho 1\necho 2\necho 3\necho 4\n".to_string(),
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn script_env(dir: &Path, pager: &str) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("KORIN_SECRET_TOKEN", PathBuf::from(TOKEN)),
        ("PAGER", dir.join("bin").join(pager)),
    ]
}

#[test]
fn a_short_script_shows_in_full_and_a_long_one_opens_in_the_pager() {
    let dir = script_setup("stage \"a\"\n  script read ./short.sh\n  script read ./long.sh\n");
    let mut s = start_with_env(
        dir.path(),
        &["run", "w.korin", "--script-lines", "3"],
        &script_env(dir.path(), "fake-pager"),
    );
    s.wait_for("? keys]");
    let text = s.text();
    assert!(text.contains("│ echo short"), "{text}");
    assert!(text.contains("│ # token «secret:token»"), "{text}");
    assert!(text.contains("│ 5 lines · o to open"), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    // Two scripts: `o` lists them, and the pager gets a redacted copy of the one picked.
    key(&mut s, "o");
    s.wait_for("number to open");
    s.send("1\r");
    s.wait_for_nth("? keys]", 2);
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let paged = std::fs::read_to_string(dir.path().join("paged.txt")).unwrap();
    assert!(paged.contains("echo short"), "{paged}");
    assert!(
        paged.contains("«secret:token»") && !paged.contains(TOKEN),
        "{paged}"
    );
    let events = events(dir.path());
    assert!(events.contains("script_sha256"), "{events}");
}

#[test]
fn o_at_a_later_gate_opens_a_folded_output_in_full() {
    let dir = setup(
        "stage \"a\"\n  read many\nstage \"b\"\n  read true\n",
        &[
            ("many", "seq 1 40"),
            ("fake-pager", "cp \"$1\" \"$PWD/paged.txt\""),
        ],
    );
    let env = vec![("PAGER", dir.path().join("bin").join("fake-pager"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2? [y/N · ? keys]");
    // One folded output: `o` opens it at once, in full.
    key(&mut s, "o");
    s.wait_for_nth("? keys]", 2);
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let paged = std::fs::read_to_string(dir.path().join("paged.txt")).unwrap();
    let expected = (1..=40).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "{n}");
        text
    });
    assert_eq!(paged, expected);
    // The spools went with the run's scratch root, under the run's TMPDIR.
    let tmp = dir.path().join("tmp");
    let leftover: Vec<_> = std::fs::read_dir(&tmp)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(
        leftover.is_empty(),
        "left in {}: {leftover:?}",
        tmp.display()
    );
}

#[test]
fn the_o_picker_lists_scripts_then_outputs_newest_first() {
    let dir = setup(
        "stage \"a\"\n  read many 1\n  read many 2\nstage \"b\"\n  read true\n",
        &[
            ("many", "seq \"$1\" 40"),
            ("fake-pager", "cp \"$1\" \"$PWD/paged.txt\""),
        ],
    );
    let env = vec![("PAGER", dir.path().join("bin").join("fake-pager"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    key(&mut s, "o");
    s.wait_for("number to open");
    let text = s.text();
    let listing = &text[text.rfind("open:").unwrap()..];
    let first = listing
        .find("1  output  text      1.2  $ many 2")
        .unwrap_or_else(|| panic!("{listing}"));
    let second = listing
        .find("2  output  text      1.1  $ many 1")
        .unwrap_or_else(|| panic!("{listing}"));
    assert!(first < second, "{listing}");
    s.send("2\r");
    s.wait_for_nth("? keys]", 2);
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let paged = std::fs::read_to_string(dir.path().join("paged.txt")).unwrap();
    assert!(paged.starts_with("1\n2\n"), "{paged}");
}

#[test]
fn the_o_picker_opens_each_kind_in_its_own_opener() {
    let dir = setup(
        "stage \"a\"\n  read emit-json\n  read seq 1 20\n    output markdown\nstage \"b\"\n  read true\n",
        &[
            (
                "emit-json",
                "echo 'warning: slow' >&2; echo '['; seq 1 20 | sed 's/$/,/'; echo '0]'",
            ),
            (
                "fake-json",
                "echo \"$1\" > \"$PWD/json.path\"; cp \"$1\" \"$PWD/json.txt\"",
            ),
            (
                "fake-md",
                "echo \"$1\" > \"$PWD/md.path\"; cp \"$1\" \"$PWD/md.txt\"",
            ),
        ],
    );
    let bin = dir.path().join("bin");
    let env = vec![
        ("KORIN_OPEN_JSON", bin.join("fake-json")),
        ("KORIN_OPEN_MARKDOWN", bin.join("fake-md")),
        ("PAGER", bin.join("no-such-pager")),
    ];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    key(&mut s, "o");
    s.wait_for("number to open");
    let text = s.text();
    let listing = &text[text.rfind("open:").unwrap()..];
    assert!(listing.contains("1  output  markdown  1.2"), "{listing}");
    assert!(listing.contains("2  output  json      1.1"), "{listing}");
    s.send("2\r");
    s.wait_for_nth("? keys]", 2);
    key(&mut s, "o");
    s.wait_for_nth("number to open", 2);
    s.send("1\r");
    s.wait_for_nth("? keys]", 3);
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // JSON opens with stdout alone, from a `.json` copy.
    let json = std::fs::read_to_string(dir.path().join("json.txt")).unwrap();
    assert!(json.starts_with("[\n1,\n"), "{json}");
    assert!(!json.contains("warning"), "{json}");
    let path = std::fs::read_to_string(dir.path().join("json.path")).unwrap();
    let extension = |p: &str| {
        Path::new(p.trim_end())
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
    };
    assert_eq!(extension(&path).as_deref(), Some("json"), "{path}");
    let md = std::fs::read_to_string(dir.path().join("md.path")).unwrap();
    assert_eq!(extension(&md).as_deref(), Some("md"), "{md}");
}

#[test]
fn esc_leaves_the_o_picker_at_once_with_digits_typed() {
    let dir = setup(
        "stage \"a\"\n  read many 1\n  read many 2\nstage \"b\"\n  read true\n",
        &[
            ("many", "seq \"$1\" 40"),
            ("fake-pager", "cp \"$1\" \"$PWD/paged.txt\""),
        ],
    );
    let env = vec![("PAGER", dir.path().join("bin").join("fake-pager"))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    key(&mut s, "o");
    s.wait_for("number to open, Esc or Enter to go back:");
    std::thread::sleep(Duration::from_millis(200));
    s.send("1");
    std::thread::sleep(Duration::from_millis(200));
    s.send("\x1b");
    s.wait_for_nth("? keys]", 2);
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(
        !dir.path().join("paged.txt").exists(),
        "Esc opened the output"
    );
}

#[test]
fn without_a_pager_the_script_prints_redacted() {
    let dir = script_setup("stage \"a\"\n  script read ./short.sh\n");
    let mut s = start_with_env(
        dir.path(),
        &["run", "w.korin", "--script-lines", "0"],
        &script_env(dir.path(), "no-such-pager"),
    );
    s.wait_for("? keys]");
    assert!(s.text().contains("│ 3 lines · o to open"), "{}", s.text());
    key(&mut s, "o");
    s.wait_for_nth("? keys]", 2);
    let text = s.text();
    assert!(text.contains("│ # token «secret:token»"), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_script_changed_after_the_gate_does_not_run() {
    let dir = script_setup(concat!(
        "stage \"a\"\n",
        "  mutate sh -c \"echo 'echo changed' >> short.sh\"\n",
        "  confirm \"Go on?\"\n",
        "  script read ./short.sh\n",
    ));
    let mut s = start_with_env(
        dir.path(),
        &["run", "w.korin"],
        &script_env(dir.path(), "fake-pager"),
    );
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Go on? [y/N");
    let text = s.text();
    let confirm = &text[text.rfind("next:").unwrap()..];
    // The confirm shows the pinned text, and says the file changed.
    assert!(confirm.contains("│ echo short"), "{confirm}");
    assert!(!confirm.contains("echo changed"), "{confirm}");
    assert!(
        confirm.contains("changed on disk since the gate"),
        "{confirm}"
    );
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(
        s.text()
            .contains("changed after the gate; nothing in step 1.3 ran"),
        "{}",
        s.text()
    );
    assert!(!s.text().contains("\n      │ short"), "{}", s.text());
}

// ---- retry ----

const RETRY_WIZARD: &str = "stage \"a\"\n  retry\n  read mark-first\n  read flaky\n  read true\n";

fn retry_setup() -> tempfile::TempDir {
    setup(
        RETRY_WIZARD,
        &[
            ("mark-first", "echo x >> \"$PWD/first.log\""),
            (
                "flaky",
                "if [ -f \"$PWD/flag\" ]; then echo ok; else touch \"$PWD/flag\"; echo bad; exit 3; fi",
            ),
        ],
    )
}

fn first_runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("first.log"))
        .unwrap_or_default()
        .lines()
        .count()
}

#[test]
fn r_retries_a_stage_from_the_step_that_failed() {
    let dir = retry_setup();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("R retry stage");
    assert!(s.text().contains("stage 1 failed at 1.2"), "{}", s.text());
    key(&mut s, "r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // The step before the failure ran once.
    assert_eq!(first_runs(dir.path()), 1);
    let screen = s.screen();
    assert!(
        screen.contains("↻ retry 2 of stage 1, from 1.2"),
        "{screen}"
    );
    assert!(screen.contains("retried 1×"), "{screen}");
    // The prompt and its pane are gone from the run log.
    assert!(!screen.contains("R retry stage"), "{screen}");
}

#[test]
fn shift_r_retries_the_whole_stage() {
    let dir = retry_setup();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("R retry stage");
    key(&mut s, "R");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert_eq!(first_runs(dir.path()), 2);
    assert!(
        s.screen().contains("↻ retry 2 of stage 1, from 1.1"),
        "{}",
        s.screen()
    );
}

#[test]
fn q_at_the_retry_prompt_fails_the_run() {
    let dir = retry_setup();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("R retry stage");
    key(&mut s, "q");
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert_eq!(first_runs(dir.path()), 1);
    assert!(!s.screen().contains("↻ retry"), "{}", s.screen());
}

#[test]
fn ctrl_c_in_a_retry_stage_offers_no_retry() {
    let dir = setup(
        "stage \"a\"\n  retry\n  read slow\n",
        &[("slow", "echo started; sleep 5")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("started");
    std::thread::sleep(Duration::from_millis(300));
    s.send("\x03");
    let code = s.wait();
    assert_ne!(code, 0, "{}", s.text());
    assert!(!s.text().contains("R retry stage"), "{}", s.text());
}

// ---- Y: all reads ----

/// Raw keys, then lines: every `Y` test runs both ways.
const MODES: [&[&str]; 2] = [&[], &["--require-enter"]];

fn run_args<'a>(mode: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["run", "w.korin"];
    args.extend_from_slice(extra);
    args.extend_from_slice(mode);
    args
}

#[test]
fn upper_y_at_the_preflight_runs_later_reads_and_stops_at_a_mutating_gate() {
    for mode in MODES {
        let dir = setup(
            concat!(
                "gates mutating\n",
                "preflight\n  read echo pre-ran\n",
                "stage \"look\"\n  read echo looked\n",
                "stage \"change\"\n  mutate mark change\n",
                "stage \"after\"\n  read echo after-ran\n",
            ),
            &[("mark", "touch \"$PWD/marked-$1\"")],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("↵ continue · ? keys");
        s.answer("Y");
        s.wait_for("Run stage 2? [y/N · ? keys]");
        let text = s.text();
        assert!(text.contains("$ echo looked"), "{mode:?}: {text}");
        assert!(!text.contains("$ mark change"), "{mode:?}: {text}");
        assert!(!marker(dir.path(), "marked-change").exists(), "{mode:?}");
        s.answer("y");
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
        assert!(s.text().contains("$ echo after-ran"), "{}", s.text());
        let events = events(dir.path());
        assert_eq!(events.matches("\"all_reads\"").count(), 1, "{events}");
        // Stages 1 and 3 continued on their own, by Y and not by --yes.
        assert_eq!(events.matches(r#""by":"Y""#).count(), 2, "{events}");
        assert!(
            events.contains(r#""approved":true,"kind":"gate","stage":2"#),
            "{events}"
        );
    }
}

#[test]
fn upper_y_under_gates_all_approves_only_later_read_only_gates() {
    for mode in MODES {
        let dir = setup(
            concat!(
                "stage \"one\"\n  read echo one-ran\n",
                "stage \"two\"\n  mutate mark two\n",
                "stage \"three\"\n  read echo three-ran\n",
            ),
            &[("mark", "touch \"$PWD/marked-$1\"")],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("Run stage 1?");
        s.answer("Y");
        s.wait_for("Run stage 2?");
        assert!(!marker(dir.path(), "marked-two").exists(), "{mode:?}");
        s.answer("y");
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
        assert!(!s.text().contains("Run stage 3?"), "{}", s.text());
        let events = events(dir.path());
        assert!(
            events.contains(r#""by":"Y","kind":"gate_auto","stage":3"#),
            "{events}"
        );
        assert_eq!(events.matches("gate_auto").count(), 1, "{events}");
    }
}

#[test]
fn upper_y_at_a_confirm_leaves_later_confirms_asking() {
    for mode in MODES {
        let dir = setup(
            concat!(
                "gates mutating\n",
                "stage \"one\"\n  read echo found\n  confirm \"go on?\"\n  mutate mark one\n",
                "stage \"two\"\n  confirm \"really?\"\n  read echo two-ran\n",
            ),
            &[("mark", "touch \"$PWD/marked-$1\"")],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("Run stage 1?");
        s.answer("y");
        s.wait_for("go on? [y/N · ? keys]");
        s.answer("Y");
        // Stage 2 only reads, so it starts on its own, but its confirm still asks.
        s.wait_for("really?");
        assert!(marker(dir.path(), "marked-one").exists(), "{mode:?}");
        s.answer("n");
        assert_eq!(s.wait(), 1, "{mode:?}: {}", s.text());
        assert!(!s.text().contains("$ echo two-ran"), "{}", s.text());
    }
}

#[test]
fn upper_y_never_skips_a_stage_made_mutating_by_a_template() {
    for mode in MODES {
        for from in [&[][..], &["--from", "change"][..]] {
            let dir = setup(
                concat!(
                    "gates mutating\n",
                    "use \"./lib.korin\"\n",
                    "preflight\n  read echo pre-ran\n",
                    "stage \"look\"\n  read echo looked\n",
                    "stage \"change\"\n  lib.touch(change)\n",
                ),
                &[("mark", "touch \"$PWD/marked-$1\"")],
            );
            std::fs::write(
                dir.path().join("lib.korin"),
                "define touch(name)\n  mutate mark {name}\n",
            )
            .unwrap();
            let mut s = start(dir.path(), &run_args(mode, from));
            s.wait_for("↵ continue · ? keys");
            s.answer("Y");
            s.wait_for("Run stage 2?");
            assert!(
                !marker(dir.path(), "marked-change").exists(),
                "{mode:?} {from:?}"
            );
            s.answer("y");
            assert_eq!(s.wait(), 0, "{mode:?} {from:?}: {}", s.text());
            assert!(marker(dir.path(), "marked-change").exists());
        }
    }
}

#[test]
fn after_upper_y_backing_out_of_a_skip_returns_to_the_gate() {
    for mode in MODES {
        let dir = skip_setup(concat!(
            "gates mutating\n",
            "preflight\n  read true\n",
            "stage \"make\"\n  mutate make-id\n    capture id = text\n",
            "stage \"use\"\n  read use {id}\n",
        ));
        let raw = mode.is_empty();
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("↵ continue · ? keys");
        s.answer("Y");
        s.wait_for("Run stage 1?");
        if raw {
            key(&mut s, "s");
        } else {
            s.answer("s");
        }
        s.wait_for("also skips:");
        s.wait_for("Esc back");
        if raw {
            key(&mut s, "\x1b");
        } else {
            s.answer("");
        }
        s.wait_for_nth("Run stage 1?", 2);
        assert!(!s.text().contains("$ make-id"), "{mode:?}: {}", s.text());
        s.answer("y");
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
        assert!(s.text().contains("using id-7"), "{}", s.text());
    }
}

#[test]
fn after_upper_y_a_failing_stage_still_offers_retry() {
    for mode in MODES {
        let dir = setup(
            &format!("gates mutating\npreflight\n  read true\n{RETRY_WIZARD}"),
            &[
                ("mark-first", "echo x >> \"$PWD/first.log\""),
                (
                    "flaky",
                    "if [ -f \"$PWD/flag\" ]; then echo ok; else touch \"$PWD/flag\"; echo bad; exit 3; fi",
                ),
            ],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("↵ continue · ? keys");
        s.answer("Y");
        s.wait_for("R retry stage");
        if mode.is_empty() {
            key(&mut s, "r");
        } else {
            s.answer("r");
        }
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
    }
}

#[test]
fn upper_y_in_a_guide_keeps_the_pauses_of_an_interactive_stage() {
    for mode in MODES {
        let dir = guide_setup(
            "stage \"one\"\n  read echo one-ran\nstage \"two\"\n  interactive fakeui\n",
            &[("fakeui", "touch \"$PWD/opened\"")],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("↵ continue · ? keys");
        s.answer("Y");
        // Stage 2 hands the terminal over, so it is mutating and still pauses.
        s.wait_for_nth("↵ continue", 2);
        s.answer("");
        s.wait_for("↵ open · Ctrl-C cancel");
        // The handoff pause takes no Y.
        if mode.is_empty() {
            key(&mut s, "Y");
            std::thread::sleep(Duration::from_millis(300));
            assert!(!marker(dir.path(), "opened").exists(), "Y opened it");
            s.send("\r");
        } else {
            s.answer("");
        }
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
        assert!(marker(dir.path(), "opened").exists());
    }
}

// ---- gate lines ----

#[test]
fn a_gate_line_asks_its_own_question_and_follows_the_values_view() {
    let dir = setup(
        "param name = \"world\"\nstage \"a\"\n  gate \"Greet {name}?\"\n  mutate greet {name}\n",
        &[("greet", "echo \"hello $1\"")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Greet world? [y/N");
    assert!(!s.text().contains("Run stage 1?"), "{}", s.text());
    key(&mut s, "v");
    s.wait_for("number to change");
    s.send("1\r");
    s.wait_for("r replace · Enter keep");
    key(&mut s, "r");
    s.wait_for_nth("? name:", 2);
    s.send("mars\r");
    s.wait_for_nth("number to change", 2);
    s.send("\r");
    // The question and the preview both show the new value before the answer.
    s.wait_for("Greet mars? [y/N");
    let text = s.text();
    let redrawn = &text[text.rfind("number to change").unwrap()..];
    assert!(redrawn.contains("greet mars"), "{redrawn}");
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("hello mars"), "{}", s.text());
}

#[test]
fn a_gate_line_stays_one_line_whatever_it_holds() {
    for mode in MODES {
        let dir = setup(
            "stage \"a\"\n  gate \"first\\nsecond\\tthird?\"\n  mutate true\n",
            &[],
        );
        let mut s = start(dir.path(), &run_args(mode, &[]));
        s.wait_for("first\\nsecond\\tthird? [y/N");
        s.answer("y");
        assert_eq!(s.wait(), 0, "{mode:?}: {}", s.text());
    }
}

#[test]
fn a_gate_line_shortens_a_path_in_the_compact_view() {
    let dir = setup("", &[]);
    let wizard = format!(
        "korin 1\ntitle \"t\"\nstage \"a\"\n  gate \"Write {}/out?\"\n  mutate true\n",
        dir.path().canonicalize().unwrap().display()
    );
    std::fs::write(dir.path().join("w.korin"), wizard).unwrap();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("/out? [y/N");
    let text = s.text();
    assert!(text.contains("Write <pwd>/out? [y/N"), "{text}");
    assert!(!text.contains("\\xe0"), "{text}");
    key(&mut s, "y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn skipping_the_stage_a_gate_line_reads_from_skips_its_stage_too() {
    let dir = skip_setup(concat!(
        "stage \"make\"\n  read make-id\n    capture id = text\n",
        "stage \"use\"\n  gate \"Use {id}?\"\n  mutate mark used\n",
    ));
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    key(&mut s, "s");
    s.wait_for("also skips:");
    assert!(
        s.text().contains("stage 2 \"use\"  reads `id`"),
        "{}",
        s.text()
    );
    s.wait_for("a skip all");
    key(&mut s, "a");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(!marker(dir.path(), "marked-used").exists());
}

// ---- env files ----

#[test]
fn a_retry_stage_fails_at_once_on_an_env_file_that_is_not_a_regular_file() {
    let dir = setup(
        concat!(
            "stage \"a\"\n  retry\n  env file \"s.env\"\n",
            "  assert env.KORIN_T_X == \"1\" else \"X is not 1\"\n",
            "  mutate true\n",
        ),
        &[],
    );
    let fifo = dir.path().join("s.env");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("R retry stage");
    assert!(
        s.text()
            .contains("env file s.env is not a regular file (stage 1)"),
        "{}",
        s.text()
    );
    // A directory in its place fails the retry at once too.
    std::fs::remove_file(&fifo).unwrap();
    std::fs::create_dir(&fifo).unwrap();
    key(&mut s, "r");
    s.wait_for_nth("R retry stage", 2);
    std::fs::remove_dir(&fifo).unwrap();
    std::fs::write(&fifo, "KORIN_T_X=1\n").unwrap();
    key(&mut s, "r");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn the_env_files_line_is_redacted() {
    let dir = setup(
        "param token secret\nenv file \"tok-4815162342.env\"\nstage \"a\"\n  assert env.KORIN_T_X == \"\" else \"X\"\n  mutate true\n",
        &[],
    );
    std::fs::write(dir.path().join("tok-4815162342.env"), "").unwrap();
    let env = vec![("KORIN_SECRET_TOKEN", PathBuf::from(TOKEN))];
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &env);
    s.wait_for("Run stage 1?");
    let text = s.text();
    assert!(text.contains("env files: \"«secret:token».env\""), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_retry_reads_an_env_file_fixed_after_the_failure() {
    let dir = setup(
        concat!(
            "env file \"h.env\"\n",
            "stage \"a\"\n  retry\n  env file \"s.env\"\n",
            "  assert env.KORIN_T_X == \"1\" else \"X is not 1\"\n",
            "  mutate true\n",
        ),
        &[],
    );
    std::fs::write(dir.path().join("h.env"), "KORIN_T_X=0\n").unwrap();
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    assert!(
        s.text().contains("env files: \"s.env\", \"h.env\""),
        "{}",
        s.text()
    );
    s.answer("y");
    s.wait_for("R retry stage");
    assert!(
        s.text().contains("env file s.env does not exist (stage 1)"),
        "{}",
        s.text()
    );
    std::fs::write(dir.path().join("s.env"), "KORIN_T_X=1\n").unwrap();
    key(&mut s, "r");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

// ---- step ids ----

#[test]
fn ids_stay_on_wrapped_commands_and_asserts_at_a_gate_and_a_confirm() {
    let word = "w".repeat(50);
    let message =
        "this message is long enough that it cannot fit on one row of the preview ".repeat(3);
    let dir = setup(
        &format!(
            concat!(
                "param a = \"{word}\"\n",
                "preflight\n  read echo pre\n",
                "stage \"s\"\n",
                "  read echo {{a}} {{a}} {{a}} --one x --two y --three z\n",
                "  assert a != \"\" else \"{message}\"\n",
                "  confirm \"go on?\"\n",
                "  read echo {{a}} {{a}} {{a}} --one x --two y --three z\n",
                "  assert a != \"\" else \"{message}\"\n",
            ),
            word = word,
            message = message.trim_end(),
        ),
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run the preflight?");
    assert!(
        screen(&s).lines().any(|l| l.trim_end().ends_with("  p.1")),
        "{}",
        screen(&s)
    );
    s.answer("y");
    s.wait_for("Run stage 1?");
    let gate = screen(&s);
    for id in ["1.1", "1.2", "1.4", "1.5"] {
        assert!(
            gate.lines()
                .any(|l| l.trim_end().ends_with(&format!("  {id}"))),
            "{id}: {gate}"
        );
    }
    // The command broke at its flags, and the message took more than one row.
    assert!(gate.contains(" \\"), "{gate}");
    assert!(
        !gate.lines().any(|l| l.contains(message.trim_end())),
        "{gate}"
    );
    // No id sits on a row of its own.
    assert!(
        !gate
            .lines()
            .any(|l| matches!(l.trim(), "1.1" | "1.2" | "1.4" | "1.5")),
        "{gate}"
    );
    s.answer("y");
    s.wait_for("go on? [y/N");
    let confirm = screen(&s);
    let next = &confirm[confirm.rfind("next:").expect(&confirm)..];
    for id in ["1.4", "1.5"] {
        assert!(
            next.lines()
                .any(|l| l.trim_end().ends_with(&format!("  {id}"))),
            "{id}: {next}"
        );
    }
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

/// Runs `korin trust` on the test's wizard, with the test's own store.
fn trust_wizard(dir: &Path) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_korin"))
        .args(["trust", "w.korin"])
        .current_dir(dir)
        .env("KORIN_CONFIG", "/nonexistent/korin/config.kdl")
        .env("KORIN_STATE", dir.join("state"))
        .env(
            "PATH",
            format!(
                "{}:{}",
                dir.join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_trusted_wizard_opens_its_gates_but_still_asks_a_confirm() {
    let dir = setup(
        "stage \"a\"\n  mutate touchit\n  confirm \"go on?\"\n  mutate touchit\n",
        &[("touchit", "echo touched")],
    );
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("trusted — gates off");
    s.wait_for("go on?");
    assert!(!s.text().contains("Run stage 1?"), "{}", s.text());
    assert!(s.text().contains("approved (trusted)"), "{}", s.text());
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let events = events(dir.path());
    assert!(events.contains(r#""reason":"trusted""#), "{events}");
}

#[test]
fn a_script_changed_during_a_trusted_run_gates_its_stage() {
    let dir = setup(
        "stage \"a\"\n  mutate edit-it\nstage \"b\"\n  script mutate ./go.sh\n",
        &[("edit-it", "echo 'echo changed' >> \"$PWD/go.sh\"")],
    );
    let go = dir.path().join("go.sh");
    std::fs::write(&go, "#!/bin/sh\necho go\n").unwrap();
    std::fs::set_permissions(&go, std::fs::Permissions::from_mode(0o755)).unwrap();
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 2?");
    assert!(
        s.text().contains("changed since `korin trust`"),
        "{}",
        s.text()
    );
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
}

#[test]
fn an_unreadable_script_at_stage_start_gates_its_stage() {
    // Stage 1 takes away read access to stage 2's script, which keeps its exec bits.
    let dir = setup(
        "stage \"a\"\n  mutate lock-it\nstage \"b\"\n  mutate touchit\n  script mutate ./go.sh\n",
        &[
            ("lock-it", "chmod 311 \"$PWD/go.sh\""),
            ("touchit", "touch \"$PWD/touched\""),
        ],
    );
    let go = dir.path().join("go.sh");
    std::fs::write(&go, "#!/bin/sh\necho go\n").unwrap();
    std::fs::set_permissions(&go, std::fs::Permissions::from_mode(0o755)).unwrap();
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 2?");
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
    // The mutation before the script never ran: the stage stopped at its gate.
    assert!(!dir.path().join("touched").exists());
    std::fs::set_permissions(&go, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn gates_flag_and_all_reads_still_gate_a_mutation() {
    let dir = setup(
        "stage \"a\"\n  read true\nstage \"b\"\n  mutate touchit\n",
        &[("touchit", "echo touched")],
    );
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin", "--gates"]);
    s.wait_for("Run stage 1?");
    assert!(!s.text().contains("trusted"), "{}", s.text());
    s.answer("Y");
    s.wait_for("Run stage 2?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let events = events(dir.path());
    assert!(!events.contains("trusted"), "{events}");
}

#[test]
fn yes_in_a_terminal_is_refused_even_when_trusted() {
    let dir = setup("unattended allowed\nstage \"a\"\n  read true\n", &[]);
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin", "--yes"]);
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(
        s.text().contains("`--yes` is for runs without a terminal"),
        "{}",
        s.text()
    );
}

#[test]
fn a_trusted_guide_still_pauses_before_an_interactive_step() {
    let dir = setup(
        "mode guide\nstage \"a\"\n  read true\nstage \"b\"\n  interactive fakeui\n",
        &[("fakeui", "echo ui")],
    );
    trust_wizard(dir.path());
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ open");
    assert!(s.text().contains("continued (trusted)"), "{}", s.text());
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

fn report_of(dir: &Path) -> String {
    let runs = dir.join(".korin/runs");
    let run = std::fs::read_dir(runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::read_to_string(run.join("report.md")).unwrap()
}

const CHECKS: &str = concat!(
    "stage \"qa\"\n",
    "  check \"first\"\n",
    "    look \"the page\"\n",
    "  check \"second\"\n",
    "  check \"third\"\n",
);

/// Fails the check on screen with an empty note.
fn fail_check(s: &mut Session) {
    key(s, "x");
    s.wait_for("note (Enter for none):");
    s.answer("");
}

#[test]
fn checks_take_pass_fail_with_a_note_and_skip_then_b_marks_one_again() {
    let dir = setup(CHECKS, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first [p pass · x fail · - skip · n note");
    assert!(s.text().contains("the page"), "{}", s.text());
    key(&mut s, "p");
    s.wait_for("Check 1.2: second");
    key(&mut s, "x");
    s.wait_for("note (Enter for none):");
    s.answer("it hangs");
    s.wait_for("Check 1.3: third");
    key(&mut s, "-");
    s.wait_for("checks: 1 pass · 1 fail · 1 skip");
    s.wait_for("finish · ? keys");
    key(&mut s, "b");
    s.wait_for("number to mark again");
    s.answer("2");
    s.wait_for("1.2: p pass");
    key(&mut s, "p");
    s.wait_for_nth("finish · ? keys", 2);
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let text = s.text();
    assert!(
        text.contains("✗ check 1.2 fail: second — it hangs"),
        "{text}"
    );
    assert!(text.contains("↺ check 1.2 fail → pass"), "{text}");
    assert!(text.contains("checks: 2 pass · 1 skip"), "{text}");
    let report = report_of(dir.path());
    assert!(report.contains("## Checks"), "{report}");
    assert!(
        report.contains("| 1.2 | second | pass | it hangs |"),
        "{report}"
    );
    assert!(report.contains("| 1.3 | third | skip |  |"), "{report}");
    assert!(events(dir.path()).contains("check_remark"));
}

#[test]
fn a_failed_check_exits_3_and_neither_trust_nor_y_answers_one() {
    let dir = setup(
        "param token secret\nstage \"qa\"\n  read true\n  check \"first\"\n",
        &[],
    );
    trust_wizard(dir.path());
    let mut s = start_with_env(
        dir.path(),
        &["run", "w.korin"],
        &[("KORIN_SECRET_TOKEN", PathBuf::from("S3|CRET"))],
    );
    s.wait_for("Check 1.2: first");
    assert!(s.text().contains("approved (trusted)"), "{}", s.text());
    // `Y` is not an answer at a check.
    key(&mut s, "Y");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!s.text().contains("check 1.2 pass"), "{}", s.text());
    key(&mut s, "x");
    s.wait_for("note (Enter for none):");
    s.answer("saw S3|CRET | twice");
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 3, "{}", s.text());
    let text = s.text();
    assert!(
        text.contains("✗ t completed, with failed checks · exit 3 · "),
        "{text}"
    );
    assert!(text.contains("report: "), "{text}");
    // The terminal shows the note as typed, but the run log line is redacted.
    assert!(text.contains("— saw «secret:token» | twice"), "{text}");
    let report = report_of(dir.path());
    assert!(
        !report.contains("S3|CRET") && !report.contains("S3\\|CRET"),
        "{report}"
    );
    assert!(report.contains("| fail |"), "{report}");
    assert!(report.contains("\\| twice"), "{report}");
    assert!(!events(dir.path()).contains("S3|CRET"));
}

#[test]
fn a_check_left_unmarked_is_not_reached() {
    let dir = setup(CHECKS, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    key(&mut s, "\x03");
    assert_eq!(s.wait(), 130, "{}", s.text());
    let report = report_of(dir.path());
    assert!(report.contains("| 1.1 | first | not reached |"), "{report}");
    assert!(report.contains("| 1.3 | third | not reached |"), "{report}");

    // `s` at a check skips the rest of the stage; the check stays unmarked.
    let dir = setup(CHECKS, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    key(&mut s, "p");
    s.wait_for("Check 1.2: second");
    key(&mut s, "s");
    s.wait_for("the rest of stage 1 was skipped");
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    // A skipped rest brings back the stage list, marked.
    let screen = s.screen();
    assert!(screen.contains(" ✓ 1/1 qa  0s · rest skipped"), "{screen}");
    let report = report_of(dir.path());
    assert!(
        report.contains("| 1.2 | second | not reached |"),
        "{report}"
    );
}

#[test]
fn each_occurrence_of_a_check_keeps_its_own_mark() {
    let dir = setup(
        "stage \"qa\"\n  each n in [\"a\", \"b\"]\n    check \"item {n}\"\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1.1[0]: item a");
    key(&mut s, "p");
    s.wait_for("Check 1.1.1[1]: item b");
    fail_check(&mut s);
    s.wait_for("finish · ? keys");
    key(&mut s, "b");
    s.wait_for("number to mark again");
    s.answer("1");
    s.wait_for("1.1.1[0]: p pass");
    key(&mut s, "-");
    s.wait_for_nth("finish · ? keys", 2);
    s.answer("");
    assert_eq!(s.wait(), 3, "{}", s.text());
    assert!(s.text().contains("checks: 1 fail · 1 skip"), "{}", s.text());
    let report = report_of(dir.path());
    assert!(report.contains("| 1.1.1[0] | item a | skip |"), "{report}");
    assert!(report.contains("| 1.1.1[1] | item b | fail |"), "{report}");
}

/// A stage whose command fails once, then passes, after a check.
const RETRY_CHECK: &str = "stage \"qa\"\n  retry\n  check \"first\"\n  read flaky\n";
const FLAKY: (&str, &str) = (
    "flaky",
    "test -f \"$PWD/ran\" || { touch \"$PWD/ran\"; exit 1; }",
);

#[test]
fn a_retry_from_the_failed_step_keeps_the_earlier_mark() {
    let dir = setup(RETRY_CHECK, &[FLAKY]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    fail_check(&mut s);
    s.wait_for("r retry from 1.2");
    key(&mut s, "r");
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 3, "{}", s.text());
    assert!(report_of(dir.path()).contains("| 1.1 | first | fail |"));

    // `R` replays the whole stage, so the check asks again and its new mark counts.
    let dir = setup(RETRY_CHECK, &[FLAKY]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    fail_check(&mut s);
    s.wait_for("r retry from 1.2");
    key(&mut s, "R");
    s.wait_for_nth("Check 1.1: first", 2);
    key(&mut s, "p");
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(report_of(dir.path()).contains("| 1.1 | first | pass |"));
}

#[test]
fn a_failure_after_a_failed_check_exits_1_with_the_table_written() {
    let dir = setup("stage \"qa\"\n  check \"first\"\n  read false\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    fail_check(&mut s);
    assert_eq!(s.wait(), 1, "{}", s.text());
    assert!(report_of(dir.path()).contains("| 1.1 | first | fail |"));
}

#[test]
fn skip_ends_after_a_failed_check_exits_3() {
    let dir = setup(
        "stage \"qa\"\n  check \"first\"\nstage \"after\"\n  skip ends\n  read true\n",
        &[],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    fail_check(&mut s);
    s.wait_for("Run stage 2?");
    key(&mut s, "s");
    s.wait_for("End now?");
    s.answer("y");
    assert_eq!(s.wait(), 3, "{}", s.text());
    assert!(s.text().contains("✗ t ended"), "{}", s.text());
}

#[test]
fn the_skip_dialog_from_a_check_can_be_cancelled_or_take_dependents() {
    let wizard = concat!(
        "stage \"qa\"\n",
        "  check \"first\"\n",
        "  read echo hi\n",
        "    capture said = text\n",
        "stage \"after\"\n",
        "  read echo {said}\n",
    );
    // Cancelling the dialog returns to the check, which still waits for its mark.
    let dir = setup(wizard, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    key(&mut s, "s");
    s.wait_for("also skips:");
    s.answer("");
    s.wait_for_nth("Check 1.1: first", 2);
    key(&mut s, "p");
    s.wait_for("Run stage 2?");
    s.answer("y");
    s.wait_for("finish · ? keys");
    s.answer("");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(report_of(dir.path()).contains("| 1.1 | first | pass |"));

    // Accepting it skips the stage that reads the value too; the check is not reached.
    let dir = setup(wizard, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first");
    key(&mut s, "s");
    s.wait_for("a skip all");
    key(&mut s, "a");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(report_of(dir.path()).contains("| 1.1 | first | not reached |"));
    assert!(!s.text().contains("$ echo hi"), "{}", s.text());
}

/// A trusted wizard whose stages run a script and an executable by path, as written in `w.korin`.
fn path_executables_setup(stage_1: &str) -> tempfile::TempDir {
    let dir = setup(
        &format!("{stage_1}stage \"b\"\n  script mutate ./go.sh\n  mutate ./tool.sh\n"),
        &[("edit-tool", "echo 'echo changed' >> \"$PWD/tool.sh\"")],
    );
    for name in ["go.sh", "tool.sh"] {
        let file = dir.path().join(name);
        std::fs::write(&file, "#!/bin/sh\necho ran\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    trust_wizard(dir.path());
    dir
}

#[test]
fn a_trusted_stage_with_executables_by_path_opens_by_itself() {
    let dir = path_executables_setup("stage \"a\"\n  read true\n");
    let mut s = start(dir.path(), &["run", "w.korin"]);
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert_eq!(s.text().matches("(trusted)").count(), 2, "{}", s.text());
    assert!(!s.text().contains("Run stage"), "{}", s.text());
}

#[test]
fn an_executable_by_path_changed_during_a_trusted_run_gates_its_stage() {
    let dir = path_executables_setup("stage \"a\"\n  mutate edit-tool\n");
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 2?");
    assert!(
        s.text().contains("tool.sh changed since `korin trust`"),
        "{}",
        s.text()
    );
    s.answer("n");
    assert_eq!(s.wait(), 1, "{}", s.text());
}

/// The env that lets commands take their real time.
fn real_time() -> Vec<(&'static str, PathBuf)> {
    vec![("KORIN_TEST_ELAPSED", PathBuf::new())]
}

/// The screen with each gap of three or more spaces inside a row written as ` | `, so a
/// `$` line's status at the right edge reads as `$ bad | exit 22`.
fn squeeze(screen: &str) -> String {
    static GAP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let gap = GAP.get_or_init(|| regex::Regex::new(r"(\S) {3,}(\S)").unwrap());
    screen
        .lines()
        .map(|line| gap.replace_all(line, "$1 | $2").into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a terminal of this size shows once every byte so far is drawn.
fn viewport(s: &Session, rows: u16, cols: u16) -> String {
    let mut parser = vt100::Parser::new(
        std::num::NonZero::new(rows).unwrap(),
        std::num::NonZero::new(cols).unwrap(),
        0,
    );
    parser.process(&s.bytes());
    parser.screen().contents()
}

#[test]
fn a_silent_command_still_advances_both_clocks() {
    let dir = setup("stage \"a\"\n  read sleep 3\n", &[]);
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &real_time());
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("$ sleep 3");
    s.wait_for("  0:01");
    // The `$` head shows the command's time once it passes a second.
    let shown = viewport(&s, 40, 200);
    let head = shown.lines().find(|l| l.contains("$ sleep 3")).unwrap();
    assert!(head.trim_end().ends_with('s'), "{shown}");
    s.wait_for("  0:02");
    let shown = viewport(&s, 40, 200);
    assert!(shown.contains("▶ 1/1 a · step 1 of 1"), "{shown}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_guide_shows_no_next_step() {
    let dir = guide_setup(
        "stage \"one\"\n  read slow\n  read echo later\n",
        &[("slow", "echo started; sleep 1")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("↵ continue");
    std::thread::sleep(Duration::from_millis(400));
    s.send("\r");
    s.wait_for("started");
    let text = strip_ansi(&s.raw());
    assert!(text.contains("▶ 1/1 one · step 1 of 2"), "{text:?}");
    assert!(!text.contains("next:"), "{text:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_short_terminal_keeps_the_head_and_the_newest_output() {
    let dir = setup(
        "stage \"a\"\n  read noisy\n",
        &[(
            "noisy",
            "for i in 1 2 3 4 5 6 7 8 9; do echo line-$i; done; sleep 2",
        )],
    );
    let mut s = start_sized(dir.path(), &["run", "w.korin"], &[], 8, 80);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("line-9");
    std::thread::sleep(Duration::from_millis(300));
    let shown = viewport(&s, 8, 80);
    assert!(shown.contains("$ noisy"), "{shown}");
    assert!(shown.contains("line-9"), "{shown}");
    assert!(!shown.contains("line-1\n"), "{shown}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn redraws_at_a_gate_never_erase_the_run_log_above_them() {
    let dir = setup(
        concat!(
            "param name = \"world\"\n",
            "stage \"one\"\n  read echo SENTINEL-ROW\n",
            "stage \"two\"\n  read greet {name} with a long tail of words that wraps the prompt box at eighty columns\n",
        ),
        &[("greet", "echo \"hello $1\"")],
    );
    let mut s = start_sized(dir.path(), &["run", "w.korin"], &[], 24, 80);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Run stage 2?");
    let sentinel = |s: &Session| viewport(s, 24, 80).contains("SENTINEL-ROW");
    assert!(sentinel(&s), "{}", viewport(&s, 24, 80));
    // `?` redraws the box with every key.
    key(&mut s, "?");
    s.wait_for("f full · l legend]");
    std::thread::sleep(Duration::from_millis(200));
    assert!(sentinel(&s), "{}", viewport(&s, 24, 80));
    // The view toggle redraws the preview and the box.
    key(&mut s, "f");
    s.wait_for("f compact]");
    std::thread::sleep(Duration::from_millis(200));
    assert!(sentinel(&s), "{}", viewport(&s, 24, 80));
    // A dialog opens over the pane and closes again.
    key(&mut s, "v");
    s.wait_for("number to change");
    s.send("\r");
    s.wait_for_nth("Run stage 2?", 2);
    std::thread::sleep(Duration::from_millis(200));
    assert!(sentinel(&s), "{}", viewport(&s, 24, 80));
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(sentinel(&s), "{}", viewport(&s, 24, 80));
}

#[test]
fn the_last_step_shows_no_next_step_even_with_captures_under_it() {
    let dir = setup(
        "stage \"a\"\n  read echo first\n  read slow\n    capture out = text\n",
        &[("slow", "echo started; sleep 1")],
    );
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("started");
    let text = strip_ansi(&s.raw());
    assert!(text.contains("step 1 of 2 · next: slow"), "{text:?}");
    let last = &text[text.rfind("step 2 of 2").unwrap()..];
    let line = last.lines().next().unwrap();
    assert!(!line.contains("next:"), "{line:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

#[test]
fn a_slow_command_shows_its_time_and_ending_at_the_right_edge() {
    let dir = setup(
        "stage \"a\"\n  read slow-ok\n  read slow-bad\n",
        &[
            ("slow-ok", "echo done; sleep 1.2"),
            ("slow-bad", "echo broken; sleep 1.2; exit 22"),
        ],
    );
    let mut s = start_sized(dir.path(), &["run", "w.korin"], &real_time(), 40, 80);
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 1, "{}", s.text());
    let screen = s.screen();
    let ok = screen.lines().find(|l| l.contains("$ slow-ok")).unwrap();
    assert_eq!(ok.chars().count(), 79, "{screen}");
    assert!(ok.ends_with('s') && !ok.contains("exit"), "{screen}");
    let bad = screen.lines().find(|l| l.contains("$ slow-bad")).unwrap();
    assert_eq!(bad.chars().count(), 79, "{screen}");
    assert!(
        regex::Regex::new(r"exit 22 · 1\.\ds$")
            .unwrap()
            .is_match(bad),
        "{screen}"
    );
}

#[test]
fn a_slow_interactive_command_says_its_time_on_its_own_line() {
    let dir = setup(
        "stage \"a\"\n  interactive slowui\n",
        &[("slowui", "echo IN-PROGRAM; sleep 1.2")],
    );
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &real_time());
    s.wait_for("Run stage 1?");
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    let screen = s.screen();
    assert!(
        regex::Regex::new(r"\n *· 1\.\ds\n")
            .unwrap()
            .is_match(&screen),
        "{screen}"
    );
}

#[test]
fn question_mark_shows_every_key_and_hides_them_again() {
    let dir = setup("stage \"a\"\n  read echo ran\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1? [y/N · ? keys]");
    key(&mut s, "?");
    s.wait_for("Run stage 1? [y/N · Y all reads · s skip · v values · f full · l legend]");
    key(&mut s, "?");
    s.wait_for_nth("Run stage 1? [y/N · ? keys]", 2);
    s.answer("y");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("$ echo ran"), "{}", s.text());
}

#[test]
fn a_question_mark_line_asks_again_and_never_counts_as_no() {
    let dir = setup("stage \"a\"\n  read echo ran\n", &[]);
    let mut s = start(dir.path(), &["run", "w.korin", "--require-enter"]);
    s.wait_for("Run stage 1? [y/N · ? keys]");
    std::thread::sleep(Duration::from_millis(400));
    s.send("?\r");
    s.wait_for("Run stage 1? [y/N · Y all reads · s skip · v values · f full · l legend]");
    std::thread::sleep(Duration::from_millis(400));
    assert!(!s.text().contains("ran\n"), "{}", s.text());
    s.send("y\r");
    assert_eq!(s.wait(), 0, "{}", s.text());
    assert!(s.text().contains("$ echo ran"), "{}", s.text());
}

#[test]
fn a_check_shows_its_answers_and_question_mark() {
    let dir = setup(CHECKS, &[]);
    let mut s = start(dir.path(), &["run", "w.korin"]);
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("Check 1.1: first [p pass · x fail · - skip · n note · ? keys]");
    key(&mut s, "\x03");
    let _ = s.wait();
}

#[test]
fn a_clock_tick_redraws_in_place_in_one_synchronized_frame() {
    let dir = setup("stage \"a\"\n  read sleep 3\n", &[]);
    let mut s = start_with_env(dir.path(), &["run", "w.korin"], &real_time());
    s.wait_for("Run stage 1?");
    s.answer("y");
    s.wait_for("  0:01");
    let from = s.raw().len();
    s.wait_for("  0:02");
    let tick = s.raw()[from..].to_string();
    // The frame goes out whole, with the cursor hidden while it draws.
    assert!(tick.contains("\x1b[?2026h\x1b[?25l"), "{tick:?}");
    assert!(tick.contains("\x1b[?25h\x1b[?2026l"), "{tick:?}");
    // It writes over the old rows: no erase comes before the new text.
    let blank_first = regex::Regex::new(r"\x1b\[\d+A\x1b\[J").unwrap();
    assert!(!blank_first.is_match(&tick), "{tick:?}");
    assert_eq!(s.wait(), 0, "{}", s.text());
}

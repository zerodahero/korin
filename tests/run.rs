//! Runner integration tests. They run the real `korin` binary without a terminal, so each
//! wizard declares `unattended allowed` and passes `--yes` unless the test is about refusal.

// Each emptiness assert carries a message that prints the offending items.
#![allow(clippy::assert_is_empty)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Env {
    dir: tempfile::TempDir,
    tmp: tempfile::TempDir,
}

struct Output {
    code: i32,
    text: String,
    elapsed: Duration,
}

const SECRET: &str = "S3CRET-VALUE-9f2c";

impl Env {
    fn new() -> Self {
        let env = Self {
            dir: tempfile::tempdir().unwrap(),
            tmp: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(env.path("bin")).unwrap();
        std::fs::create_dir_all(env.path("aws")).unwrap();
        let fake = std::fs::read_to_string("tests/fixtures/fake-aws").unwrap();
        env.script("bin/aws", &fake);
        env
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn script(&self, rel: &str, text: &str) {
        self.write(rel, text);
        std::fs::set_permissions(self.path(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Adds a fake-aws response for `argv`, for call number `n` (or every call when `None`).
    fn aws(&self, argv: &str, n: Option<u32>, stdout: &str, stderr: &str, exit: i32) {
        let index = std::fs::read_dir(self.path("aws/responses")).map_or(0, Iterator::count);
        let name = format!("aws/responses/{index:03}");
        self.write(&format!("{name}/argv"), argv);
        if let Some(n) = n {
            self.write(&format!("{name}/call"), &n.to_string());
        }
        self.write(&format!("{name}/stdout"), stdout);
        self.write(&format!("{name}/stderr"), stderr);
        self.write(&format!("{name}/exit"), &exit.to_string());
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.path("aws/calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn wizard(&self, body: &str) {
        self.write(
            "w.korin",
            &format!("korin 1\ntitle \"t\"\nunattended allowed\n{body}"),
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_korin"));
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap()
        );
        cmd.args(args)
            .current_dir(self.dir.path())
            .env("PATH", path)
            .env("TMPDIR", self.tmp.path())
            .env("FAKE_AWS_DIR", self.path("aws"))
            // The developer's own config must never change a result.
            .env("KORIN_CONFIG", "/nonexistent/korin/config.kdl")
            // Nor the developer's own trust store.
            .env("KORIN_STATE", self.path("state"))
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        let start = Instant::now();
        let out = self.command(args).output().unwrap();
        Output {
            code: out.status.code().unwrap_or(-1),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            elapsed: start.elapsed(),
        }
    }

    fn run_yes_env(&self, extra: &[&str], env: &[(&str, &str)]) -> Output {
        let mut args = vec!["run", "w.korin", "--yes", "--kill-grace", "1"];
        args.extend_from_slice(extra);
        let mut cmd = self.command(&args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let start = Instant::now();
        let out = cmd.output().unwrap();
        Output {
            code: out.status.code().unwrap_or(-1),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            elapsed: start.elapsed(),
        }
    }

    fn run_yes(&self, extra: &[&str]) -> Output {
        let mut args = vec!["run", "w.korin", "--yes", "--kill-grace", "1"];
        args.extend_from_slice(extra);
        self.run(&args)
    }

    fn run_dir(&self) -> PathBuf {
        let runs = self.path(".korin/runs");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(runs)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        dirs.sort();
        dirs.pop().unwrap()
    }

    fn events(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.run_dir().join("events.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn events_of(&self, kind: &str) -> Vec<serde_json::Value> {
        self.events()
            .into_iter()
            .filter(|e| e["kind"] == kind)
            .collect()
    }

    /// Every file under the run directories and the scratch root that contains `needle`,
    /// plus "terminal" if the captured output does.
    fn leaks(&self, needle: &str, output: &Output) -> Vec<String> {
        let mut hits = Vec::new();
        for root in [self.path(".korin"), self.tmp.path().to_path_buf()] {
            scan(&root, needle, &mut hits);
        }
        if output.text.contains(needle) {
            hits.push("terminal".into());
        }
        hits
    }

    fn scratch_dirs(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.tmp.path()).unwrap().flatten() {
            if entry.file_name().to_string_lossy().starts_with("korin-") {
                for inner in std::fs::read_dir(entry.path()).unwrap().flatten() {
                    out.push(inner.path());
                }
            }
        }
        out
    }
}

fn scan(dir: &Path, needle: &str, hits: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan(&path, needle, hits);
        } else if std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(needle)) {
            hits.push(path.display().to_string());
        }
    }
}

// ---- unattended ----

#[test]
fn a_bare_from_needs_a_terminal() {
    let env = Env::new();
    env.wizard("stage \"a\"\n  read true\nstage \"b\"\n  read true\n");
    let out = env.run(&["run", "w.korin", "--from"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("--from needs a stage without a terminal"),
        "{}",
        out.text
    );
    assert!(!env.path(".korin").exists());
    // A check in the human format needs one too, and JSON never picks.
    let out = env.run(&["check", "w.korin", "--from"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("--from needs a stage without a terminal"),
        "{}",
        out.text
    );
    let out = env.run(&["check", "w.korin", "--from", "--format", "json"]);
    assert_eq!(out.code, 2, "{}", out.text);
    // No file, and no .korin file in the stage's place.
    let out = env.run(&["run", "--from", "b"]);
    assert_eq!(out.code, 2, "{}", out.text);
    assert!(out.text.contains("missing wizard file"), "{}", out.text);
    let out = env.run(&["run", "w.korin", "--from="]);
    assert_eq!(out.code, 2, "{}", out.text);
}

#[test]
fn refuses_without_terminal_before_any_command() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.write(
        "w.korin",
        "korin 1\ntitle \"t\"\nstage \"a\"\n  read aws sts get-caller-identity\n",
    );
    let out = env.run(&["run", "w.korin"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("refusing to run without a terminal"),
        "{}",
        out.text
    );
    assert!(env.calls().is_empty());
    let out = env.run(&["run", "w.korin", "--yes"]);
    assert_eq!(out.code, 1);
    assert!(env.calls().is_empty());
}

#[test]
fn unattended_runs_with_yes_and_logs_auto_gates() {
    let env = Env::new();
    env.aws(
        "sts get-caller-identity",
        None,
        "{\"Account\":\"123456789012\"}",
        "",
        0,
    );
    env.wizard("stage \"a\"\n  read aws sts get-caller-identity\n    capture account = jq .Account\n  record \"account {account}\"\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(env.calls().len(), 1);
    assert_eq!(env.events_of("gate_auto").len(), 1);
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(report.contains("account 123456789012"), "{report}");
}

#[test]
fn missing_secret_stops_before_any_command() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.wizard(
        "param pw secret\nstage \"a\"\n  read aws sts get-caller-identity\n    env PW={pw}\n",
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("KORIN_SECRET_PW"), "{}", out.text);
    assert!(env.calls().is_empty());
    let out = env.run_yes(&["--param", "pw=nope-not-here"]);
    assert!(
        out.text.contains("cannot be passed on the command line"),
        "{}",
        out.text
    );
}

#[test]
fn secret_param_reaches_env_but_never_artifacts() {
    let env = Env::new();
    env.script("bin/show", "#!/bin/sh\necho \"pw is $PW\"\n");
    env.wizard("param pw secret\nstage \"a\"\n  read show\n    env PW={pw}\n");
    let out = env
        .command(&["run", "w.korin", "--yes"])
        .env("KORIN_SECRET_PW", SECRET)
        .output()
        .unwrap();
    let output = Output {
        code: out.status.code().unwrap(),
        text: String::from_utf8_lossy(&out.stdout).into_owned(),
        elapsed: Duration::ZERO,
    };
    assert_eq!(output.code, 0, "{}", output.text);
    assert!(output.text.contains("pw is «secret:pw»"), "{}", output.text);
    assert!(
        env.leaks(SECRET, &output).is_empty(),
        "{:?}",
        env.leaks(SECRET, &output)
    );
}

// ---- secrets ----

fn secret_tool(env: &Env, name: &str, body: &str) {
    env.script(&format!("bin/{name}"), &format!("#!/bin/sh\n{body}\n"));
}

#[test]
fn captured_secret_is_redacted_on_success_failure_and_later_stop() {
    let env = Env::new();
    secret_tool(
        &env,
        "issue",
        &format!("echo '{{\"token\":\"{SECRET}\",\"note\":\"has {SECRET}\"}}'"),
    );
    secret_tool(
        &env,
        "leak",
        &format!("echo 'later output {SECRET}'; exit 4"),
    );
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read issue\n",
        "    capture secret token = jq .token\n",
        "    capture note = jq .note\n",
        "  read leak\n",
        "    env T={token}\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
    assert!(out.text.contains("«secret:token»"), "{}", out.text);

    let env = Env::new();
    secret_tool(&env, "issue", &format!("echo '{{\"token\":\"{SECRET}\"}}'"));
    env.wizard("stage \"a\"\n  read issue\n    capture secret token = jq .token\n    capture other = jq .missing\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("yielded null"), "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn matched_expect_withholds_secret_output() {
    let env = Env::new();
    secret_tool(
        &env,
        "issue",
        &format!("echo 'out {SECRET}'; echo 'err {SECRET}' >&2; exit 2"),
    );
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read issue\n",
        "    expect denied = exit 2\n",
        "    capture secret token = jq .token\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("output withheld"), "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
    let stdout = std::fs::read_to_string(env.run_dir().join("out/0001-s1.1.stdout")).unwrap();
    assert!(stdout.starts_with("withheld:"), "{stdout}");
}

#[test]
fn absent_optional_secret_withholds_output() {
    let env = Env::new();
    secret_tool(&env, "issue", &format!("echo '{{\"other\":\"{SECRET}\"}}'"));
    env.wizard("stage \"a\"\n  read issue\n    capture secret token? = jq .token\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn secret_file_captures_never_persist() {
    for (body, code) in [
        (format!("printf '%s' '{SECRET}' > \"$KORIN_OUT/r\""), 0),
        (format!("printf 'not json {SECRET}' > \"$KORIN_OUT/r\""), 1),
        (String::from("true"), 1),
    ] {
        let env = Env::new();
        secret_tool(&env, "issue", &body);
        let mode = if code == 0 { "text" } else { "jq .x" };
        env.wizard(&format!(
            "stage \"a\"\n  read issue\n    capture secret t = file {{korin.out}}/r {mode}\n"
        ));
        let out = env.run_yes(&[]);
        assert_eq!(out.code, code, "{body}: {}", out.text);
        assert!(
            env.leaks(SECRET, &out).is_empty(),
            "{body}: {:?}",
            env.leaks(SECRET, &out)
        );
        assert!(
            env.scratch_dirs().is_empty(),
            "scratch left behind: {:?}",
            env.scratch_dirs()
        );
    }
}

const WITHHOLDING_STEP: &str = concat!(
    "  read issue\n",
    "    expect o = exit 2\n",
    "    capture secret tok = jq .token\n",
    "    capture report = file {korin.out}/r.json jq json . on o\n",
);

fn withholding_env() -> Env {
    let env = Env::new();
    secret_tool(
        &env,
        "issue",
        &format!(
            "echo '{{\"token\":\"{SECRET}\"}}' > \"$KORIN_OUT/r.json\"; echo 'raw {SECRET}'; exit 2"
        ),
    );
    env.script(
        "print-token.sh",
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/spawned\"\necho \"$1 $T\"\n",
    );
    env
}

#[test]
fn combined_case_withholds_file_copy_capture_event_and_note() {
    let env = withholding_env();
    env.wizard(&format!(
        "stage \"a\"\n{WITHHOLDING_STEP}  when o\n    note \"report: {{report}}\"\n"
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("report: «withheld:report»"),
        "{}",
        out.text
    );
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
    let capture = env
        .events_of("capture")
        .into_iter()
        .find(|e| e["name"] == "report")
        .unwrap();
    assert_eq!(capture["withheld"], true);
    assert!(capture.get("value").is_none());
    let copy = std::fs::read_to_string(env.run_dir().join("out/0001-s1.1/report")).unwrap();
    assert!(copy.starts_with("withheld:"), "{copy}");
}

#[test]
fn withheld_values_never_reach_a_command() {
    let variants = [
        "    script read ./print-token.sh {report}\n",
        "    script read ./print-token.sh x\n      env T={report}\n",
        "    m.consume({report})\n",
        "    each item in [\"{report}\"]\n      script read ./print-token.sh {item}\n",
    ];
    for variant in variants {
        let env = withholding_env();
        env.write(
            "lib/m.korin",
            "define consume(v)\n  script read ../print-token.sh {v}\n",
        );
        env.wizard(&format!(
            "use \"./lib/m.korin\"\nstage \"a\"\n{WITHHOLDING_STEP}stage \"b\"\n  when o\n{variant}"
        ));
        let check = env.run(&["check", "w.korin"]);
        let out = env.run_yes(&[]);
        assert_eq!(out.code, 1, "{variant}: {}", out.text);
        assert!(out.text.contains("is withheld"), "{variant}: {}", out.text);
        assert!(!env.path("spawned").exists(), "{variant}: the consumer ran");
        assert!(
            env.leaks(SECRET, &out).is_empty(),
            "{variant}: {:?}",
            env.leaks(SECRET, &out)
        );
        assert!(
            check.text.contains("may be withheld"),
            "{variant}: {}",
            check.text
        );
    }
}

#[test]
fn withheld_values_work_in_process() {
    let env = withholding_env();
    env.wizard(&format!(
        "stage \"a\"\n{WITHHOLDING_STEP}  when o and report == \"x\"\n    note \"never\"\n  when o\n    assert report != \"\" else \"empty\"\n    note \"in-process ok\"\n"
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let said: Vec<String> = env
        .events_of("say")
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(said, vec!["in-process ok".to_string()], "{}", out.text);
    assert!(env.leaks(SECRET, &out).is_empty());
}

// ---- cancellation and processes ----

#[test]
fn timeout_is_a_cancellation_that_expects_cannot_catch() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.script("bin/slow", "#!/bin/sh\nsleep 30\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read slow\n",
        "    expect t = signal TERM\n",
        "    expect e = exit != 0\n",
        "    timeout 1s\n",
        "  read aws sts get-caller-identity\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("timed out"), "{}", out.text);
    assert!(env.calls().is_empty(), "a later command ran");
    assert!(out.elapsed < Duration::from_secs(8), "{:?}", out.elapsed);
}

#[test]
fn ctrl_c_cancels_and_no_later_command_runs() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.script("bin/slow", "#!/bin/sh\nsleep 30\n");
    env.wizard("stage \"a\"\n  read slow\n    expect t = signal TERM\n  read aws sts get-caller-identity\n");
    let mut child = env
        .command(&["run", "w.korin", "--yes", "--kill-grace", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(child.id()).unwrap()),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let start = Instant::now();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(env.calls().is_empty());
}

fn pid_gone(path: &Path) -> bool {
    let pid: i32 = std::fs::read_to_string(path)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // A killed process can linger as a zombie until it is reaped; allow a moment for that.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

const STUBBORN: &str = r#"#!/bin/sh
trap '' TERM
( trap '' TERM; sleep 60 ) &
echo $! > "$PWD/gc.pid"
echo started
sleep 60
"#;

#[test]
fn descendant_ignoring_term_is_killed_within_grace() {
    // The grandchild holds stdout open and ignores TERM: first a timeout, then Ctrl-C.
    let env = Env::new();
    env.script("bin/stubborn", STUBBORN);
    // 3s, not 1s: under a full parallel test run the script can take over a second to start.
    env.wizard("stage \"a\"\n  read stubborn\n    timeout 3s\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    // timeout 3s + grace 1s + drain 2s, with slack.
    assert!(out.elapsed < Duration::from_secs(9), "{:?}", out.elapsed);
    assert!(
        pid_gone(&env.path("gc.pid")),
        "the grandchild survived a timeout"
    );

    let env = Env::new();
    env.script("bin/stubborn", STUBBORN);
    env.wizard("stage \"a\"\n  read stubborn\n");
    let mut child = env
        .command(&["run", "w.korin", "--yes", "--kill-grace", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !env.path("gc.pid").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(200));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(child.id()).unwrap()),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(130));
    assert!(
        pid_gone(&env.path("gc.pid")),
        "the grandchild survived Ctrl-C"
    );
}

#[test]
fn group_is_killed_even_when_the_leader_exits_on_term() {
    // The leader dies on TERM at once and the grandchild holds no pipe, so the run could end
    // before the grace period. The group must still get SIGKILL.
    let env = Env::new();
    env.script(
        "bin/leader",
        "#!/bin/sh\necho leader-started\n( trap '' TERM; exec sleep 60 ) >/dev/null 2>&1 &\necho $! > \"$PWD/gc.pid\"\necho pid-written\nsleep 60\n",
    );
    env.wizard("stage \"a\"\n  read leader\n    timeout 3s\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        env.path("gc.pid").exists(),
        "no pid file; output:\n{}",
        out.text
    );
    assert!(pid_gone(&env.path("gc.pid")), "the grandchild survived");
}

#[test]
fn poll_deadline_caps_in_flight_command_and_keeps_every_attempt() {
    let env = Env::new();
    env.script("bin/probe", "#!/bin/sh\necho '{\"status\":\"creating\"}'\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  poll every 1s for 6s\n",
        "    read probe\n",
        "      capture status = jq .status\n",
        "    until status == \"available\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("timed out"), "{}", out.text);
    let ends = env.events_of("command_end");
    assert!(ends.len() >= 3, "{ends:?}");
    let ids: Vec<String> = ends
        .iter()
        .map(|e| e["invocation_id"].as_str().unwrap().to_string())
        .collect();
    for id in &ids {
        assert!(
            env.run_dir().join(format!("out/{id}.stdout")).exists(),
            "{id}"
        );
    }
    assert!(
        ids[0].ends_with("@1") && ids[1].ends_with("@2") && ids[2].ends_with("@3"),
        "{ids:?}"
    );

    let env = Env::new();
    env.script("bin/slowprobe", "#!/bin/sh\nsleep 20\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  poll every 1s for 2s\n",
        "    read slowprobe\n",
        "      capture status = text\n",
        "    until status == \"x\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.elapsed < Duration::from_secs(10), "{:?}", out.elapsed);
}

// ---- expects ----

#[test]
fn expects_reset_on_every_attempt() {
    let env = Env::new();
    env.aws(
        "ssm get-parameter --name /x --output json",
        Some(1),
        "",
        "An error occurred (ParameterNotFound)",
        254,
    );
    env.aws(
        "ssm get-parameter --name /x --output json",
        Some(2),
        "{\"Parameter\":{\"Value\":\"v2\"}}",
        "",
        0,
    );
    env.wizard(concat!(
        "use aws\n",
        "stage \"a\"\n",
        "  poll every 1s for 10s\n",
        "    aws.ssm_get(/x) as prev\n",
        "    until not prev.missing\n",
        "  when not prev.missing\n",
        "    record \"value {prev.value}\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let expects = env.events_of("expect");
    assert_eq!(expects.len(), 1, "{expects:?}");
    assert!(
        expects[0]["invocation_id"]
            .as_str()
            .unwrap()
            .ends_with("@1")
    );
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(report.contains("value v2"), "{report}");
}

#[test]
fn first_matching_expect_wins() {
    let env = Env::new();
    env.script("bin/fails", "#!/bin/sh\nexit 1\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read fails\n",
        "    expect a = exit 1\n",
        "    expect b = exit != 0\n",
        "  when b\n",
        "    note \"b matched\"\n",
        "  when a\n",
        "    note \"a matched\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let said: Vec<String> = env
        .events_of("say")
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(said, vec!["a matched".to_string()], "{}", out.text);
}

// ---- file captures ----

#[test]
fn file_capture_freshness() {
    // A stale file from an earlier run counts as missing.
    let env = Env::new();
    env.write("review.md", "old notes");
    env.script("bin/editor", "#!/bin/sh\ntrue\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read editor\n",
        "    expect skipped = missing review.md\n",
        "    capture notes = file review.md text\n",
        "  when skipped\n",
        "    note \"no new notes\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("no new notes"), "{}", out.text);

    // Without an expect, a missing file stops the run.
    env.wizard("stage \"a\"\n  read editor\n    capture notes = file absent.md text\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("missing, or was not written"),
        "{}",
        out.text
    );

    // Malformed JSON stops, with an excerpt.
    env.script(
        "bin/writer",
        "#!/bin/sh\necho 'not { json' > \"$KORIN_OUT/r.json\"\necho stdout-line\n",
    );
    env.wizard("stage \"a\"\n  read writer\n    capture r = file {korin.out}/r.json jq .x\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("not JSON"), "{}", out.text);
    assert!(
        out.text.contains("r.json") && out.text.contains("not { json"),
        "{}",
        out.text
    );

    // A fresh file under {korin.out} is accepted and copied into the journal.
    env.script(
        "bin/writer",
        "#!/bin/sh\necho '{\"x\":\"ok\"}' > \"$KORIN_OUT/r.json\"\n",
    );
    env.wizard("stage \"a\"\n  read writer\n    capture r = file {korin.out}/r.json jq .x\n  record \"got {r}\"\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(env.run_dir().join("out/0001-s1.1/r").exists());
}

// ---- executables and --from ----

#[test]
fn relative_executables_resolve_against_the_wizard_and_missing_ones_stop_early() {
    let env = Env::new();
    env.script("wiz/fix.sh", "#!/bin/sh\necho fixed\n");
    env.write(
        "wiz/w.korin",
        "korin 1\ntitle \"t\"\nunattended allowed\nstage \"a\"\n  script read ./fix.sh\n",
    );
    let out = env.run(&["run", "wiz/w.korin", "--yes"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("fixed"));

    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.wizard(
        "stage \"a\"\n  read aws sts get-caller-identity\nstage \"b\"\n  read no-such-tool-xyz\n",
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text
            .contains("cannot find executable `no-such-tool-xyz`"),
        "{}",
        out.text
    );
    assert!(env.calls().is_empty());
}

#[test]
fn from_is_rejected_before_any_command() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.wizard(concat!(
        "stage \"probe\"\n",
        "  read aws sts get-caller-identity\n",
        "    expect missing = exit 1\n",
        "stage \"fix\"\n",
        "  when missing\n",
        "    read aws sts get-caller-identity\n",
    ));
    let out = env.run_yes(&["--from", "fix"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("skipped stages leave values unset"),
        "{}",
        out.text
    );
    assert!(out.text.contains("--set missing=..."), "{}", out.text);
    assert!(env.calls().is_empty());
}

#[test]
fn check_json_format() {
    let env = Env::new();
    env.write(
        "w.korin",
        "korin 1\ntitle \"t\"\nallow git\nstage \"a\"\n  read aws x\n",
    );
    let out = env
        .command(&["check", "w.korin", "--format", "json"])
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    insta::assert_json_snapshot!(json);
}

#[test]
fn scratch_directories_are_private_and_never_reused() {
    use std::os::unix::fs::MetadataExt;
    let env = Env::new();
    // `ls -ld` prints the same mode string on macOS and Linux; `stat` flags differ (GNU
    // `stat -f` reports the filesystem instead of failing).
    env.script(
        "bin/where",
        "#!/bin/sh\nls -ld \"$KORIN_OUT\" | cut -c1-10\nls -ld \"$(dirname \"$KORIN_OUT\")\" | cut -c1-10\n",
    );
    env.wizard("stage \"a\"\n  read where\n    capture modes = lines\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let events = env.events_of("capture");
    assert_eq!(
        events[0]["value"],
        serde_json::json!(["drwx------", "drwx------"]),
        "{}",
        out.text
    );

    // A dead run's leftover directory is swept only when the current user owns it.
    let leftover = env.tmp.path().join("korin-999999-old");
    std::fs::create_dir(&leftover).unwrap();
    assert_eq!(
        std::fs::symlink_metadata(&leftover).unwrap().uid(),
        nix::unistd::getuid().as_raw()
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        !leftover.exists(),
        "an owned leftover from a dead run was not swept"
    );
}

// ---- review fixes ----

#[test]
fn secret_split_across_writes_is_still_redacted() {
    let env = Env::new();
    let (head, tail) = SECRET.split_at(7);
    env.script(
        "bin/slowprint",
        &format!("#!/bin/sh\nprintf 'value {head}'\nsleep 0.3\nprintf '{tail} done\\n'\n"),
    );
    env.wizard("param pw secret\nstage \"a\"\n  read slowprint\n    env PW={pw}\n");
    let out = env.run_yes_env(&[], &[("KORIN_SECRET_PW", SECRET)]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("value «secret:pw» done"), "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn json_secrets_redact_in_every_encoding() {
    let env = Env::new();
    env.script(
        "bin/creds",
        r#"#!/bin/sh
cat <<'EOF'
{
  "Credentials": {
    "AccessKeyId": "AKIAEXAMPLEKEY123",
    "SecretAccessKey": "wJalrXUtnFEMIK7MDENGbPxRfiCY"
  }
}
EOF
"#,
    );
    env.script(
        "bin/sm",
        r#"#!/bin/sh
cat <<'EOF'
{"SecretString":"{\"password\":\"hunter2-long-pw\"}"}
EOF
"#,
    );
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read creds\n",
        "    capture secret creds = jq json .Credentials\n",
        "  read sm\n",
        "    capture secret db = jq .SecretString\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    for needle in [
        "AKIAEXAMPLEKEY123",
        "wJalrXUtnFEMIK7MDENGbPxRfiCY",
        "hunter2-long-pw",
    ] {
        assert!(
            env.leaks(needle, &out).is_empty(),
            "{needle}: {:?}",
            env.leaks(needle, &out)
        );
    }
}

#[test]
fn children_never_inherit_korin_secret_variables() {
    let env = Env::new();
    env.script("bin/dumpenv", "#!/bin/sh\nenv\n");
    env.wizard("param pw secret\nstage \"a\"\n  read dumpenv\n");
    let out = env.run_yes_env(&[], &[("KORIN_SECRET_PW", SECRET)]);
    assert_eq!(out.code, 0, "{}", out.text);
    let stdout = std::fs::read_to_string(env.run_dir().join("out/0001-s1.1.stdout")).unwrap();
    assert!(!stdout.contains("KORIN_SECRET_PW"), "{stdout}");
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn stop_messages_never_quote_unknown_secrets() {
    // A jq error on the unresolved secret would quote it.
    let env = Env::new();
    secret_tool(&env, "issue", &format!("echo '{{\"token\":\"{SECRET}\"}}'"));
    env.wizard("stage \"a\"\n  read issue\n    capture secret tok = jq .token.inner\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("details withheld"), "{}", out.text);
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );

    // An ordering comparison on a withheld value would print it.
    let env = withholding_env();
    env.wizard(&format!(
        "stage \"a\"\n{WITHHOLDING_STEP}  when o\n    assert report > 3 else \"never\"\n"
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("`report > 3` compares a value"),
        "{}",
        out.text
    );
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn displayed_arguments_are_quoted_and_escaped() {
    let env = Env::new();
    env.script(
        "bin/emit",
        r#"#!/bin/sh
cat <<'EOF'
{"v":"a b\rX"}
EOF
"#,
    );
    env.script("bin/take", "#!/bin/sh\ntrue\n");
    env.wizard("stage \"a\"\n  read emit\n    capture v = jq .v\n  read take {v}\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains(r"$ take $'a b\rX'"), "{}", out.text);
}

#[test]
fn poll_deadline_cancellation_reports_the_poll_and_expects_cannot_catch_it() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.script("bin/slowish", "#!/bin/sh\nsleep 20\n");
    env.wizard(concat!(
        "stage \"a\"\n",
        "  poll every 1s for 2s\n",
        "    read slowish\n",
        "      expect t = signal TERM\n",
        "      expect e = exit != 0\n",
        "      capture s = text\n",
        "    until not t and not e and s == \"done\"\n",
        "  read aws sts get-caller-identity\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("poll at step 1.1 timed out"),
        "{}",
        out.text
    );
    assert!(env.calls().is_empty(), "a later command ran");
}

#[test]
fn short_ask_secret_from_the_environment_stops_before_stage_one() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.wizard("stage \"a\"\n  read aws sts get-caller-identity\n  ask secret pin \"PIN?\"\n");
    let out = env.run_yes_env(&[], &[("KORIN_SECRET_PIN", "123")]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("shorter than 4"), "{}", out.text);
    assert!(env.calls().is_empty());
}

#[test]
fn jq_capture_on_non_json_stdout_stops_with_an_excerpt() {
    let env = Env::new();
    env.script("bin/plain", "#!/bin/sh\necho 'plain text output'\n");
    env.wizard("stage \"a\"\n  read plain\n    capture x = jq .x\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("not JSON") && out.text.contains("plain text output"),
        "{}",
        out.text
    );
}

#[test]
fn non_executable_path_stops_before_stage_one() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.write("tool.sh", "#!/bin/sh\necho hi\n");
    env.wizard("stage \"a\"\n  read aws sts get-caller-identity\n  script read ./tool.sh\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("cannot find executable"), "{}", out.text);
    assert!(env.calls().is_empty());
}

#[test]
fn plan_names_what_a_from_start_asks_for() {
    let env = Env::new();
    env.wizard(concat!(
        "stage \"probe\"\n",
        "  read aws sts get-caller-identity\n",
        "    expect missing = exit 1\n",
        "stage \"fix\"\n",
        "  when missing\n",
        "    read aws sts get-caller-identity\n",
    ));
    let out = env.run(&["plan", "w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("a --from start asks for `missing`"),
        "{}",
        out.text
    );
    let out = env
        .command(&["check", "w.korin", "--format", "json", "--from", "fix"])
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    insta::assert_json_snapshot!(json);
}

#[test]
fn fmt_accepts_a_wizard_that_starts_with_a_comment() {
    let env = Env::new();
    env.write(
        "w.korin",
        "# A comment first.\nkorin 1\ntitle \"t\"\n\nstage \"a\"\n  note \"x\"\n",
    );
    let out = env.run(&["fmt", "--check", "w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
}

#[test]
fn fmt_keeps_stage_lines_in_their_order() {
    let env = Env::new();
    let text = concat!(
        "korin 1\ntitle \"t\"\n\n",
        "stage \"a\"\n  gate \"Go {x}?\"\n  retry\n  skip never\n  mutate true\n",
    );
    env.write("w.korin", text);
    let out = env.run(&["fmt", "--check", "w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(korin::fmt::format(text), text);
}

#[test]
fn fmt_reads_a_tab_after_korin_as_a_wizard_and_collapses_it() {
    let env = Env::new();
    env.write(
        "w.korin",
        "korin\t1\ntitle  \"t\"\n\nstage \"a\"\n  read   true\n",
    );
    let out = env.run(&["fmt", "--check", "w.korin"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("is not formatted"), "{}", out.text);
    let out = env.run(&["fmt", "w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(
        std::fs::read_to_string(env.path("w.korin")).unwrap(),
        "korin 1\ntitle \"t\"\n\nstage \"a\"\n  read true\n"
    );
}

#[test]
fn env_values_in_conditions_read_the_environment() {
    let env = Env::new();
    env.wizard(concat!(
        "stage \"a\"\n",
        "  assert env.KORIN_T_STAGE == \"dev\" else \"not dev\"\n",
        "  assert env.KORIN_T_URL ~ /^https:\\/\\/api\\.dev\\./ else \"url not dev\"\n",
        "  assert exists env.KORIN_T_STAGE else \"no stage\"\n",
        "  assert not exists env.KORIN_T_EMPTY else \"empty counts as set\"\n",
        "  assert env.KORIN_T_UNSET_9Q == \"\" else \"unset is not empty\"\n",
        "  assert not exists env.KORIN_T_UNSET_9Q else \"unset exists\"\n",
        "  when env.KORIN_T_STAGE == \"dev\"\n    note \"in dev\"\n",
    ));
    let out = env.run_yes_env(
        &[],
        &[
            ("KORIN_T_STAGE", "dev"),
            ("KORIN_T_URL", "https://api.dev.example.com"),
            ("KORIN_T_EMPTY", ""),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("in dev"), "{}", out.text);
}

#[test]
fn a_failing_env_assert_names_sources_and_never_the_value() {
    const SENTINEL: &str = "sentinel-value-71f3";
    let env = Env::new();
    env.wizard(concat!(
        "stage \"a\"\n",
        "  assert env.KORIN_T_TOKEN == \"expected\" or exists env.KORIN_T_UNSET_9Q or exists env.KORIN_T_EMPTY else \"token is wrong\"\n",
    ));
    let out = env.run_yes_env(&[], &[("KORIN_T_TOKEN", SENTINEL), ("KORIN_T_EMPTY", "")]);
    assert_eq!(out.code, 1, "{}", out.text);
    for line in [
        "token is wrong",
        "env.KORIN_T_TOKEN: set, from the environment",
        "env.KORIN_T_UNSET_9Q: not set",
        "env.KORIN_T_EMPTY: set but empty, from the environment",
    ] {
        assert!(out.text.contains(line), "{line}: {}", out.text);
    }
    assert!(
        env.leaks(SENTINEL, &out).is_empty(),
        "{:?}",
        env.leaks(SENTINEL, &out)
    );
    let events = std::fs::read_to_string(env.run_dir().join("events.jsonl")).unwrap();
    assert!(
        events.contains(
            r#"{"empty":false,"name":"KORIN_T_TOKEN","set":true,"source":"the environment"}"#
        ),
        "{events}"
    );
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(
        report.contains("env.KORIN_T_TOKEN: set, from the environment"),
        "{report}"
    );
}

// ---- env files ----

#[test]
fn env_files_follow_dotenv_precedence() {
    let env = Env::new();
    env.write(
        "h.env",
        "KORIN_T_A=h\nKORIN_T_B=h\nKORIN_T_C=h\nKORIN_T_E=h\n",
    );
    env.write("s.env", "KORIN_T_B=s\nKORIN_T_C=s\nKORIN_T_E=\n");
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\nenv file \"h.env\"\n",
            "stage \"a\"\n  env file \"s.env\"\n",
            "  assert env.KORIN_T_A == \"h\" else \"A\"\n",
            "  assert env.KORIN_T_B == \"s\" else \"B\"\n",
            "  assert env.KORIN_T_C == \"p\" else \"C\"\n",
            "  assert not exists env.KORIN_T_E else \"E\"\n",
            "stage \"b\"\n",
            "  assert env.KORIN_T_B == \"h\" else \"B in b\"\n",
            "  assert env.KORIN_T_C == \"nope\" else \"C is wrong\"\n",
        ),
    );
    let out = env.run_yes_env(&[], &[("KORIN_T_C", "p")]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("C is wrong"), "{}", out.text);
    assert!(
        out.text
            .contains("env.KORIN_T_C: set, from the environment, over h.env"),
        "{}",
        out.text
    );
}

#[test]
fn an_empty_value_wins_and_says_so() {
    let env = Env::new();
    env.write("s.env", "KORIN_T_E=\n");
    env.write("h.env", "KORIN_T_E=h\n");
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\nenv file \"h.env\"\n",
            "stage \"a\"\n  env file \"s.env\"\n",
            "  assert exists env.KORIN_T_E else \"E is empty\"\n",
        ),
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text
            .contains("env.KORIN_T_E: set but empty, from s.env, over h.env"),
        "{}",
        out.text
    );
}

#[test]
fn a_missing_env_file_fails_even_when_the_environment_has_the_name() {
    let env = Env::new();
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\nenv file \"gone.env\"\n",
            "stage \"a\"\n",
            "  when \"a\" == \"a\" or env.KORIN_T_X == \"1\"\n    note \"short circuit read no file\"\n",
            "  assert env.KORIN_T_X == \"1\" else \"X\"\n",
        ),
    );
    let out = env.run_yes_env(&[], &[("KORIN_T_X", "1")]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("short circuit read no file"),
        "{}",
        out.text
    );
    assert!(
        out.text
            .contains("env file gone.env does not exist (stage 1)"),
        "{}",
        out.text
    );
}

#[test]
fn an_env_file_path_resolves_dot_dot_after_a_symlink() {
    let env = Env::new();
    std::fs::create_dir_all(env.path("real/inner")).unwrap();
    std::os::unix::fs::symlink(env.path("real/inner"), env.path("link")).unwrap();
    // `link/..` is `real` to the OS, not the wizard's own directory.
    env.write("real/x.env", "KORIN_T_WHERE=real\n");
    env.write("x.env", "KORIN_T_WHERE=beside\n");
    env.write(
        "w.korin",
        "korin 1\ntitle \"t\"\nunattended allowed\nenv file \"link/../x.env\"\nstage \"a\"\n  assert env.KORIN_T_WHERE == \"real\" else \"wrong file\"\n",
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
}

#[test]
fn an_env_file_error_escapes_the_path() {
    let env = Env::new();
    env.write(
        "w.korin",
        "korin 1\ntitle \"t\"\nunattended allowed\nenv file \"a\\nb.env\"\nstage \"a\"\n  assert env.KORIN_T_X == \"\" else \"X\"\n",
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text
            .contains("env file a\\nb.env does not exist (stage 1)"),
        "{}",
        out.text
    );
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(report.contains("a\\nb.env"), "{report}");
}

#[test]
fn a_command_never_receives_an_env_file_value() {
    let env = Env::new();
    env.script(
        "bin/show",
        "#!/bin/sh\nprintf '%s\\n' \"${KORIN_T_ONLY-unset}\" > \"$PWD/seen\"\n",
    );
    env.write("s.env", "KORIN_T_ONLY=from-file\n");
    env.wizard(concat!(
        "env file \"s.env\"\n",
        "stage \"a\"\n",
        "  assert env.KORIN_T_ONLY == \"from-file\" else \"not read\"\n",
        "  mutate show\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(
        std::fs::read_to_string(env.path("seen")).unwrap().trim(),
        "unset"
    );
}

#[test]
fn a_process_value_that_is_not_utf8_fails_the_step() {
    use std::os::unix::ffi::OsStrExt as _;
    let env = Env::new();
    env.wizard("stage \"a\"\n  assert env.KORIN_T_BYTES == \"x\" else \"X\"\n");
    let out = env
        .command(&["run", "w.korin", "--yes"])
        .env(
            "KORIN_T_BYTES",
            std::ffi::OsStr::from_bytes(&[0x66, 0xff, 0x6f]),
        )
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("`env.KORIN_T_BYTES` is not valid UTF-8"),
        "{text}"
    );
}

#[test]
fn an_env_file_is_read_when_the_condition_runs() {
    let env = Env::new();
    env.script(
        "bin/writeenv",
        "#!/bin/sh\nprintf 'KORIN_T_W=yes\\n' > \"$PWD/later.env\"\n",
    );
    env.script(
        "bin/bump",
        "#!/bin/sh\nn=$(cat \"$PWD/n\" 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > \"$PWD/n\"\nprintf 'KORIN_T_N=%s\\n' $n > \"$PWD/p.env\"\n",
    );
    env.write("p.env", "KORIN_T_N=0\n");
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\n",
            "stage \"a\"\n  env file \"later.env\"\n",
            "  mutate writeenv\n",
            "  assert env.KORIN_T_W == \"yes\" else \"W\"\n",
            "stage \"b\"\n  env file \"p.env\"\n",
            "  poll every 1s for 20s\n    read bump\n",
            "    until env.KORIN_T_N == \"3\"\n    fail env.KORIN_T_N == \"9\"\n",
        ),
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(std::fs::read_to_string(env.path("n")).unwrap().trim(), "3");
}

#[test]
fn a_template_reads_the_env_files_of_the_stage_that_calls_it() {
    let env = Env::new();
    env.write("a.env", "KORIN_T_WHO=a\n");
    env.write("b.env", "KORIN_T_WHO=b\n");
    env.write(
        "lib.korin",
        "define who(name)\n  assert env.KORIN_T_WHO == \"{name}\" else \"not {name}\"\n",
    );
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\nuse \"./lib.korin\"\n",
            "stage \"a\"\n  env file \"a.env\"\n  lib.who(a)\n",
            "stage \"b\"\n  env file \"b.env\"\n  lib.who(b)\n",
        ),
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
}

#[test]
fn an_env_file_that_is_not_a_regular_file_fails_at_once() {
    let env = Env::new();
    std::fs::create_dir_all(env.path("dir.env")).unwrap();
    let fifo = env.path("fifo.env");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    for (file, what) in [
        (
            "dir.env",
            "env file dir.env is not a regular file (stage 1)",
        ),
        (
            "fifo.env",
            "env file fifo.env is not a regular file (stage 1)",
        ),
    ] {
        env.write(
            "w.korin",
            &format!(
                "korin 1\ntitle \"t\"\nunattended allowed\nstage \"a\"\n  env file \"{file}\"\n  assert env.KORIN_T_X == \"\" else \"X\"\n"
            ),
        );
        let out = env.run_yes(&[]);
        assert_eq!(out.code, 1, "{}", out.text);
        assert!(out.text.contains(what), "{}", out.text);
        assert!(out.elapsed < Duration::from_secs(5), "{:?}", out.elapsed);
    }
    // A file swapped for a FIFO between two poll tries fails the second try at once.
    env.write("swap.env", "KORIN_T_N=0\n");
    env.script(
        "bin/swap",
        "#!/bin/sh\nif [ -f \"$PWD/once\" ]; then rm -f \"$PWD/swap.env\"; mkfifo \"$PWD/swap.env\"; fi\ntouch \"$PWD/once\"\n",
    );
    env.write(
        "w.korin",
        concat!(
            "korin 1\ntitle \"t\"\nunattended allowed\n",
            "stage \"a\"\n  env file \"swap.env\"\n",
            "  poll every 1s for 30s\n    read swap\n    until env.KORIN_T_N == \"never\"\n",
        ),
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text
            .contains("env file swap.env is not a regular file (stage 1)"),
        "{}",
        out.text
    );
    assert!(out.elapsed < Duration::from_secs(10), "{:?}", out.elapsed);
}

#[test]
fn json_escaped_param_secret_is_redacted() {
    let env = Env::new();
    let password = r#"pa"ss\word-12"#;
    env.script(
        "bin/echojson",
        "#!/bin/sh\nprintf '{\"pw\":\"%s\"}\\n' \"$(printf '%s' \"$PW\" | sed 's/[\\\\\"]/\\\\&/g')\"\n",
    );
    env.wizard("param pw secret\nstage \"a\"\n  read echojson\n    env PW={pw}\n");
    let out = env.run_yes_env(&[], &[("KORIN_SECRET_PW", password)]);
    assert_eq!(out.code, 0, "{}", out.text);
    let escaped = r#"pa\"ss\\word-12"#;
    assert!(out.text.contains("«secret:pw»"), "{}", out.text);
    assert!(
        env.leaks(escaped, &out).is_empty(),
        "{:?}",
        env.leaks(escaped, &out)
    );
    assert!(
        env.leaks(password, &out).is_empty(),
        "{:?}",
        env.leaks(password, &out)
    );
}

#[test]
fn jq_json_keeps_strings_as_json() {
    let env = Env::new();
    env.script(
        "bin/doc",
        "#!/bin/sh\necho '{\"s\":\"hello\",\"n\":\"1234\"}'\n",
    );
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read doc\n",
        "    capture s = jq json .s\n",
        "    capture n = jq json .n\n",
        "  record \"s={s} n={n}\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(report.contains(r#"s="hello" n="1234""#), "{report}");
}

#[test]
fn secret_file_capture_refuses_a_symlink_out_of_scratch() {
    let env = Env::new();
    env.write("outside.txt", SECRET);
    env.script(
        "bin/linker",
        "#!/bin/sh\nln -s \"$PWD/outside.txt\" \"$KORIN_OUT/r\"\n",
    );
    env.wizard("stage \"a\"\n  read linker\n    capture secret t = file {korin.out}/r text\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("capture `t` at step 1.1 failed"),
        "{}",
        out.text
    );
    assert!(
        env.leaks(SECRET, &out).is_empty(),
        "{:?}",
        env.leaks(SECRET, &out)
    );
}

#[test]
fn numeric_json_secret_is_redacted_in_pretty_output() {
    let env = Env::new();
    env.script(
        "bin/pin",
        "#!/bin/sh\nprintf '{\\n  \"pin\": 987654321,\\n  \"ok\": true\\n}\\n'\n",
    );
    env.wizard("stage \"a\"\n  read pin\n    capture secret creds = jq json .\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        env.leaks("987654321", &out).is_empty(),
        "{:?}",
        env.leaks("987654321", &out)
    );
}

#[test]
fn secret_file_capture_refuses_a_symlinked_directory_out_of_scratch() {
    let env = Env::new();
    env.script(
        "bin/linker",
        concat!(
            "#!/bin/sh\n",
            "mkdir -p \"$PWD/outdir\"\n",
            "ln -s \"$PWD/outdir\" \"$KORIN_OUT/link\"\n",
            "printf 'pw-0123456789' > \"$KORIN_OUT/link/token\"\n",
        ),
    );
    env.wizard(
        "stage \"a\"\n  read linker\n    capture secret t = file {korin.out}/link/token text\n",
    );
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("capture `t` at step 1.1 failed"),
        "{}",
        out.text
    );
    assert!(
        env.leaks("pw-0123456789", &out).is_empty(),
        "{:?}",
        env.leaks("pw-0123456789", &out)
    );
}

#[test]
fn secret_file_capture_accepts_a_real_subdirectory_of_scratch() {
    let env = Env::new();
    env.script(
        "bin/writer",
        "#!/bin/sh\nmkdir \"$KORIN_OUT/sub\"\nprintf 'pw-0123456789' > \"$KORIN_OUT/sub/token\"\n",
    );
    env.wizard(concat!(
        "stage \"a\"\n",
        "  read writer\n",
        "    capture secret t = file {korin.out}/sub/token text\n",
        "  note \"done\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        env.leaks("pw-0123456789", &out).is_empty(),
        "{:?}",
        env.leaks("pw-0123456789", &out)
    );
}

#[test]
fn empty_path_entry_resolves_to_an_absolute_executable() {
    // `tool` is found through the empty PATH entry (the cwd). The step's own PATH must not
    // send the spawn to `evil/tool`.
    let env = Env::new();
    env.script("tool", "#!/bin/sh\necho good\n");
    env.script("evil/tool", "#!/bin/sh\necho evil\n");
    let evil = env.path("evil");
    env.wizard(&format!(
        "stage \"a\"\n  read tool\n    env PATH={}\n",
        evil.display()
    ));
    let out = env.run_yes_env(&[], &[("PATH", ":/usr/bin:/bin")]);
    assert_eq!(out.code, 0, "{}", out.text);
    let stdout = std::fs::read_to_string(env.run_dir().join("out/0001-s1.1.stdout")).unwrap();
    assert_eq!(stdout.trim(), "good", "{}", out.text);
}

#[test]
fn kill_grace_is_bounded() {
    let env = Env::new();
    env.aws("sts get-caller-identity", None, "{}", "", 0);
    env.wizard("stage \"a\"\n  read aws sts get-caller-identity\n");
    let out = env.run(&[
        "run",
        "w.korin",
        "--yes",
        "--kill-grace",
        "18446744073709551615",
    ]);
    assert_eq!(out.code, 2, "{}", out.text);
    assert!(out.text.contains("--kill-grace"), "{}", out.text);
    assert!(env.calls().is_empty(), "a command ran");
}

#[test]
fn a_secret_spanning_a_substituted_value_is_still_redacted() {
    // The secret is the literal `word-` plus the value of `name`. Value marks sit between the
    // two in the rendered line, so redaction must not depend on them.
    let env = Env::new();
    env.script("bin/tool", "#!/bin/sh\ntrue\n");
    env.wizard(concat!(
        "param name = \"susan\"\n",
        "param pw secret\n",
        "stage \"a\"\n",
        "  read tool word-{name}\n",
    ));
    let out = env.run_yes_env(&[], &[("KORIN_SECRET_PW", "word-susan")]);
    assert_eq!(out.code, 0, "{}", out.text);
    // The `$` line names the secret as a shell variable, so it can be pasted.
    assert!(out.text.contains("$ tool \"${PW}\""), "{}", out.text);
    assert!(
        out.text.contains("↳ uses ${PW} (secret pw)"),
        "{}",
        out.text
    );
    assert!(
        env.leaks("word-susan", &out).is_empty(),
        "{:?}",
        env.leaks("word-susan", &out)
    );
    let starts = env.events_of("command_start");
    assert_eq!(starts.len(), 1, "{:?}", env.events());
    assert_eq!(starts[0]["command_kind"], "read");
    let argv = starts[0]["argv"].as_str().unwrap().to_string();
    assert!(!argv.contains(['\u{e000}', '\u{e001}']), "{argv:?}");
}

#[test]
fn command_start_events_keep_their_kind() {
    // The command's own kind once overwrote the event's `kind`, hiding every command_start.
    let env = Env::new();
    env.script("bin/tool", "#!/bin/sh\ntrue\n");
    env.wizard("stage \"a\"\n  read tool\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let starts = env.events_of("command_start");
    assert_eq!(starts.len(), 1, "{:?}", env.events());
    assert_eq!(starts[0]["command_kind"], "read");
}

#[test]
fn a_run_without_a_terminal_shows_the_full_view() {
    let env = Env::new();
    env.script("bin/where", "#!/bin/sh\npwd\n");
    env.wizard("stage \"a\"\n  read where\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let cwd = env.dir.path().canonicalize().unwrap();
    assert!(
        out.text.contains(&cwd.display().to_string()),
        "{}",
        out.text
    );
    assert!(out.text.contains("journal: /"), "{}", out.text);
    assert!(
        !out.text.contains("<pwd>") && !out.text.contains("[y/N"),
        "{}",
        out.text
    );
}

#[test]
fn an_unattended_guide_passes_its_pauses_with_yes() {
    let env = Env::new();
    env.wizard("mode guide\nstage \"a\"\n  read echo ran-a\nstage \"b\"\n  read echo ran-b\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("ran-a") && out.text.contains("ran-b"),
        "{}",
        out.text
    );
    assert_eq!(env.events_of("pause").len(), 2);
    assert!(env.events_of("gate_auto").is_empty());
    let plan = env.run(&["plan", "w.korin"]);
    assert!(plan.text.contains("mode: guide"), "{}", plan.text);
    assert!(
        plan.text.contains("read-only, pause; valid --from start"),
        "{}",
        plan.text
    );
}

// ---- the preflight ----

#[test]
fn the_preflight_runs_first_even_with_from() {
    let env = Env::new();
    env.script("bin/lookup", "#!/bin/sh\necho id-42\n");
    env.script("bin/use-id", "#!/bin/sh\necho \"using $1\"\n");
    env.wizard(concat!(
        "preflight \"Look up IDs\"\n",
        "  read lookup\n",
        "    capture id = text\n",
        "stage \"one\"\n",
        "  read true\n",
        "stage \"two\"\n",
        "  read use-id {id}\n",
    ));
    for args in [&[][..], &["--from", "two"][..]] {
        let out = env.run_yes(args);
        assert_eq!(out.code, 0, "{args:?}: {}", out.text);
        assert!(
            out.text.contains("━━ preflight · Look up IDs ━"),
            "{}",
            out.text
        );
        assert!(out.text.contains("using id-42"), "{}", out.text);
        let starts: Vec<serde_json::Value> = env
            .events_of("stage_start")
            .iter()
            .map(|e| e["stage"].clone())
            .collect();
        let expected = if args.is_empty() {
            vec![serde_json::json!("preflight"), 1.into(), 2.into()]
        } else {
            vec![serde_json::json!("preflight"), 2.into()]
        };
        assert_eq!(starts, expected, "{args:?}");
        let first = &env.events_of("command_start")[0];
        assert_eq!(first["invocation_id"], "0001-p.1");
        assert_eq!(first["step"], "p.1");
        std::fs::remove_dir_all(env.path(".korin")).unwrap();
    }
}

// ---- skipping ----

/// A wizard where stage 2 makes `id`, stage 3 reads it, and a preflight leaves a mark.
fn skipping_env() -> Env {
    let env = Env::new();
    env.script(
        "bin/mark",
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/../marked-$1\"\n",
    );
    env.script("bin/make-id", "#!/bin/sh\necho id-7\n");
    env.script("bin/use", "#!/bin/sh\necho \"using $*\"\n");
    env
}

const SKIPPING: &str = concat!(
    "preflight\n",
    "  read mark preflight\n",
    "stage \"one\"\n",
    "  read mark one\n",
    "stage \"make\"\n",
    "  read make-id\n",
    "    capture id = text\n",
    "stage \"use\"\n",
    "  read use {id}\n",
    "stage \"last\"\n",
    "  read mark last\n",
);

#[test]
fn skip_without_a_value_for_a_dependent_refuses_before_anything_runs() {
    let env = skipping_env();
    env.wizard(SKIPPING);
    let out = env.run_yes(&["--skip", "make"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("skipped stages leave values unset"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("stage 3 \"use\" reads `id`"),
        "{}",
        out.text
    );
    assert!(out.text.contains("--set id=..."), "{}", out.text);
    assert!(out.text.contains("--skip 3"), "{}", out.text);
    assert!(!env.path("marked-preflight").exists(), "the preflight ran");
}

#[test]
fn skip_with_set_runs_the_dependent_on_the_value_given() {
    let env = skipping_env();
    env.wizard(SKIPPING);
    let out = env.run_yes(&["--skip", "make", "--set", "id=given-1"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("using given-1"), "{}", out.text);
    assert!(out.text.contains("skipped by --skip"), "{}", out.text);
    let skips = env.events_of("stage_skip");
    assert_eq!(skips.len(), 1, "{skips:?}");
    assert_eq!(skips[0]["stage"], 2);
    assert_eq!(skips[0]["by"], "--skip");
    let set = env.events_of("value_set");
    assert_eq!(set[0]["name"], "id");
    assert_eq!(set[0]["value"], "given-1");
    assert_eq!(set[0]["by"], "--set");
}

#[test]
fn skipping_the_dependent_too_runs_the_rest() {
    let env = skipping_env();
    env.wizard(SKIPPING);
    let out = env.run_yes(&["--skip", "make", "--skip", "use"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(env.path("marked-last").exists());
    assert!(!out.text.contains("using"), "{}", out.text);
}

#[test]
fn set_is_only_for_skipped_stages_and_checks_its_type() {
    let env = skipping_env();
    env.wizard(SKIPPING);
    let out = env.run_yes(&["--set", "id=x"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text
            .contains("stage 2 runs, and makes this value itself"),
        "{}",
        out.text
    );
    env.wizard(concat!(
        "stage \"probe\"\n",
        "  read make-id\n",
        "    expect gone = exit 1\n",
        "  read make-id\n",
        "    capture items = lines\n",
        "    capture doc = jq json .\n",
        "stage \"use\"\n",
        "  read use {items...}\n",
        "  when gone\n",
        "    read use gone\n",
        "  read use {doc}\n",
    ));
    for (set, wrong) in [
        ("items=a", "not a JSON array of strings"),
        ("gone=yes", "an expect is `true` or `false`"),
        ("doc={nope", "not JSON"),
    ] {
        let out = env.run_yes(&["--skip", "probe", "--set", set]);
        assert_eq!(out.code, 1, "{set}: {}", out.text);
        assert!(out.text.contains(wrong), "{set}: {}", out.text);
    }
    let out = env.run_yes(&[
        "--skip",
        "probe",
        "--set",
        r#"items=["a b","c"]"#,
        "--set",
        "gone=true",
        "--set",
        r#"doc={"k": 1}"#,
    ]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("using a b c"), "{}", out.text);
    assert!(out.text.contains("using gone"), "{}", out.text);
    assert!(out.text.contains(r#"using {"k":1}"#), "{}", out.text);
}

#[test]
fn skip_never_refuses_skip_and_skip_preflight_before_anything_runs() {
    let env = skipping_env();
    env.wizard(concat!(
        "preflight\n  skip never\n  read mark preflight\n",
        "stage \"a\"\n  skip never\n  read mark a\n",
    ));
    let out = env.run_yes(&["--skip", "a"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(out.text.contains("is `skip never`"), "{}", out.text);
    let out = env.run_yes(&["--skip-preflight"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("the preflight is `skip never`"),
        "{}",
        out.text
    );
    assert!(!env.path("marked-preflight").exists(), "the preflight ran");
}

#[test]
fn skip_preflight_skips_it() {
    let env = skipping_env();
    env.wizard("preflight\n  read mark preflight\nstage \"a\"\n  read mark a\n");
    let out = env.run_yes(&["--skip-preflight"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(!env.path("marked-preflight").exists());
    assert!(env.path("marked-a").exists());
    assert_eq!(env.events_of("stage_skip")[0]["stage"], "preflight");
}

#[test]
fn skipping_a_skip_ends_stage_ends_the_run_with_success() {
    let env = skipping_env();
    env.wizard(concat!(
        "stage \"a\"\n  read mark a\n",
        "stage \"cutover\"\n  skip ends\n  read mark cutover\n",
        "stage \"after\"\n  read mark after\n",
    ));
    let out = env.run_yes(&["--skip", "cutover"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("ended: stage 2 was skipped"),
        "{}",
        out.text
    );
    assert!(env.path("marked-a").exists());
    assert!(!env.path("marked-after").exists());
    assert_eq!(env.events_of("run_end")[0]["ending"], "ended");
    let report = std::fs::read_to_string(env.run_dir().join("report.md")).unwrap();
    assert!(report.contains("**Ended:**"), "{report}");
}

#[test]
fn skip_also_takes_its_targets() {
    let env = skipping_env();
    env.wizard(concat!(
        "stage \"tag\"\n  skip also \"push\"\n  read mark tag\n",
        "stage \"other\"\n  read mark other\n",
        "stage \"push\"\n  read mark push\n",
    ));
    let out = env.run_yes(&["--skip", "tag"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(env.path("marked-other").exists());
    assert!(!env.path("marked-push").exists());
    let skips = env.events_of("stage_skip");
    assert_eq!(skips[1]["stage"], 3);
    assert_eq!(skips[1]["by"], "skip also");
}

#[test]
fn from_takes_earlier_stages_as_done_and_ignores_their_skip_rules() {
    let env = skipping_env();
    env.wizard(concat!(
        "stage \"a\"\n  skip never\n  read mark a\n",
        "stage \"b\"\n  skip ends\n  read mark b\n",
        "stage \"c\"\n  skip also \"e\"\n  read mark c\n",
        "stage \"d\"\n  read mark d\n",
        "stage \"e\"\n  read mark e\n",
    ));
    let out = env.run_yes(&["--from", "d"]);
    assert_eq!(out.code, 0, "{}", out.text);
    for (stage, ran) in [
        ("a", false),
        ("b", false),
        ("c", false),
        ("d", true),
        ("e", true),
    ] {
        assert_eq!(
            env.path(&format!("marked-{stage}")).exists(),
            ran,
            "{stage}"
        );
    }
    let by: Vec<String> = env
        .events_of("stage_skip")
        .iter()
        .map(|e| e["by"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(by, ["--from", "--from", "--from"]);
    let plan = env.run(&["plan", "w.korin"]);
    assert!(plan.text.contains("skip never"), "{}", plan.text);
    let check = env.run(&["check", "w.korin", "--from", "d"]);
    assert_eq!(check.code, 0, "{}", check.text);
}

#[test]
fn a_skipped_ask_takes_its_answer_from_param() {
    let env = skipping_env();
    env.wizard(concat!(
        "stage \"ask\"\n  ask name \"Name?\"\n",
        "stage \"use\"\n  read use {name}\n",
    ));
    for args in [&["--skip", "ask"][..], &["--from", "use"][..]] {
        let mut args = args.to_vec();
        args.extend(["--param", "name=ada"]);
        let out = env.run_yes(&args);
        assert_eq!(out.code, 0, "{args:?}: {}", out.text);
        assert!(out.text.contains("using ada"), "{}", out.text);
        let set = env.events_of("value_set");
        assert_eq!(set[0]["name"], "name");
        assert_eq!(set[0]["by"], "--param");
        std::fs::remove_dir_all(env.path(".korin")).unwrap();
    }
}

#[test]
fn a_skipped_secret_capture_comes_from_the_environment() {
    let env = skipping_env();
    env.script(
        "bin/issue",
        "#!/bin/sh\necho '{\"token\":\"from-the-tool\"}'\n",
    );
    env.script("bin/use-token", "#!/bin/sh\necho \"token length ${#T}\"\n");
    env.wizard(concat!(
        "stage \"issue\"\n  read issue\n    capture secret token = jq .token\n",
        "stage \"use\"\n  read use-token\n    env T={token}\n",
    ));
    for args in [&["--skip", "issue"][..], &["--from", "use"][..]] {
        let out = env.run_yes_env(args, &[("KORIN_SECRET_TOKEN", SECRET)]);
        assert_eq!(out.code, 0, "{args:?}: {}", out.text);
        assert!(
            out.text.contains(&format!("token length {}", SECRET.len())),
            "{}",
            out.text
        );
        assert!(
            env.leaks(SECRET, &out).is_empty(),
            "{:?}",
            env.leaks(SECRET, &out)
        );
        std::fs::remove_dir_all(env.path(".korin")).unwrap();
    }
}

#[test]
fn a_guarded_read_does_not_make_a_dependent() {
    let env = skipping_env();
    env.wizard(concat!(
        "stage \"probe\"\n  read make-id\n    capture tag? = regex /tag=(\\w+)/\n",
        "stage \"use\"\n  when exists tag\n    read use {tag}\n  read mark use\n",
    ));
    let out = env.run_yes(&["--skip", "probe"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(env.path("marked-use").exists());
}

// ---- polls without a live view ----

#[test]
fn a_piped_poll_prints_every_try_once_and_replays_nothing() {
    let env = Env::new();
    env.script(
        "bin/tick",
        "#!/bin/sh\nf=\"$PWD/tick.count\"; n=$(( $(cat \"$f\" 2>/dev/null || echo 0) + 1 )); echo $n > \"$f\"; echo \"n=$n\"\n",
    );
    env.wizard(concat!(
        "stage \"p\"\n",
        "  poll every 1s for 60s\n",
        "    read tick\n",
        "      capture n = regex /n=(\\d+)/\n",
        "    until n == \"3\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    let text = &out.text;
    for n in 1..=3 {
        assert_eq!(
            text.matches(&format!("\n  n={n}\n")).count(),
            1,
            "try {n}: {text}"
        );
        assert_eq!(
            text.matches(&format!("↻ try {n} · ")).count(),
            1,
            "try {n}: {text}"
        );
    }
    assert_eq!(text.matches("$ tick").count(), 3, "{text}");
    assert!(!text.contains("↻ try 1 · 0s  "), "{text}");
    assert!(text.contains("↻ matched after 3 tries"), "{text}");
    // Each try's lines come under its own header.
    let first = text.find("↻ try 1 · ").unwrap();
    let second = text.find("↻ try 2 · ").unwrap();
    assert!(text[first..second].contains("n=1"), "{text}");
}

#[test]
fn say_lines_start_with_a_bar_and_their_mark() {
    let env = Env::new();
    env.wizard(concat!(
        "stage \"a\"\n",
        "  note \"line one\\nline two\"\n",
        "  warn \"careful\"\n",
        "  record \"kept\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("  ▌ line one\n  ▌ line two\n"),
        "{}",
        out.text
    );
    assert!(out.text.contains("  ▌⚠ careful\n"), "{}", out.text);
    assert!(out.text.contains("  ▌✓ kept\n"), "{}", out.text);
}

#[test]
fn a_piped_run_tags_a_command_on_a_line_of_its_own_unless_it_exits_0() {
    let env = Env::new();
    env.script("bin/gone", "#!/bin/sh\necho nope\nexit 1\n");
    env.wizard("stage \"a\"\n  read echo hi\n  read gone\n    expect missing = exit 1\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(
        out.text.contains("$ echo hi\n  hi\n$ gone\n  nope\n"),
        "{}",
        out.text
    );
    assert!(out.text.contains("  · exit 1 (expected)\n"), "{}", out.text);
}

#[test]
fn a_retry_stage_without_a_terminal_fails_with_no_prompt() {
    let env = Env::new();
    env.script("bin/fails", "#!/bin/sh\nexit 3\n");
    env.wizard("stage \"a\"\n  retry\n  read fails\n");
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(!out.text.contains("retry"), "{}", out.text);
    assert!(env.events_of("stage_retry").is_empty());
}

// ---- values in capture filters ----

fn capture_value(env: &Env, name: &str) -> serde_json::Value {
    env.events_of("capture")
        .into_iter()
        .find(|e| e["name"] == name)
        .unwrap_or_else(|| panic!("no capture event for {name}"))["value"]
        .clone()
}

#[test]
fn a_jq_filter_uses_korin_values_as_variables() {
    let env = Env::new();
    env.script(
        "bin/clusters",
        "#!/bin/sh\necho '[{\"id\":\"a\",\"status\":\"up\"},{\"id\":\"b\",\"status\":\"creating\"}]'\n",
    );
    env.script("bin/doc", "#!/bin/sh\necho '{\"keep\":[\"a\"]}'\n");
    env.wizard(concat!(
        "param cluster = \"b\"\n",
        "stage \"a\"\n",
        "  read clusters\n",
        "    capture status = jq .[] | select(.id == $cluster) | .status\n",
        "    capture ids = jq list .[].id\n",
        "  read doc\n",
        "    capture keep = jq json .keep\n",
        "  read clusters\n",
        "    capture kept = jq list .[] | select(.id as $x | $ids | index($x)) | select([.id] | inside($keep)) | .id\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_eq!(capture_value(&env, "status"), "creating");
    assert_eq!(capture_value(&env, "kept"), serde_json::json!(["a"]));
}

#[test]
fn a_stage_whose_filter_reads_a_skipped_value_is_a_dependent() {
    let env = skipping_env();
    env.script("bin/rows", "#!/bin/sh\necho '[{\"id\":\"id-7\"}]'\n");
    env.wizard(concat!(
        "stage \"make\"\n",
        "  read make-id\n",
        "    capture id = text\n",
        "stage \"use\"\n",
        "  read rows\n",
        "    capture found = jq .[] | select(.id == $id) | .id\n",
    ));
    let out = env.run_yes(&["--skip", "make"]);
    assert_eq!(out.code, 1, "{}", out.text);
    assert!(
        out.text.contains("stage 2 \"use\" reads `id`"),
        "{}",
        out.text
    );
}

#[test]
fn a_regex_matches_a_korin_value_as_literal_text() {
    let env = Env::new();
    env.script("bin/pods", "#!/bin/sh\necho 'webxv2-abc web.v2-xyz'\n");
    env.wizard(concat!(
        "param app = \"web.v2\"\n",
        "stage \"a\"\n",
        "  read pods\n",
        "    expect found = stdout ~ /{app}-xyz/\n",
        "  when found\n",
        "    note \"found it\"\n",
        "  read pods\n",
        "    capture pod = regex /({app}-[a-z]{3})/\n",
        "  when pod ~ /^{app}/\n",
        "    note \"starts with the app\"\n",
    ));
    let out = env.run_yes(&[]);
    assert_eq!(out.code, 0, "{}", out.text);
    // The `.` in the value matches only a `.`, so `webxv2-abc` is not the pod.
    assert_eq!(capture_value(&env, "pod"), "web.v2-xyz");
    let said: Vec<String> = env
        .events_of("say")
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(said, ["found it", "starts with the app"], "{}", out.text);
}

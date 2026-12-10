//! `korin trust`: granting, revoking and listing trust, the store's safety rules, and what a
//! run without a terminal makes of a trusted wizard. Runs in a terminal are in tests/pty.rs.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Dir(tempfile::TempDir);

struct Out {
    code: i32,
    text: String,
}

impl Dir {
    fn new() -> Self {
        let dir = Self(tempfile::tempdir().unwrap());
        std::fs::create_dir_all(dir.path("bin")).unwrap();
        dir
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn script(&self, rel: &str, body: &str) {
        self.write(rel, &format!("#!/bin/sh\n{body}\n"));
        std::fs::set_permissions(self.path(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn wizard(&self, name: &str, body: &str) {
        self.write(name, &format!("korin 1\ntitle \"t\"\n{body}"));
    }

    /// korin with the store under `state`, unless `env` says otherwise.
    fn korin(&self, args: &[&str], env: &[(&str, Option<&str>)]) -> Out {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_korin"));
        cmd.args(args)
            .current_dir(self.0.path())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("KORIN_CONFIG", "/nonexistent/korin/config.kdl")
            .env("KORIN_STATE", self.path("state"))
            .stdin(Stdio::null());
        for (key, value) in env {
            match value {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            };
        }
        let out = cmd.output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    }

    fn trust(&self, args: &[&str]) -> Out {
        let mut all = vec!["trust"];
        all.extend_from_slice(args);
        self.korin(&all, &[])
    }
}

const WIZARD: &str = "use \"./lib/m.korin\"\nstage \"a\"\n  script mutate ./go.sh\n  script read helper\n  mutate tool\n  read ./look.sh\n";

fn setup() -> Dir {
    let dir = Dir::new();
    dir.wizard("w.korin", WIZARD);
    dir.write("lib/m.korin", "define noop()\n  note \"x\"\n");
    dir.script("go.sh", "echo go");
    dir.script("bin/helper", "echo help");
    dir.script("bin/tool", "echo tool");
    dir.script("look.sh", "echo look");
    dir
}

fn status(dir: &Dir) -> String {
    let out = dir.trust(&["--list"]);
    assert_eq!(out.code, 0, "{}", out.text);
    out.text
}

#[test]
fn trust_grants_lists_and_revokes() {
    let dir = setup();
    assert!(status(&dir).contains("no wizard is trusted"));
    let out = dir.trust(&["w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("is trusted"), "{}", out.text);
    assert!(status(&dir).contains("current"), "{}", status(&dir));
    // The store and its directory are the user's own.
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.path("state")), 0o700);
    assert_eq!(mode(&dir.path("state/trust.kdl")), 0o600);

    let out = dir.trust(&["--revoke", "w.korin"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("no longer trusted"), "{}", out.text);
    assert!(status(&dir).contains("no wizard is trusted"));
}

/// A change made after `korin trust`: what it is, how to make it, and whether it drops trust.
type Change = (&'static str, fn(&Dir), bool);

#[test]
fn an_edit_to_the_wizard_or_an_executable_it_hashes_makes_trust_stale() {
    // Each change, made after `korin trust`, and whether it drops trust.
    let changes: [Change; 6] = [
        (
            "the wizard",
            |d| d.wizard("w.korin", &format!("{WIZARD}  note \"x\"\n")),
            true,
        ),
        (
            "an import",
            |d| d.write("lib/m.korin", "define noop()\n  note \"y\"\n"),
            true,
        ),
        (
            "a script by path",
            |d| d.script("go.sh", "echo changed"),
            true,
        ),
        (
            "a script on PATH",
            |d| d.script("bin/helper", "echo changed"),
            true,
        ),
        (
            "an executable by path",
            |d| d.script("look.sh", "echo changed"),
            true,
        ),
        (
            "an executable on PATH",
            |d| d.script("bin/tool", "echo changed"),
            false,
        ),
    ];
    for (what, change, drops) in changes {
        let dir = setup();
        assert_eq!(dir.trust(&["w.korin"]).code, 0);
        change(&dir);
        let listed = status(&dir);
        assert_eq!(listed.contains("stale"), drops, "{what}: {listed}");
    }
}

#[test]
fn an_unused_import_is_part_of_the_manifest() {
    let dir = setup();
    dir.write("lib/unused.korin", "define other()\n  note \"a\"\n");
    dir.wizard("w.korin", &format!("use \"./lib/unused.korin\"\n{WIZARD}"));
    assert_eq!(dir.trust(&["w.korin"]).code, 0);
    dir.write("lib/unused.korin", "define other()\n  note \"b\"\n");
    assert!(status(&dir).contains("stale"), "{}", status(&dir));
}

#[test]
fn trust_never_refuses_and_ignores_a_stored_entry() {
    let dir = setup();
    assert_eq!(dir.trust(&["w.korin"]).code, 0);
    dir.write(
        "w.korin",
        &format!("korin 1\ntitle \"t\"\ntrust never\n{WIZARD}"),
    );
    let out = dir.trust(&["w.korin"]);
    assert_eq!(out.code, 2, "{}", out.text);
    assert!(out.text.contains("trust never"), "{}", out.text);
    assert!(status(&dir).contains("ignored"), "{}", status(&dir));
}

#[test]
fn an_unsafe_or_broken_store_trusts_nothing() {
    let dir = setup();
    assert_eq!(dir.trust(&["w.korin"]).code, 0);
    // Others may write to the directory.
    std::fs::set_permissions(dir.path("state"), std::fs::Permissions::from_mode(0o777)).unwrap();
    let out = dir.trust(&["--list"]);
    assert_eq!(out.code, 2, "{}", out.text);
    assert!(out.text.contains("others may write"), "{}", out.text);
    let out = dir.trust(&["w.korin"]);
    assert_eq!(out.code, 2, "{}", out.text);
    std::fs::set_permissions(dir.path("state"), std::fs::Permissions::from_mode(0o700)).unwrap();
    // Others may write to the store.
    let store = dir.path("state/trust.kdl");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o620)).unwrap();
    assert_eq!(dir.trust(&["--list"]).code, 2);
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o600)).unwrap();
    // A store that is not a trust file is never overwritten.
    std::fs::write(&store, "not { kdl").unwrap();
    let out = dir.trust(&["w.korin"]);
    assert_eq!(out.code, 2, "{}", out.text);
    assert_eq!(std::fs::read_to_string(&store).unwrap(), "not { kdl");
}

#[test]
fn the_store_needs_an_absolute_home() {
    let dir = setup();
    let out = dir.korin(
        &["trust", "w.korin"],
        &[
            ("KORIN_STATE", None),
            ("XDG_STATE_HOME", Some("relative/state")),
            ("HOME", Some("")),
        ],
    );
    assert_eq!(out.code, 2, "{}", out.text);
    assert!(out.text.contains("no absolute"), "{}", out.text);
    // A relative XDG_STATE_HOME falls back to HOME.
    let home = dir.path("home");
    let out = dir.korin(
        &["trust", "w.korin"],
        &[
            ("KORIN_STATE", None),
            ("XDG_STATE_HOME", Some("relative/state")),
            ("HOME", Some(home.to_str().unwrap())),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(home.join(".local/state/korin/trust.kdl").exists());
    assert!(!dir.path("relative").exists());
}

#[test]
fn grants_at_once_all_land() {
    let dir = Dir::new();
    for n in 0..8 {
        dir.wizard(&format!("w{n}.korin"), "stage \"a\"\n  read true\n");
    }
    let children: Vec<_> = (0..8)
        .map(|n| {
            Command::new(env!("CARGO_BIN_EXE_korin"))
                .args(["trust", &format!("w{n}.korin")])
                .current_dir(dir.0.path())
                .env("KORIN_CONFIG", "/nonexistent/korin/config.kdl")
                .env("KORIN_STATE", dir.path("state"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let listed = status(&dir);
    assert_eq!(listed.matches("current").count(), 8, "{listed}");
}

#[test]
fn a_run_without_a_terminal_never_uses_trust() {
    let dir = setup();
    dir.wizard(
        "u.korin",
        "unattended allowed\nstage \"a\"\n  mutate tool\n",
    );
    assert_eq!(dir.trust(&["u.korin"]).code, 0);
    let out = dir.korin(&["run", "u.korin"], &[]);
    assert_eq!(out.code, 1, "{}", out.text);
    let out = dir.korin(&["run", "u.korin", "--yes"], &[]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(!out.text.contains("trusted"), "{}", out.text);
}

#[test]
fn a_path_with_control_characters_prints_escaped() {
    let dir = Dir::new();
    let name = "w\u{1b}[31m.korin";
    dir.wizard(name, "stage \"a\"\n  read true\n");
    let out = dir.trust(&[name]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(!out.text.contains('\u{1b}'), "{:?}", out.text);
    let listed = status(&dir);
    assert!(!listed.contains('\u{1b}'), "{listed:?}");
    assert!(listed.contains("current"), "{listed:?}");
}

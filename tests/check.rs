//! `korin check` rules. Each test compiles a small wizard and snapshots its diagnostics.

use std::fmt::Write as _;
use std::path::Path;

use korin::compile::compile_path;
use korin::diag::Diag;

/// Writes `files` into a temp dir and compiles `main.korin`. Returns one line per diagnostic.
fn check(files: &[(&str, &str)]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let result = compile_path(&root.join("main.korin"));
    let diags = match &result {
        Ok((_, warnings)) => warnings.clone(),
        Err(diags) => diags.clone(),
    };
    let prefix = format!("{}/", root.display());
    let mut lines: Vec<String> = diags
        .iter()
        .map(|d: &Diag| {
            let kind = if d.is_error() { "error" } else { "warning" };
            format!("{kind} {}", d.short().replace(&prefix, ""))
        })
        .collect();
    if lines.is_empty() {
        lines.push("ok".into());
    }
    lines.join("\n")
}

fn wizard(body: &str) -> String {
    check(&[("main.korin", &format!("korin 1\ntitle \"t\"\n{body}"))])
}

fn from(body: &str, stage: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.korin");
    std::fs::write(&path, format!("korin 1\ntitle \"t\"\n{body}")).unwrap();
    let (program, _) = compile_path(&path).unwrap();
    let prefix = format!("{}/", dir.path().display());
    match korin::run::resolve_from(&program, stage) {
        Ok(n) => std::iter::once(format!("ok {n}"))
            .chain(
                korin::run::from_warnings(&program, n)
                    .iter()
                    .map(|d| format!("  warning {}", d.short().replace(&prefix, ""))),
            )
            .collect::<Vec<_>>()
            .join("\n"),
        Err(diag) => diag.short().replace(&prefix, ""),
    }
}

#[test]
fn intro_example_is_valid() {
    let (program, warnings) = compile_path(Path::new("examples/intro/intro.korin")).unwrap();
    assert!(warnings.is_empty());
    insta::assert_snapshot!(korin::render::plan(&program, korin::render::DEFAULT_WIDTH));
}

#[test]
fn guarded_expect_captures() {
    insta::assert_snapshot!(wizard(concat!(
        "use aws\n",
        "stage \"a\"\n",
        "  aws.ssm_get(/x) as prev\n",
        "  note \"unguarded {prev.value}\"\n",
        "  when not prev.missing\n",
        "    note \"guarded {prev.value}\"\n",
        "  when prev.missing\n",
        "    note \"wrong guard {prev.value}\"\n",
        "  assert not prev.missing and prev.value == \"x\" else \"short-circuit guard\"\n",
    )));
}

#[test]
fn on_expect_and_optional_captures() {
    insta::assert_snapshot!(wizard(concat!(
        "stage \"a\"\n",
        "  read tool\n",
        "    expect gone = exit 3\n",
        "    capture why = text on gone\n",
        "    capture maybe? = jq .x\n",
        "  note \"{why}\"\n",
        "  when gone\n",
        "    note \"{why}\"\n",
        "  when not gone\n",
        "    note \"{maybe}\"\n",
        "    when exists maybe\n",
        "      note \"{maybe}\"\n",
    )));
}

#[test]
fn type_rules() {
    insta::assert_snapshot!(wizard(concat!(
        "param p required\n",
        "stage \"a\"\n",
        "  read tool\n",
        "    capture xs = jq list .[]\n",
        "    capture doc = jq json .\n",
        "    expect o = exit 1\n",
        "  when not o\n",
        "    read tool {xs}\n",
        "    read tool {xs...}\n",
        "    read tool --ids={xs...}\n",
        "    read tool {p...}\n",
        "    note \"{xs}\"\n",
        "    read tool {o}\n",
        "    when p\n",
        "      note \"x\"\n",
        "    each x in p\n",
        "      note \"x\"\n",
        "    each x in xs\n",
        "      read tool {x} {doc}\n",
        "    assert xs == \"a\" else \"lists do not compare\"\n",
        "    assert exists p else \"p is not optional\"\n",
        "    read tool {doc.field}\n",
    )));
}

#[test]
fn names_scopes_and_redefinition() {
    insta::assert_snapshot!(wizard(concat!(
        "param p required\n",
        "stage \"a\"\n",
        "  read tool {nope}\n",
        "  read tool\n",
        "    capture p = text\n",
        "  each f in [\"a\", \"b\"]\n",
        "    read tool {f}\n",
        "      capture inner = text\n",
        "  note \"{inner}\"\n",
        "  note \"{korin.out}\"\n",
        "stage \"a\"\n",
        "  note \"duplicate title\"\n",
    )));
}

#[test]
fn secrets() {
    insta::assert_snapshot!(wizard(concat!(
        "param pw secret\n",
        "stage \"a\"\n",
        "  read tool\n",
        "    env PGPASSWORD={pw}\n",
        "    capture secret token = jq .token\n",
        "    capture other = jq .other\n",
        "    capture secret f = file ./out.json text\n",
        "    capture secret g = file {korin.out}/out.json text\n",
        "  note \"{token}\"\n",
        "  confirm \"use {pw}?\"\n",
        "  interactive nvim {pw}\n",
        "  read tool {other}\n",
    )));
}

#[test]
fn executables_and_allow() {
    insta::assert_snapshot!(check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "allow git, ./scripts/ok.sh\n",
                "use \"./lib/m.korin\"\n",
                "param tool required\n",
                "stage \"a\"\n",
                "  read git status\n",
                "  read aws sts get-caller-identity\n",
                "  read {tool} --version\n",
                "  script read ./scripts/ok.sh\n",
                "  script read ./scripts/other.sh\n",
                "  m.run(git)\n",
                "  m.run(rm)\n",
            ),
        ),
        ("lib/m.korin", "define run(exe)\n  read {exe} --version\n"),
    ]));
}

#[test]
fn unattended_and_interactive_rules() {
    insta::assert_snapshot!(wizard(concat!(
        "unattended allowed\n",
        "stage \"a\"\n",
        "  confirm \"go?\"\n",
        "  interactive nvim x\n",
        "    timeout 5m\n",
    )));
}

#[test]
fn templates_hygiene_and_errors() {
    insta::assert_snapshot!(check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "use rds\n",
                "use \"./lib/m.korin\"\n",
                "stage \"a\"\n",
                "  rds.cluster(one) as src\n",
                "  rds.cluster(two) as dst\n",
                "  assert src.status == dst.status else \"{src.status} vs {dst.status}\"\n",
                "  rds.cluster(three) as src\n",
                "  rds.cluster(four)\n",
                "  rds.nope(x)\n",
                "  rds.cluster(a, b) as c\n",
                "  nope.x()\n",
                "  note \"{src.private}\"\n",
                "  m.loop()\n",
                "  m.bad_export() as b\n",
            ),
        ),
        (
            "lib/m.korin",
            concat!(
                "define loop()\n  m2.back()\n",
                "define bad_export()\n  exports ghost\n  read tool\n",
                "use \"./m2.korin\"\n",
            ),
        ),
        (
            "lib/m2.korin",
            "use \"./m.korin\"\ndefine back()\n  m.loop()\n"
        ),
    ]));
}

#[test]
fn two_calls_do_not_collide() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.korin");
    std::fs::write(
        &path,
        "korin 1\ntitle \"t\"\nuse rds\nstage \"a\"\n  rds.cluster(one) as src\n  rds.cluster(two) as dst\n",
    )
    .unwrap();
    let (program, _) = compile_path(&path).unwrap();
    let names: Vec<&str> = program.syms.iter().map(|s| s.name.as_str()).collect();
    assert!(
        names.contains(&"src.status") && names.contains(&"dst.status"),
        "{names:?}"
    );
    let src = names.iter().position(|n| *n == "src.status").unwrap();
    let dst = names.iter().position(|n| *n == "dst.status").unwrap();
    assert_ne!(src, dst);
}

#[test]
fn from_asks_for_every_runtime_binding() {
    let expect_only = concat!(
        "stage \"probe\"\n",
        "  read tool\n",
        "    expect missing = exit 1\n",
        "stage \"fix\"\n",
        "  when missing\n",
        "    mutate tool create\n",
    );
    let ask_only = concat!(
        "stage \"ask\"\n",
        "  ask name \"Name?\"\n",
        "stage \"use\"\n",
        "  mutate tool {name}\n",
    );
    let exported_expect = concat!(
        "use aws\n",
        "stage \"probe\"\n",
        "  aws.ssm_get(/x) as prev\n",
        "stage \"use\"\n",
        "  when prev.missing\n",
        "    mutate tool create\n",
    );
    let params_only = concat!(
        "param p required\n",
        "stage \"one\"\n",
        "  read tool {p}\n",
        "stage \"two\"\n",
        "  mutate tool {p}\n",
    );
    insta::assert_snapshot!(
        [
            from(expect_only, "fix"),
            from(ask_only, "2"),
            from(exported_expect, "use"),
            from(params_only, "two"),
            from(params_only, "nope"),
        ]
        .join("\n")
    );
}

#[test]
fn bad_jq_and_regex() {
    insta::assert_snapshot!(wizard(concat!(
        "stage \"a\"\n",
        "  read tool\n",
        "    capture a = jq .a |\n",
        "    capture b = regex /no group/\n",
        "    capture c = regex /(unclosed/\n",
        "    expect d = stderr ~ /[/\n",
    )));
}

#[test]
fn review_fix_rules() {
    insta::assert_snapshot!(check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "use \"./lib/m.korin\"\n",
                "param pw secret\n",
                "param conn = \"postgres://app:{pw}@db\"\n",
                "stage \"a\"\n",
                "  interactive psql {conn}\n",
                "  poll every 1s for 5s\n",
                "    mutate tool restart\n",
                "    confirm \"again?\"\n",
                "    read tool status\n",
                "      capture s = text\n",
                "    until s == \"ok\"\n",
                "  read tool\n",
                "    capture secret t = file {korin.out}/../escape text\n",
                "  m.show({korin.out})\n",
            ),
        ),
        ("lib/m.korin", "define show(p)\n  note \"path {p}\"\n"),
    ]));
}

#[test]
fn interactive_inside_when_makes_a_stage_mutating() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.korin");
    std::fs::write(
        &path,
        concat!(
            "korin 1\ntitle \"t\"\ngates mutating\n",
            "stage \"a\"\n",
            "  read tool\n",
            "    expect missing = exit 1\n",
            "  when missing\n",
            "    interactive nvim notes.md\n",
            "stage \"b\"\n",
            "  read tool\n",
        ),
    )
    .unwrap();
    let (program, _) = compile_path(&path).unwrap();
    assert!(program.stages[0].mutating);
    assert!(!program.stages[1].mutating);
    let plan = korin::render::plan(&program, korin::render::DEFAULT_WIDTH);
    let tags: Vec<&str> = plan
        .lines()
        .skip_while(|l| !l.starts_with("━━ Stage"))
        .filter(|l| l.ends_with("from start"))
        .collect();
    assert!(tags[0].starts_with("  mutating, gate;"), "{plan}");
    assert!(tags[1].starts_with("  read-only, no gate;"), "{plan}");
}

#[test]
fn secret_file_captures_stay_inside_the_scratch_directory() {
    insta::assert_snapshot!(wizard(concat!(
        "param name required\n",
        "stage \"a\"\n",
        "  read tool\n",
        "    capture secret a = file {korin.out}-outside text\n",
        "    capture secret b = file {korin.out}/{name} text\n",
        "    capture secret c = file {korin.out}/ text\n",
        "    capture secret d = file {korin.out}/ok.txt text\n",
    )));
}

#[test]
fn rendered_conditions_keep_their_grouping() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.korin");
    std::fs::write(
        &path,
        concat!(
            "korin 1\ntitle \"t\"\n",
            "stage \"a\"\n",
            "  read tool\n",
            "    expect a = exit 1\n",
            "    expect b = exit 2\n",
            "  when not (a or b)\n",
            "    note \"x\"\n",
            "  when (a or b) and not a\n",
            "    note \"y\"\n",
        ),
    )
    .unwrap();
    let (program, _) = compile_path(&path).unwrap();
    let plan = korin::render::plan(&program, korin::render::DEFAULT_WIDTH);
    assert!(plan.contains("when not (a or b)"), "{plan}");
    assert!(plan.contains("when (a or b) and not a"), "{plan}");
}

#[test]
fn a_guide_only_reads() {
    insta::assert_snapshot!(check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "mode guide\n",
                "use \"./lib/m.korin\"\n",
                "stage \"a\"\n",
                "  read git status\n",
                "  script read ./scripts/look.sh\n",
                "  interactive nvim notes.md\n",
                "  note \"looked\"\n",
                "  mutate git push\n",
                "  each f in [\"a\"]\n",
                "    script mutate ./scripts/fix.sh\n",
                "  m.look()\n",
                "  m.change()\n",
            ),
        ),
        (
            "lib/m.korin",
            concat!(
                "define look()\n  read git log\n",
                "define change()\n  read git status\n  mutate git commit\n",
            ),
        ),
    ]));
}

#[test]
fn a_guide_has_no_gates_and_mode_takes_two_words() {
    insta::assert_snapshot!(wizard(concat!(
        "mode guide\n",
        "gates mutating\n",
        "stage \"a\"\n",
        "  read git status\n",
    )));
    insta::assert_snapshot!(wizard(concat!(
        "mode tour\n",
        "stage \"a\"\n",
        "  read git status\n",
    )));
    assert_eq!(
        wizard("mode stepwise\nstage \"a\"\n  mutate git push\n"),
        "ok"
    );
}

#[test]
fn a_preflight_only_reads_even_through_a_template() {
    let out = check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "use \"./lib/m.korin\"\n",
                "preflight\n",
                "  read git status\n",
                "  interactive nvim notes.md\n",
                "  ask who \"Who?\"\n",
                "  confirm \"Go on?\"\n",
                "  mutate git push\n",
                "  m.change()\n",
                "stage \"a\"\n",
                "  mutate git push\n",
            ),
        ),
        (
            "lib/m.korin",
            "define change()\n  read git status\n  script mutate ./fix.sh\n",
        ),
    ]);
    assert!(
        out.contains("a preflight only reads, so it cannot contain `mutate`"),
        "{out}"
    );
    assert!(
        out.contains("`m.change()` runs `script mutate`, and a preflight only reads")
            || out.contains("runs `script mutate`, and a preflight only reads"),
        "{out}"
    );
    // Only those two: interactive, ask and confirm are allowed, and stages may mutate.
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn preflight_values_never_block_from() {
    let body = concat!(
        "preflight\n",
        "  read aws sts get-caller-identity\n",
        "    capture account = jq .Account\n",
        "stage \"a\"\n",
        "  read true\n",
        "stage \"b\"\n",
        "  note \"{account}\"\n",
    );
    assert_eq!(from(body, "b"), "ok 2");
}

#[test]
fn skip_lines_name_later_stages_that_can_be_skipped() {
    let out = wizard(concat!(
        "stage \"a\"\n  skip also \"nope\", \"a\", \"c\"\n  read true\n",
        "stage \"b\"\n  skip also \"a\"\n  read true\n",
        "stage \"c\"\n  skip never\n  read true\n",
        "stage \"d\"\n  skip ends\n  read true\n",
    ));
    assert!(out.contains("no stage is titled \"nope\""), "{out}");
    assert!(out.contains("`skip also` names this stage itself"), "{out}");
    assert!(
        out.contains("`skip also` names stage 1, which runs before this one"),
        "{out}"
    );
    assert!(
        out.contains("stage 3 \"c\" is `skip never`, so `skip also` cannot skip it"),
        "{out}"
    );
    assert_eq!(out.lines().count(), 4, "{out}");
}

#[test]
fn a_jq_filter_names_korin_values_as_variables() {
    let ok = wizard(concat!(
        "param want = \"b\"\n",
        "stage \"s\"\n",
        "  read tool\n",
        "    capture x = jq .[] | select(.id == $want) | . as $row | $row.n\n",
    ));
    assert_eq!(ok, "ok");
    let unknown =
        wizard("stage \"s\"\n  read tool\n    capture x = jq .[] | select(.id == $nope)\n");
    assert!(unknown.contains("$nope"), "{unknown}");
    let typo = wizard(concat!(
        "param want = \"b\"\n",
        "stage \"s\"\n  read tool\n    capture x = jq .[] | select(.id == $wantt)\n",
    ));
    assert!(typo.contains("$wantt"), "{typo}");
    let early = wizard(concat!(
        "stage \"s\"\n",
        "  read tool\n",
        "    capture x = jq .[] | select(.id == $later)\n",
        "  read tool\n",
        "    capture later = text\n",
    ));
    assert!(early.contains("error"), "{early}");
}

#[test]
fn a_regex_names_korin_values_in_braces_and_keeps_counts() {
    let ok = wizard(concat!(
        "param app = \"web\"\n",
        "stage \"s\"\n",
        "  read tool\n",
        "    capture x = regex /({app}-a{2,3}) \\{app\\}/\n",
    ));
    assert_eq!(ok, "ok");
    let unknown = wizard("stage \"s\"\n  read tool\n    capture x = regex /({nope})/\n");
    assert!(unknown.contains("unknown name `nope`"), "{unknown}");
    let list = wizard(concat!(
        "stage \"s\"\n",
        "  read tool\n",
        "    capture xs = lines\n",
        "  read tool\n",
        "    expect a = stdout ~ /{xs}/\n",
    ));
    assert!(list.contains("list"), "{list}");
}

/// Each case's diagnostics under its label, for one snapshot of several wizards.
fn cases(cases: &[(&str, String)]) -> String {
    cases.iter().fold(String::new(), |mut text, (label, out)| {
        let _ = writeln!(text, "# {label}\n{out}");
        text
    })
}

#[test]
fn a_gate_line_names_only_values_from_before_its_stage() {
    let ok = wizard(concat!(
        "param tag required\n",
        "stage \"look\"\n  read git rev-parse HEAD\n    capture sha = text\n",
        "stage \"ship\"\n  gate \"Ship {tag} at {sha}?\"\n  mutate git push origin {tag}\n",
    ));
    assert_eq!(ok, "ok");
    insta::assert_snapshot!(cases(&[
        (
            "a value the stage itself sets",
            wizard(concat!(
                "stage \"ship\"\n  retry\n  gate \"Push {sha}?\"\n",
                "  read git rev-parse HEAD\n    capture sha = text\n",
                "  mutate git push origin {sha}\n",
            )),
        ),
        (
            "an unknown name",
            wizard("stage \"a\"\n  gate \"{nope}?\"\n  mutate true\n"),
        ),
        (
            "two gate lines",
            wizard("stage \"a\"\n  gate \"one?\"\n  gate \"two?\"\n  mutate true\n"),
        ),
        (
            "a gate line after the steps",
            wizard("stage \"a\"\n  mutate true\n  gate \"late?\"\n"),
        ),
    ]));
}

#[test]
fn a_gate_line_needs_a_stage_with_a_gate() {
    insta::assert_snapshot!(cases(&[
        (
            "read-only stages under gates mutating",
            wizard(concat!(
                "gates mutating\n",
                "preflight\n  gate \"Look?\"\n  read true\n",
                "stage \"look\"\n  gate \"Look?\"\n  read true\n",
                "stage \"change\"\n  gate \"Change?\"\n  mutate true\n",
            )),
        ),
        (
            "a guide",
            wizard("mode guide\nstage \"look\"\n  gate \"Look?\"\n  read true\n"),
        ),
    ]));
    // Under `gates all` every stage has a gate, read-only or not.
    assert_eq!(
        wizard("stage \"look\"\n  gate \"Look?\"\n  read true\n"),
        "ok"
    );
}

#[test]
fn a_gate_line_counts_as_a_use_for_from() {
    let body = concat!(
        "stage \"look\"\n  read git rev-parse HEAD\n    capture sha = text\n",
        "stage \"ship\"\n  gate \"Ship {sha}?\"\n  mutate true\n",
    );
    insta::assert_snapshot!(from(body, "ship"));
}

#[test]
fn a_confirm_that_repeats_the_gate_warns() {
    insta::assert_snapshot!(cases(&[
        (
            "only the confirm right after the gate warns",
            wizard(concat!(
                "gates mutating\n",
                "stage \"a\"\n  note \"about to push\"\n  confirm \"Push?\"\n  mutate true\n",
                "stage \"b\"\n  read true\n  confirm \"Looks right?\"\n  mutate true\n",
                "stage \"c\"\n  confirm \"Read?\"\n  read true\n",
            )),
        ),
        (
            "a read-only stage under gates all",
            wizard("stage \"a\"\n  confirm \"Sure?\"\n  read true\n"),
        ),
    ]));
}

#[test]
fn env_values_are_read_only_in_conditions() {
    let ok = wizard(concat!(
        "stage \"a\"\n",
        "  assert env.API_URL ~ /^https:/ else \"not https\"\n",
        "  assert exists env.HOME or env.CI == \"true\" else \"odd\"\n",
        "  when env.STAGE in [\"dev\", \"staging\"]\n    note \"pre-prod\"\n",
        "  poll every 1s for 5s\n    read true\n    until env.READY == \"1\"\n    fail env.READY == \"x\"\n",
    ));
    assert_eq!(ok, "ok");
    insta::assert_snapshot!(wizard(concat!(
        "stage \"a\"\n",
        "  note \"url {env.API_URL}\"\n",
        "  read echo {env.API_URL}\n",
        "    env X={env.API_URL}\n",
        "  each x in [env.A]\n    read echo {x}\n",
        "  assert env.KORIN_SECRET_TOKEN == \"\" else \"no\"\n",
        "  assert env.A.B == \"\" else \"no\"\n",
    )));
}

#[test]
fn env_is_reserved_as_an_import_or_alias_name() {
    let lib = "define t()\n  exports x\n  read echo hi\n    capture x = text\n";
    insta::assert_snapshot!(cases(&[
        (
            "an import named by its file",
            check(&[
                (
                    "main.korin",
                    "korin 1\ntitle \"t\"\nuse \"./env.korin\"\nstage \"a\"\n  note \"x\"\n",
                ),
                ("env.korin", lib),
            ]),
        ),
        (
            "a template call's alias",
            check(&[
                (
                    "main.korin",
                    "korin 1\ntitle \"t\"\nuse \"./env.korin\" as config\nstage \"a\"\n  config.t() as env\n",
                ),
                ("env.korin", lib),
            ]),
        ),
    ]));
    let out = check(&[
        (
            "main.korin",
            "korin 1\ntitle \"t\"\nuse \"./env.korin\" as config\nstage \"a\"\n  config.t() as c\n  note \"{c.x}\"\n",
        ),
        ("env.korin", lib),
    ]);
    assert_eq!(out, "ok");
}

#[test]
fn a_bare_env_is_an_ordinary_name() {
    let out = wizard(
        "param env = \"dev\"\nstage \"a\"\n  assert env == \"dev\" else \"{env}\"\n  read echo {env}\n",
    );
    assert_eq!(out, "ok");
}

#[test]
fn env_file_lines_go_in_the_header_or_before_a_stages_steps() {
    assert_eq!(
        wizard("env file \".env\"\nstage \"a\"\n  env file \"../b.env\"\n  read true\n"),
        "ok"
    );
    insta::assert_snapshot!(cases(&[
        (
            "after the steps",
            wizard("stage \"a\"\n  read true\n  env file \".env\"\n"),
        ),
        (
            "an option line as a step",
            wizard("stage \"a\"\n  env X=1\n  read true\n"),
        ),
        (
            "at the top level after a stage",
            wizard("stage \"a\"\n  read true\nenv file \".env\"\n"),
        ),
    ]));
}

#[test]
fn check_steps_stay_out_of_unattended_runs_preflights_and_polls() {
    insta::assert_snapshot!(check(&[
        (
            "main.korin",
            concat!(
                "korin 1\ntitle \"t\"\n",
                "use \"./lib/qa.korin\"\n",
                "preflight\n",
                "  check \"in the preflight\"\n",
                "  qa.look()\n",
                "stage \"a\"\n",
                "  poll every 1s for 5s\n",
                "    read true\n",
                "    check \"in a poll\"\n",
                "    qa.look()\n",
                "    until 1 == 1\n",
            ),
        ),
        ("lib/qa.korin", "define look()\n  check \"in a template\"\n"),
    ]));
    insta::assert_snapshot!(wizard(concat!(
        "unattended allowed\n",
        "stage \"a\"\n",
        "  check \"by hand\"\n",
    )));
}

#[test]
fn check_lines_come_once_each_in_order() {
    insta::assert_snapshot!(wizard(concat!(
        "stage \"a\"\n",
        "  check \"title only\"\n",
        "  check \"all three\"\n",
        "    action \"do\"\n",
        "    look \"see\"\n",
        "    criteria \"pass when\"\n",
        "  check \"out of order\"\n",
        "    look \"see\"\n",
        "    action \"do\"\n",
        "  check \"twice\"\n",
        "    look \"see\"\n",
        "    look \"again\"\n",
        "  check \"a step under it\"\n",
        "    read true\n",
        "  look \"alone\"\n",
    )));
}

#[test]
fn a_guide_may_hold_a_check() {
    assert_eq!(
        wizard("mode guide\nstage \"a\"\n  read true\n  check \"see it\"\n    look \"x\"\n"),
        "ok"
    );
}

#[test]
fn a_value_only_a_check_line_shows_still_blocks_a_start() {
    let body = concat!(
        "stage \"seed\"\n",
        "  mutate echo ada\n",
        "    capture user = text\n",
        "stage \"qa\"\n",
        "  check \"sign in\"\n",
        "    criteria \"the page greets {user}\"\n",
    );
    let out = from(body, "2");
    assert!(out.contains("user"), "{out}");
}

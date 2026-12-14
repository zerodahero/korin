# Glossary

Domain terms for korin. Name new code and prose with these words. Code words are the
identifiers; the UI label is the word a wizard author or operator sees in the language,
the CLI output and the docs.

## Terms

### Wizard

A `.korin` file with a header, params and stages; the thing a human runs.

- UI label: wizard
- Avoid: runbook (as a noun for the file; fine as the product tagline)

### Program

A wizard after loading, template expansion and checking: names resolved, ready to plan or
run. Code only.

- Avoid: Compiled, CheckedWizard

### Stage

A titled group of steps that is shown, and gated, as one unit.

- UI label: stage
- Avoid: Phase

### Step

One line of a stage or template body: a command, a prompt, a guard, a loop or a message.

- UI label: step
- Avoid: Action

### Step line

One row of a step in a preview or the plan pane. A step's text can split at a line break or
wrap into several step lines; only the first carries the step id. Code: `render::StepLine`,
`split_rows`, `wrap_row`.

- Avoid: StepRow, PreviewRow

### Step id

A step's number, such as `2.1` or `p.3`. Previews and the plan pane show it dim at the right
edge of the step's first row. Code: `Step.id`, `StepLine.id`, `render::with_ids`.

- UI label: number
- Avoid: step id (as a UI label), `number` (as a code name)

### Gate

The approval prompt that shows a stage and waits for y/N before any of its commands run.
`confirm` adds one mid-stage.

- UI label: gate
- Avoid: Approval

### Gate text

A stage's `gate "<text>"` line: the question its gate asks in place of “Run stage N?”. It
names only values set before the stage. Code: `Stage.gate`.

- UI label: gate line (the line), gate text (its text)
- Avoid: gate question, `gate_question`

### Capture

A value extracted from a command's output, or from a file it wrote, with jq, text, lines or
regex.

- UI label: capture
- Avoid: Extract

### Expect

A named, expected result of a command, such as "not found". When one matches, a non-zero
exit does not fail the step. Expects are mutually exclusive; the first match wins.

- UI label: expect
- Avoid: Outcome

### Match

One test inside an `expect`: an exit code, a signal, a regex on stdout or stderr, or a
missing file.

- UI label: match
- Avoid: Predicate, Condition

### Regex test

The `<value> ~ /<regex>/` expression in a condition. Code: `Expr::Regex`.

- UI label: regex
- Avoid: Match (that word names an `expect` test)

### Condition

The true-or-false expression after `when`, `assert`, `until` and `fail`.

- UI label: condition

### Interpolated

An argv word or a quoted string, made of literal text and `{name}` interpolations. Its
parts are `IPart`. Code only.

- Avoid: Template (that word names a `define`)

### Template

A named, reusable group of steps, declared with `define` in a module and expanded in place
at each call. Code: `Define`.

- UI label: template
- Avoid: Template (as a code type; see Interpolated)

### Module

A file of templates, loaded with `use`: built in (`aws`, `rds`) or a path. A module the
compiler has loaded is a `LoadedModule`.

- UI label: module
- Avoid: Mod

### Alias

The name a template call is given with `as`, under which its exports are visible.

- UI label: alias
- Avoid: handle

### Export

A capture or expect that a template makes visible to its caller as `<alias>.<name>`.

- UI label: export
- Avoid: return

### Param

A wizard input, given before stage 1 with `--param`, `KORIN_SECRET_<NAME>`, a default or a
prompt. A template's inputs are its parameters.

- UI label: param
- Avoid: Input

### Reference

One place where a step reads a value produced at run time, recorded for the `--from`
check. Code only.

- Avoid: Use (that word names a `use` import line)

### Guard

A `when` condition, and what the checker learns from it (`not missing`, `missing`,
`exists x`), that makes a capture safe to read.

- UI label: guard
- Avoid: Fact

### Withheld value

A capture from a step whose output was withheld because a secret did not resolve. Usable
inside korin, never shown, never passed to a command.

- UI label: withheld
- Avoid: tainted, taint

### Secret-producing step

A command with any `capture secret`. Its output is held in memory and published
all-or-nothing. Code: `secret_producing`.

- Avoid: captures_secret

### Redactor

The single component every sink writes through; it replaces each known secret with
`«secret:name»`. Code only.

- Avoid: Masker

### Journal

The run directory `.korin/runs/<time>-<wizard>/`, holding `events.jsonl`, `report.md` and
`out/`.

- UI label: journal
- Avoid: run directory

### Invocation

One execution of a command step. Repeats in `each` and `poll` are separate invocations,
each with an ID such as `0042-s4.1/blue.1@7`.

- UI label: invocation
- Avoid: execution

### Scratch directory

The private, per-invocation directory passed as `KORIN_OUT` and `{korin.out}`, deleted when
the step ends. Code: `scratch`.

- UI label: scratch directory
- Avoid: output directory, out_dir

### Handoff

Giving the terminal to an `interactive` program and taking it back, with the job-control
protocol. Events: `handoff_start`, `handoff_end`.

- UI label: interactive

### Allow list

The optional `allow` header listing every executable a wizard may run. Code: `Allow`.

- UI label: `allow` list
- Avoid: allowlist

### Sym

A resolved name: a param, ask, capture, expect or loop variable, unique after expansion.

- UI label: name
- Avoid: Symbol

### Env value

An environment variable a condition reads as `env.NAME`. It is read when the condition runs,
works only in a condition, and never shows: a failed `assert` names where it came from, not
its value. Code: `Expr::Env`, `Expr::EnvExists`.

- UI label: `env.NAME`
- Avoid: env var (as a code name)

### Env file

An `env file "<path>"` line, in the header or before a stage's steps: a dotenv file that
`env.NAME` reads after the environment. Never passed to commands. Code: `ir::EnvFile`,
`crate::dotenv`.

- UI label: env file
- Avoid: dotenv (as a code name for the line), env source

### Env snapshot

The env files in scope, read once for one condition, and once for a poll try's `fail` and
`until` together, so every `env.NAME` in it sees the same contents. Code:
`Runner::env_snapshot`.

- Avoid: env reading, env loaded

### Env read

One `env.NAME` a condition read: whether it was set, the source it came from, and the
lower sources it won over. Never its value. A failed `assert` shows each one, and the
`assert` event records it. Code: `EnvRead`; event fields `name`, `set`, `source`.

- UI label: from, over (as in “set, from the environment, over .env”)
- Avoid: EnvProvenance, EnvLookup

### Exe

The program a command runs, resolved once before stage 1.

- UI label: executable
- Avoid: Executable (as a code type), program and tool (for a file a step runs; Program names the compiled wizard)

### Say step

A `note`, `warn` or `record` step: a line shown to the human, and for `record` added to
the report. Code: `Say`.

- Avoid: Message

### Plan pane

The lines under the run log in a live terminal view, above the live window. At a gate,
`confirm`, pause or dialog, it holds what the prompt asks about. While a stage runs, it is
the progress line. It is erased once the prompt is answered or the stage ends. Code:
`Screen::set_pane`.

- UI label: plan
- Avoid: ghost, footer, status bar

### Progress line

The plan pane while a stage runs: one row with the stage, the step running now as
`step 2 of 3`, the step to come, the step's number and the stage's time. During a poll, the
poll's try and time bar take the place of the step to come. Parts drop on a narrow terminal,
so it is always one row. Code: `pane::Progress`, `pane::progress_line`.

- UI label: progress line
- Avoid: status bar, spinner

### Run log

What a run leaves in the terminal's scrollback, written like a shell session: a `$` line for
each command, its output, `↳` notes under it, and `#` lines for korin's own events. The `$`
hangs two columns left of the stage's indent, so the command lines up with its output.

- UI label: run log
- Avoid: transcript (the docs site's saved runs), output (a command's own stdout and stderr)

### End summary

The last lines of the run log: one heading, such as `✓ Release · 2 stages · 1s`, then the
journal's path. After a skip, a failure, a retry, a cancel or a failed check, the heading
takes the ending's color and each stage shows under it. What stopped the run and the checks
print above the heading. Code: `Runner::heading`, `Runner::say_stages`.

- UI label: none
- Avoid: footer, report (the journal's `report.md`)

### Live window

The last lines on screen while a command runs, under the plan pane: its `$` line, with the
command's time once it passes a second, and the newest lines of its output, dim. On a short
terminal the output gives up rows before the `$` line. It goes once the command ends, and the command's block goes into the run log. A
secret-producing command shows only a "held" line there. Code: `Screen::set_window`.

- UI label: live window
- Avoid: tail, preview

### Fold

How a long, successful command's output shows in the run log: its first lines, then
`↳ ok · +N lines · <journal file>`. A failed command, or a poll try that failed, shows in
full. The full output stays in the command's spool for `o`, and in the journal. Code:
`log::Mode::Folded`.

- UI label: fold
- Avoid: collapse, truncate

### Spool

One command's complete, redacted output, in the order its lines arrived, in a file under the
run's own scratch root. Full rendering and `o` read it. It lives until the run ends. Code:
`log::Spool`.

- Avoid: buffer, cache

### Mode

The `mode` header line: `stepwise` or `guide`. Code: `Mode`.

- UI label: mode

### Stepwise mode

The default mode: each stage is previewed and, as `gates` says, approved before it runs.

- UI label: stepwise

### Guide mode

A read-only wizard: no previews and no gates, and a pause before each stage. `korin check`
rejects `mutate` and `script mutate` in it, even inside templates.

- UI label: guide
- Avoid: tour, walkthrough (as code names; fine in prose)

### Pause

The prompt a guide shows before each stage, and before an `interactive` step, and that a
read-only stage shows under `gates mutating`. Enter, Space or `y` continues. Events: `pause`.

- UI label: pause
- Avoid: Gate (a gate asks y/N; a pause only waits)

### All reads

What `Y` at a pause, a gate or a `confirm` turns on: for the rest of the run, a stage that
only reads runs with no pause and no gate. Mutating gates, `confirm` and the pause before an
`interactive` step still ask. Event: `all_reads`. Code: `Runner::all_reads`.

- UI label: all reads
- Avoid: auto mode, yes mode

### Compact view

How the terminal shows a run by default: paths shortened to a path prefix, and arguments
too wide for their line cut with `…(+N)`. The journal never uses it. Code: `View::Compact`.

- UI label: compact
- Avoid: short view, abbreviated

### Full view

The terminal shows every path and value as it runs. `f` at a gate, a `confirm` or a pause
switches between the views. Runs without a terminal use it. Code: `View::Full`.

- UI label: full

### Path prefix

A directory the compact view shows by name: `<pwd>`, `<tmp>`, `~`, or `<name>` for a param,
ask or capture holding an absolute path with at least three components. Code: `Prefixes`.

- UI label: `<name>/`
- Avoid: alias (that word names a template call's `as`)

### Legend

The compact view's `<name> = <path>` lines, which say what each path prefix stands for. `l`
at a prompt hides or shows them. Never in the journal. Code: `Runner::say_legend`.

- UI label: legend
- Avoid: key

### Config

The user's `config.kdl` of reader preferences, such as the starting view. Never a project
file, and never anything that changes what a wizard does. Code: `Config`.

- UI label: config file
- Avoid: settings, preferences (as code names)

### Values view

The list `v` opens at a gate, a `confirm` or a pause: every value known so far, each of which
the operator can change. Code: `Runner::values_view`.

- UI label: values
- Avoid: params view (it lists more than params)

### Set by hand

A value the operator gave in the values view or the skip dialog, or that `--set` gave.
Event: `value_set`.

- UI label: set by hand

### Preflight

The read-only block before stage 1, for lookups every run needs. It runs first, even with
`--from`, and has no number: its steps are `p.1`, `p.2`. Code: `Program.preflight`, a
`Stage` numbered 0.

- UI label: preflight

### Skip

An operator's choice not to run a stage, and to go on with the run: `s` at a prompt, or
`--skip`. Not a declined gate, which stops the run. Events: `stage_skip`.

- UI label: skip
- Avoid: bypass

### Skip rule

A stage's `skip never`, `skip ends` or `skip also` line. Code: `SkipRule`.

- UI label: `skip` line

### Dependent

A stage that cannot run because a skip leaves a value it reads unset, or because a skipped
stage names it in `skip also`. Code: `skip::Closure`.

- UI label: dependent
- Avoid: downstream

### Pin

A script's bytes and hash, read once when its stage first shows a prompt. Previews show the
pinned bytes, and a script whose file no longer matches its pin does not run. Code: `Pin`.

- UI label: none; the journal's `script_sha256`
- Avoid: lock

### Retry

Running a failed stage again, from the top-level step that failed (`r`) or from its first
step (`R`). Only a stage with a `retry` line offers it. Code: `ir::Stage::retry`,
`Runner::stage_steps`.

- UI label: retry
- Avoid: rerun, resume (resume is `--from`)

### Check

A step that asks the operator to test something by hand and mark it. It holds a title and
optional `action`, `look` and `criteria` lines. Code: `ir::Check`, `StepKind::Check`.

- UI label: `? Check <id>: <title>`
- Avoid: test step, QA step, assertion (an `assert` is checked by korin, a check by a person)

### Check outcome

The mark an operator gives a check: pass, fail or skip. A check without one at the end of a
run is not reached. Each occurrence of a check, such as one per `each` item, has its own.
Code: `run::checks::Outcome`, `run::checks::Mark`; a run's marks are `run::checks::Marks`.

- UI label: pass, fail, skip, not reached
- Avoid: result, status, verdict

### Checks list

The list `b` opens at a check or at the end of a run, to mark an earlier check again or edit
its note. Commands never run again from it. Code: `Runner::checks_list`.

- UI label: `checks:`
- Avoid: history, review screen

### Check occurrence

One showing of a check: its step id plus the index of each `each` around it, such as
`2.3[1]`. Marks, the checks list and the report's Checks table key on it. Code:
`run::checks::occurrence`, `Mark::key`.

- UI label: Check (the report's column)

### Check note

The free text an operator adds to a check's mark, with `n` before the mark or after `x`.
Code: `Mark::note`, `Key::Note`.

- UI label: note

### Marks

Every check mark of one run, in the order the checks were shown. A retry supersedes the
marks it replays. Code: `run::checks::Marks`.

- UI label: none
- Avoid: Book

### Trust

A user's choice, made with `korin trust`, to let a wizard open its own gates and pauses in a
terminal while it, its scripts and the executables it runs by path stay as they were. Not
`--yes`, which needs no terminal and approves for one run. Code: `trust::State`.

- UI label: trusted
- Avoid: allowlist, auto-approve, whitelist

### Manifest

Every source a wizard compiled from, every script it runs, and every executable it runs by
path, each with its hash. Trust records the manifest's digest. Code: `trust::Manifest`.

- UI label: none
- Avoid: lockfile

### Trust store

The file in the user's state directory that records each trusted wizard's path and manifest
digest. Code: `trust::read`, `trust::state_dir`.

- UI label: trust store

### Stale

A trust store entry whose wizard, scripts or executables changed since `korin trust`, or
that no longer compiles. It no longer trusts the wizard. Its opposite is current.

- UI label: stale

### `trust never`

A header line that keeps a wizard out of trust: `korin trust` refuses it, and every run gates.
Code: `Header::trust_never`, `Program::trust_never`.

- UI label: `trust never`

### Test plan

A wizard made mostly of checks: a seed stage, then the steps a person tests by hand.

- UI label: test plan

### Stage picker

The list a bare `--from` shows, to choose the stage a run starts at. It shows what the
highlighted start may ask for, less the values the command line gives. Code:
`run::picker`.

- UI label: `? Start at which stage?`
- Avoid: menu, chooser

### Exit tag

How a command ended, in the color of the ending. Exit 0 gets none; its green `$` says it. In
a live terminal view it sits at the right edge of the `$` line, as `exit 22`, with the
command's time once it passes a second, as `exit 22 · 3.4s`. When the `$` line has no room,
it ends the last output line instead. An interactive command's tag, and every tag without a
live view, takes a line of its own: `· exit 22`. Code: `log::Exit`, `Exit::status`.

- UI label: none
- Avoid: status line

### Opener

The program `o` opens an item with, chosen by the item's kind: script, json, markdown or
text. Set in the config's `open` block; the pager when unset. Code: `log::OpenKind`,
`Runner::opener_argv`.

- UI label: `open` (config)
- Avoid: viewer, handler

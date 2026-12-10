---
name: korin
description: Write korin wizards, `.korin` runbooks whose commands a human reviews and approves stage by stage. Use when a migration, cutover, release, cleanup or other series of commands should run under human oversight, or when writing or fixing a `.korin` file.
---

# korin

korin runs a **wizard**: a `.korin` file of stages, each a series of commands. It shows every
stage before it runs, and waits at a **gate** for a person to approve it. You write the
wizard and prove it valid; the person reads it and runs it.

[`examples/migrate.korin`](examples/migrate.korin) is a complete, annotated wizard. Read it
before you write one. [`syntax.md`](syntax.md) has every step, option and expression. The
full docs are at <https://zerodahero.github.io/korin/>.

## 1. Scope

Read the runbook, script, or task, and the repository it acts on. List every command in
order. For each, note:

- whether it **reads** or **mutates**;
- each value it produces that a later command needs, and how to extract it (ask the CLI for
  JSON: `--output json`, `--json`, `-o json`);
- each failure that is an answer rather than an error, such as "not found".

Group the commands into stages. A stage is one thing a person approves as a whole.

**Done when** every `mutate` has a `read` that tells whether its change is already made.

## 2. Write

Start from the shape of `examples/migrate.korin`. These conventions are what make a wizard
safe to approve and safe to run again:

- **Guard every change.** A `read` answers "is it done?", an `expect` names the "no" answer,
  and `when <expect>` wraps the `mutate`. A guarded wizard is idempotent: a run that stopped
  resumes by running again.
- **Make expects specific.** Pair the exit code with a regex on the message:
  `expect missing = exit 254 and stderr ~ /NotFound/`.
- **Use a plain capture only under its guard.** A capture from a step with expects is usable
  only inside `when not <expect>`, naming every expect of that step. `korin check` enforces
  this.
- **One command per step.** Each word is one argument, and `{name}` is always one argument.
  Pipes, globs, redirects, `$VAR` and `~` are literal text. Work that needs a shell goes in a
  short `script read|mutate ./name.sh` beside the wizard.
- **Pass secrets through `env`.** Declare them with `param <name> secret`, `ask secret` or
  `capture secret`, then `env NAME={name}` on the step that needs them.
- **List every program in `allow`.** Use `gates mutating` when the read-only stages are safe
  to run on Enter alone: they show a preview and pause, with no y/N. The person can press `Y`
  once to let every later read-only stage run without a pause, so a wizard that runs like a
  script asks only at its mutating stages.
- **Put the lookups every run needs in a `preflight`.** It runs first, even with `--from`,
  so later stages can read its values on any start. Keep it to `read` and `script read`: no
  `ask` or `confirm`.
- **Say what skipping a stage means.** An operator can skip any stage with `s` or `--skip`,
  and the stages that read its values are skipped with it. Add `skip never` to a stage that
  must run, `skip also "<stage>"` when a later stage makes no sense without it, and
  `skip ends` when nothing after it may run without it.
- **Use `mode guide` for a tour that changes nothing**, such as onboarding or a status
  check. A guide has no gates and pauses before each stage; `korin check` rejects any
  `mutate` in it, and any `gates` line.
- **A `gate` line carries a stage's question**, quoting the values the person should check
  before it starts: `gate "Push {tag} to origin?"`. It goes before the stage's steps, and can
  name only values from earlier stages.
- **`confirm` only after a read found something to check**, partway through a stage. Never
  open a stage with `confirm`: its gate has just asked, and `korin check` warns.
- **A manual test plan is checks after a gated setup stage.** Seed data in stage 1, never
  in the preflight, then one `check` per thing the person tests by hand, with `action`,
  `look` and `criteria` lines. The report's Checks table holds the marks and notes.
- **`record` each change**, with its values, so the run's report says what changed.
- **Prefer `param` for inputs known at the start.** A run that starts with `--from` past an
  `ask` must be given its answer again.

## 3. Check

Run `korin check --format json <file>`. Each diagnostic has a `line`, a `message` and often a
`help` that names the fix. Fix, and run it again.

Then run `korin plan <file>`, and read it as the person will: every command with its real
arguments, each placeholder `<value ← 2.1>` pointing at the step you meant, and each stage
marked mutating or read-only as you intended. Run `korin fmt <file>` last.

**Done when** `korin check --format json` prints `[]`, the plan reads as intended, and
`korin fmt --check <file>` passes.

## 4. Hand off

Give the person:

- the wizard's path, and the exact command: `korin run <file> --param name=value ...`;
- which stages change something, and what each `gate` line and `confirm` asks;
- anything the wizard assumes: logged-in CLIs, the directory to run it from.

The person runs the wizard in their own terminal, where they can read and answer each gate.
A run without a terminal needs `unattended allowed` in the wizard and `--yes` on the command
line; use that only when the person asks for an unattended run, such as a CI job.

The person may later run `korin trust <file>` so a routine wizard opens its own gates; a
change to the wizard, its scripts, or an executable it runs by path ends that. Never run `korin trust` yourself. Add
`trust never` to a wizard whose changes are hard to undo, such as a rollback.

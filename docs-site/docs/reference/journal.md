# Journal and report

Every run writes a journal: a directory with what happened, in order. korin prints its path
when the run ends.

```text
.korin/runs/20260115T100000Z-tag-the-release/
  events.jsonl              one JSON event per line
  report.md                 a summary for people
  out/
    0001-s1.1.stdout        full output of each command
    0001-s1.1.stderr
    0003-s2.1/status        a copy of each file a capture read
```

- **Where:** `.korin/runs/` in the directory where `korin run` started.
- **Name:** the start time in UTC, then the title in lower case with dashes. If two runs
  start in the same second, the second one gets `-2`.
- **Redacted:** everything written here passes through the same redactor as the terminal.
  Secrets appear as `«secret:name»`.

Add `.korin/` to your `.gitignore`.

## An example

```korin title="release.korin"
--8<-- "docs-site/examples/reference/journal/release.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/journal/release.html"

### report.md

```markdown
--8<-- "docs-site/docs/generated/transcripts/reference/journal/release.report.md"
```

The report lists approved gates, every `record` line, and how the run ended.

### Checks

A wizard with [`check`](steps.md#check) steps adds a `## Checks` table to the report, one row
per check in the order of the wizard, with its last mark and note:

```markdown
--8<-- "docs-site/docs/generated/transcripts/reference/steps/check.report.md"
```

A check without a mark is `not reached`. That covers a check that never asked, such as one
in a skipped stage, and one the run stopped at before it was marked. A check inside `each`
has a row for each item it asked about. A title or note is put on one line, with secrets
hidden, and a `|` in it is escaped. korin writes the table however the run ends.

### events.jsonl

```json
--8<-- "docs-site/docs/generated/transcripts/reference/journal/release.events.jsonl"
```

Every event has `kind` and `ts`. The kinds:

| Kind | When |
|---|---|
| `run_start`, `run_end` | The run starts, and ends: `completed`, `failed`, `cancelled`, `ended` when a `skip ends` stage was skipped, or `checks_failed` when it completed or ended with a failed check. |
| `stage_skip` | A stage was skipped. `by` is `operator`, `--skip`, `--skip-preflight`, `--from`, `skip also` or `dependency`; `needs` lists the values a dependent read. |
| `stage_start` | A stage starts. `mutating` says whether it changes anything. |
| `stage_retry` | A [`retry`](file.md#retry) stage runs again after a failure. It has the `attempt` number, the step that `failed`, and the step it runs `from`. |
| `gate`, `gate_auto`, `confirm` | A gate or `confirm` is answered. `gate_auto` is an approval by `--yes`, or by `Y` earlier in the run when `by` is `"Y"`. |
| `pause` | A pause is answered. `auto` is a pause continued by `--yes`, or by `Y` when `by` is `"Y"`. |
| `all_reads` | `Y` answered a prompt. From here on, stages that only read run without asking. |
| `value_set` | A value was set or cleared by hand, in the [values view](gates.md#the-values-view). `by` says who: `operator`, `--set`, `--param` or `env`. |
| `command_start`, `command_end` | A command starts, and ends with its exit code or signal. A `script` step's `command_start` has `script_sha256`, the hash of the script that ran. |
| `expect` | An expect matched. |
| `secret_var` | A `$` line named a secret value as a shell variable for the first time. It has the secret's `name`, the `var`, and which `value` it holds; never the value itself. |
| `poll_try` | A `poll` try ended. `result` is `matched`, `waiting` or `stopped`; `invocations` lists its commands. |
| `capture` | A capture got a value. |
| `assert` | An `assert` was checked. `passed` says how. When its condition read [`env.NAME`](expressions.md#environment-values), `env` lists each name with `set`, `empty` and its `source`; never the value. |
| `say` | A `note`, `warn` or `record` was shown. |
| `check_shown`, `check`, `check_remark` | A check asked; was marked, with its `outcome` and `note`; or was marked again with `b`, `from` one outcome `to` another. Each has the `check`'s occurrence, such as `2.3[1]`. |
| `checks` | The run ended with checks: the `summary` of their marks. |
| `handoff_start`, `handoff_end` | An `interactive` program took the terminal, and gave it back. |
| `escaped` | A cancelled command left a process running that korin could not stop. |

## Invocations

Each time a command runs, it gets an invocation ID. The same step can run many times, in an
`each` or a `poll`, and each run has its own ID.

`0042-s4.1/blue.1@7` reads as:

| Part | Meaning |
|---|---|
| `0042` | The 42nd command of the run. |
| `s4.1` | Step 4.1. |
| `/blue.1` | Step 1 of the template called as `blue`. |
| `[2]` | The item of an `each`, from 0, when there is one. |
| `@7` | The 7th attempt of a `poll`. |

Events about a command carry its `invocation_id`, and its output files use it as their name.

## Scratch directories

For each command, korin makes a private directory for [file captures](captures.md#file-captures),
`{korin.out}`, under the system's temporary directory. korin deletes it when the step ends.
If a run is killed before it can clean up, the next `korin run` removes directories left by
runs that are no longer alive.

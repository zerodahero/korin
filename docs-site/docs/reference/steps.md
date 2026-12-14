# Steps

A stage holds steps, and runs them in the order written. Each step is one line. Options and
bodies are indented under it.

| Step | What it does |
|---|---|
| [`read <argv>`](#read-and-mutate) | Runs a command that does not change anything. |
| [`mutate <argv>`](#read-and-mutate) | Runs a command that changes something. |
| [`script read\|mutate <path> <args>`](#script) | Runs a helper program that ships beside the wizard. |
| [`interactive <argv>`](#interactive) | Hands the terminal to a program, such as an editor, until it exits. |
| [`confirm "<text>"`](#confirm) | Asks a yes/no question in the middle of a stage. |
| [`check "<title>"`](#check) | Asks the person to test something by hand, and records pass, fail or skip. |
| [`ask [secret] <name> "<prompt>"`](#ask) | Reads a value from the person running the wizard. |
| [`assert <expr> else "<message>"`](#assert) | Stops the wizard if the expression is false. |
| [`when <expr>`](#when) | Runs its body only if the expression is true. |
| [`each <name> in <list>`](#each) | Runs its body once per item. |
| [`poll every <dur> for <dur>`](#poll) | Repeats its body until a condition holds. |
| [`note`, `warn`, `record`](#note-warn-and-record) | Print a line. `record` also adds it to the report. |
| [`<module>.<template>(<args>)`](templates.md) | Expands a template in place. |

## `read` and `mutate`

`read` and `mutate` run one command. The rest of the line is the command: korin splits it
into words, and each word is one argument. There is no shell. See
[Commands and arguments](file.md#commands-and-arguments).

The keyword tells korin, and the person reading the gate, whether the command changes
anything. korin does not check this. A `mutate` step makes its stage
[mutating](gates.md#gates-mutating).

```korin title="deploy.korin"
--8<-- "docs-site/examples/reference/steps/deploy.korin"
```

At the gate, before an answer:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/deploy.prompt-1.html"

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/deploy.html"

At the gate, every step of the stage is shown with its kind. Once you approve, the preview
is erased, and each command appears with its output under it.

## `script`

`script read` and `script mutate` run a helper program. The keyword after `script` is
required, and classifies the step as `read` or `mutate` does.

A relative path, such as `./scripts/rotate-logs.sh`, resolves against the directory of the
`.korin` file, not the directory you run korin in. Helpers can therefore ship beside the
wizard.

```korin title="script.korin"
--8<-- "docs-site/examples/reference/steps/script.korin"
```

```sh title="scripts/rotate-logs.sh"
--8<-- "docs-site/examples/reference/steps/scripts/rotate-logs.sh"
```

Use `script` for work that needs a shell: pipes, globs, redirects or loops. Keep scripts short
and next to the wizard, where a reviewer can read them.

### What the gate shows

A gate shows a script of up to 20 lines in full, under its step:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/script.prompt-1.html"

A longer script shows its length. Press `o` at the prompt to read it in your pager. With more
than one script, or with outputs folded earlier in the run, korin asks which. `--script-lines <n>`, `KORIN_SCRIPT_LINES` or the
[config file](config.md) set the limit; `0` never shows a script in full. Here the limit is 3:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/script-long.prompt-1.html"

The pager is the config key `pager`, else `$PAGER`, else `less`. It gets a copy of the
script with every known secret replaced by `«secret:name»`, never the file itself. If no
pager starts, korin prints the script instead.

### The script that runs is the script you read

korin reads each script once, when its stage first shows its gate or pause, and keeps a hash
of it. Before each run of the script, korin checks the file again. If it changed, even
because an earlier step wrote to it, the run stops before the script starts. A later
`confirm` shows the text read at the gate, and says when the file has changed since. The
journal records the hash as `script_sha256` on `command_start`.

## `interactive`

`interactive` gives the terminal to a program, and waits for it to exit. Use it for
editors, pagers and review tools: `nvim`, `less`, `glow`, `tig`.

```korin
--8<-- "docs-site/examples/reference/steps/interactive.korin"
```

- korin does not see what the program shows. It sees only the exit code, and files the
  program writes. Use a [file capture](captures.md#file-captures) to read results back.
- An `interactive` step makes its stage mutating, because an editor can change files.
- `timeout` is not allowed on `interactive`.
- A wizard with `interactive` cannot run [unattended](../guides/ci.md).

See [Hand off to an editor or TUI](../guides/handoff.md) for Ctrl-Z and file captures.

## `confirm`

`confirm` asks a yes/no question in the middle of a stage. Use it after a `read` has found
a value that the person should check before the next step uses it.

```korin title="confirm.korin"
--8<-- "docs-site/examples/reference/steps/confirm.korin"
```

At the `confirm`, before an answer:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/confirm.prompt-2.html"

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/confirm.html"

The question shows values found so far, and lists the steps that will run next. Any answer
but `y` or `yes` stops the wizard, and nothing after the `confirm` runs.

## `check`

`check` asks the person running the wizard to test something by hand, such as a page in a
browser, and records what they found. Three optional lines go under it, in this order:

- `action`: what to do.
- `look`: what to look for.
- `criteria`: what counts as a pass.

```korin title="check.korin"
--8<-- "docs-site/examples/reference/steps/check.korin"
```

At the check, the pane shows its lines, with the values found so far:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/check.prompt-3.html"

One key marks it:

| Key | Mark |
|---|---|
| `p` | pass |
| `x` | fail. A note box opens; Enter alone leaves the note empty. |
| `-` | skip |
| `n` | Write a note first, then mark the check. |
| `b` | Open the checks list, to mark an earlier check again. |
| `s` | Skip the rest of the stage, as at a `confirm`. The check stays unmarked. |
| `?` | Show every key in the hint: `b`, `s` and the view keys too. |

`Y`, `--yes` and [trust](gates.md#trust-run-a-routine-wizard-straight-through) never answer
a check. A failed check does not stop the run. When the run reaches its end, it exits 3, and
the run log names the [report](journal.md#checks), which lists every check:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/check.html"

A check inside `each` asks once per item, and each answer is kept apart. Its id ends in the
item's index, such as `1.1.1[1]`. Here Safari failed, and `b` at the end of the run marked
it again as a pass:

```korin title="check-each.korin"
--8<-- "docs-site/examples/reference/steps/check-each.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/steps/check-each.prompt-6.html"

--8<-- "docs-site/docs/generated/transcripts/reference/steps/check-each.html"

`b` changes a mark and its note only. No command runs again; to run them again, start a new
run with [`--from`](cli.md#korin-run). After the last stage, a run with marked checks waits
once more, so `b` can still change a mark; Enter finishes.

A check is not a change, so it never makes its stage mutating. `korin check` rejects a check
in the preflight, in a `poll`, and in a wizard with `unattended allowed`. A guide may hold
checks. When a `retry` runs a stage again, the checks it runs again lose their marks until
they are marked again; checks before the step it retries from keep theirs.

## `ask`

`ask <name> "<prompt>"` reads a value from the person running the wizard. The value is a
scalar, used like a param. `ask secret` reads it with hidden input, and treats it as a
[secret](secrets.md).

```korin title="ask.korin"
--8<-- "docs-site/examples/reference/steps/ask.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/ask.html"

`--param ticket=OPS-481` answers the `ask` in advance. Without a terminal, every `ask` must
be answered this way, or with `KORIN_SECRET_<NAME>` for `ask secret`.

## `assert`

`assert <expr> else "<message>"` stops the wizard with the message when the expression is
false. Use it to check what a `read` found before anything changes.

```korin title="assert.korin"
--8<-- "docs-site/examples/reference/steps/assert.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/assert.html"

The run stops with exit code 1. See [Expressions](expressions.md) for what an expression can
test.

## `when`

`when <expr>` runs its indented body only if the expression is true. There is no `else`:
write a second `when` with the opposite condition.

```korin title="when.korin"
--8<-- "docs-site/examples/reference/steps/when.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/when.html"

A `when` body is numbered under its `when`: the `kubectl delete` above is step `1.2.1`.
Captures made inside a body are visible only inside it. `when` is also how a wizard reacts
to an [expect](expects.md), and how it stays safe to run again
(see [Resume after a stop](../guides/resume.md)).

## `each`

`each <name> in <list>` runs its body once per item. The list is a list literal, a `lines`
capture, a `jq list` capture, or a list-typed template export.

```korin title="each.korin"
--8<-- "docs-site/examples/reference/steps/each.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/each.html"

Captures inside an `each` body belong to one item, and are not visible after the loop.

## `poll`

`poll every <interval> for <limit>` runs its body, then waits and runs it again, until the
`until` expression is true. The body holds `read` steps only. It must end with `until`, and
may add `fail`:

- `until <expr>`: the poll succeeds when this is true.
- `fail <expr>`: the wizard stops at once when this is true. Use it for states that will
  never recover.

If the limit passes first, the wizard stops, and shows the last value of every capture in
the body.

In a terminal, each try that does not match leaves one line in the run log, such as
`↻ try 2 · 2s  ready = 2`, with the time since the poll started and the captures it made.
The try that matches prints in full, then `↻ matched after 3 tries · 4s`. A try that
stops, on an error, `fail`, the limit or Ctrl-C, prints in full, so you see why. While the
poll runs, the progress line shows the try, whether it is running or korin is waiting for the
next one, and a bar of the time used against the limit: `try 3 · next in 7s · ██░░░░░░░░
2m10s of 15m`. Without a live view, every try prints as it
runs, under `↻ try N`.

```korin title="poll.korin"
--8<-- "docs-site/examples/reference/steps/poll.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/poll.html"

Captures from the last attempt are visible after the poll. Each attempt starts fresh: an
expect or capture from an earlier attempt never carries over. A command that is still
running when the limit passes is cancelled.

## `note`, `warn` and `record`

All three print a line in the run log, inside their stage, after a `▌` bar that sets them
apart from command output: a note in italic, a warning after `▌⚠`, and a record after `▌✓`. `record` also writes it to the run's
`report.md`, so use it for facts you want to keep: what was changed, and to what.

```korin title="messages.korin"
--8<-- "docs-site/examples/reference/steps/messages.korin"
```

The run:

--8<-- "docs-site/docs/generated/transcripts/reference/steps/messages.html"

Messages can use any scalar value. A secret cannot appear in a message.

## Durations

`poll` and `timeout` take durations: a whole number followed by `s`, `m` or `h`, such as
`30s`, `15m` or `2h`. A duration must be more than zero, and at most `720h` (30 days).

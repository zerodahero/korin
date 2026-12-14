# Gates

A gate shows a whole stage and asks for approval before any of its commands run. A person
reads what will happen, with every value known so far, and answers `y` or `n`.

Any answer but `y` or `yes` stops the run. Nothing in the stage runs, and the run exits
with code 1.

```korin title="declined.korin"
--8<-- "docs-site/examples/reference/gates/declined.korin"
```

At the gate of stage 1:

--8<-- "docs-site/docs/generated/transcripts/reference/gates/declined.prompt-1.html"

The run, with stage 2 declined:

--8<-- "docs-site/docs/generated/transcripts/reference/gates/declined.html"

## What the gate shows

- **Every step of the stage**, with its kind (`read`, `mutate`, `note` and so on) and, dim at
  the right edge, its number.
- **Values known from earlier stages**, filled in.
- **Values from inside the stage** as placeholders that name where they come from:
  `<current ← 1.1>` comes from step 1.1.
- **Secrets** as `«secret:name»`.
- **Steps inside `when`, `each` and `poll`**, and inside templates, even if they may not run.

## Answering a gate

One key answers a gate or a `confirm`; there is no need to press Enter. The hint names the
answers, as `[y/N · ? keys]`; press `?` to see every key below.

- `y` approves.
- `Y` approves, and stops asking at stages that only read. See
  [Yes to every read](#yes-to-every-read-y).
- `n`, Enter or Esc declines. The default is no.
- `s` skips the stage and goes on. See [Skipping a stage](#skipping-a-stage).
- `v` opens the [values view](#the-values-view), where you can see and change values.
- `o` opens a script of the stage, or an output folded earlier in the run, in your pager.
  With more than one, korin lists them: the scripts first, then the outputs, newest first.
  See [`script`](steps.md#what-the-gate-shows).
- `l` hides or shows the legend of path prefixes, in the compact view. See
  [The legend](cli.md#the-legend).
- `f` switches between the compact and the full view, draws the preview again, and asks
  again. See [Compact view](cli.md#compact-view).
- `↑` and `↓`, or `k` and `j`, scroll a preview taller than the terminal, half a page at a
  time.
- `?` shows every key in the hint, and asks again. Press it again to see only the answers.
  With `--require-enter`, a `?` line does the same, and never counts as no.
- Any other key, such as an arrow key, is ignored.

Keys typed before the question appears, or in the first quarter second after it, are
ignored. A key meant for something else cannot answer a gate you have not read. Ctrl-C still
cancels the run.

To answer with `y` and then Enter instead, pass `--require-enter` or set
`KORIN_REQUIRE_ENTER=1`.

## The values view

Press `v` at a gate, a `confirm` or a pause to list every value known so far: params, `ask`
answers, captures and expects from earlier stages. At a `confirm`, values made earlier in
the same stage are listed too. Values a later step will set are not listed, since that step
would replace them.

```korin title="values.korin"
--8<-- "docs-site/examples/reference/gates/values.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/values.prompt-2.html"

Type a value's number to change it, or press Esc or Enter to go back to the prompt. Then press `r`
to replace the value, `c` to clear an optional capture, or Enter to keep it. korin draws the
preview again with the new value:

--8<-- "docs-site/docs/generated/transcripts/reference/gates/values.prompt-6.html"

A new value must fit the value's kind:

| Kind | What to type |
|---|---|
| A param, an `ask`, a text or regex capture | One line. An empty line is the empty string. |
| A list (`lines`, `jq list`) | One item per line, then an empty line. Or one JSON array of strings, such as `["a", "b"]`; `[]` is the empty list. |
| JSON (`jq json`) | One line of JSON. |
| An expect | `y` or `n`. |
| A secret | Hidden input, as when korin asks for a secret. |

A secret or withheld value shows only as `«secret:name»` or `«withheld:name»`, never as its
text. You can still replace it.

At a `confirm`, the view also lists what the stage has found so far:

```korin title="values-confirm.korin"
--8<-- "docs-site/examples/reference/gates/values-confirm.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/values-confirm.prompt-3.html"

Each change is a `value_set` event in the [journal](journal.md), and a line in the report.

## Skipping a stage

Press `s` at a gate or a pause to skip the stage: nothing in it runs, and the run goes on with
the next stage. This is not the same as answering `n`, which stops the run.

A skipped stage makes no values. A later stage that reads one of them cannot run either: it
is a *dependent*, and korin lists it before anything changes:

```korin title="skip.korin"
--8<-- "docs-site/examples/reference/gates/skip.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/skip.prompt-2.html"

- `a` skips the stage and every dependent.
- `v` lists the values the dependents need, so you can set them by hand. A dependent whose
  values you set runs after all. Nothing is stored until you skip.
- Esc goes back to the gate, and forgets any value you set.

Here, the account was set by hand, so stage 2 still ran:

--8<-- "docs-site/docs/generated/transcripts/reference/gates/skip.html"

A read inside `when exists x` works without the value, so it does not make a dependent. An
`ask` answered in advance with `--param` keeps its answer when its stage is skipped.

Press `s` at a `confirm` to skip the rest of its stage. The steps before the `confirm` have
already run.

A stage's [`skip` line](file.md#skip-rules) can forbid skipping it, end the run when it is
skipped, or skip more stages with it. Without a terminal, skip stages with
[`--skip`](cli.md#korin-run).

## `gates all`

The default. Every stage has a gate.

## `gates mutating`

Only mutating stages have a gate. A stage that only reads still shows its preview, then
pauses: Enter, Space or `y` runs it. With `--yes`, the pause continues on its own.

A stage is mutating if any step in it is `mutate`, `script mutate` or `interactive`. Steps
inside `when`, `each`, `poll` and templates count, whether or not they will run.

```korin title="mutating.korin"
--8<-- "docs-site/examples/reference/gates/mutating.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/mutating.html"

Stage 1 only reads, so it paused for Enter. Stage 2 changes the deployment, so it asked
first; the transcript shows the run after `y`.

## Yes to every read: `Y`

Press `Y` (capital) at a pause, a gate or a `confirm` to answer yes, and to stop being asked
about stages that only read. For the rest of the run, a read-only stage runs as soon as it
comes, with no pause and no gate. A wizard that runs like a script then asks only where it
changes something.

`Y` never lets a change through unasked:

- A mutating stage still has its gate, even one made mutating by a template.
- Every `confirm` still asks.
- A failed stage with a `retry` line still offers `r`, `R` and `q`.
- In a guide, the pause before an `interactive` step still waits.

Here, `Y` at the preflight's pause lets "Before" and "After" run on their own, while
"Restart" still asks:

```korin title="all-reads.korin"
--8<-- "docs-site/examples/reference/gates/all-reads.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/all-reads.prompt-1.html"

--8<-- "docs-site/docs/generated/transcripts/reference/gates/all-reads.html"

Under `gates all`, `Y` at the first gate approves every later gate of a stage that only reads.
A wizard that only reads then asks once:

```korin title="all-reads-audit.korin"
--8<-- "docs-site/examples/reference/gates/all-reads-audit.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/all-reads-audit.html"

`Y` is for a person at the terminal. `--yes` approves every gate, mutating or not, and is
only for runs without a terminal. The [journal](journal.md) tells them apart.

## Trust: run a routine wizard straight through

A wizard you run often, such as a release, asks the same questions each time. `korin trust`
lets it run straight through:

```sh
korin trust publish.korin
```

From then on, a run of that wizard in a terminal opens its gates and pauses by itself. The
run log says so in its first lines, and each stage's banner says `approved (trusted)`:

```korin title="trusted.korin"
--8<-- "docs-site/examples/reference/gates/trusted.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/gates/trusted.html"

Trust skips gates and pauses, and nothing else:

- Every `confirm` and `ask` still asks.
- A failed stage with a `retry` line still offers `r`, `R` and `q`.
- In a guide, the pause before an `interactive` step still waits.
- Without a terminal, trust does nothing: `--yes` and `unattended allowed` still decide.

Trust holds while the wizard stays as it was. korin keeps a hash of the wizard, every module
it imports, every script a `script` step runs, whether by path or by name on `PATH`, and
every executable any step runs by path, such as `mutate ./deploy.sh`. A change to any of them
ends trust, and the run asks at its gates again. One that changes during a run gates its own
stage. An executable that a `read` or `mutate` step finds by name on `PATH`, such as
`kubectl`, is not part of the hash.

Trust is yours alone. It lives in your state directory (`$XDG_STATE_HOME/korin`, or
`~/.local/state/korin`), not in the wizard, so a teammate who runs the same wizard still
answers its gates. Run one trusted wizard with its gates with `korin run --gates`, and stop
trusting it with `korin trust --revoke`. An author can forbid trust with a
[`trust never`](file.md#trust-never) line.

Trust guards against the wizard changing, not against someone who can write files as you:
they could change the trust store itself.

## `mode guide`: no gates at all

A wizard with `mode guide` has no gates and shows no preview. It pauses before each stage,
and the stage runs when you press Enter, Space or `y`. A guide may only read: `korin check`
rejects `mutate` and `script mutate`, even inside a template. A `gates` line next to
`mode guide` is an error. See [Write a guide](../guides/walkthroughs.md).

## `korin plan`

`korin plan` prints every stage without running anything. It marks which stages are
mutating, which have a gate, and where a run can [start with `--from`](../guides/resume.md).

--8<-- "docs-site/docs/generated/transcripts/reference/gates/plan.html"

## Your own question: `gate`

A stage's `gate "<text>"` line replaces `Run stage 2?` with a question of its own, such as
`Replace api:2.3.1 with api:2.4.0?`. See [Gate text](file.md#gate-text).

## `confirm`: a gate in the middle of a stage

A [`confirm`](steps.md#confirm) step asks again partway through a stage, once earlier steps
have found values worth checking. It shows the steps still to come.

## Retrying a failed stage

A stage with a [`retry`](file.md#retry) line asks, when a step fails, whether to run again
from that step (`r`), from the stage's first step (`R`), or to stop (`q`). A retry needs no
new gate.

## Steps run in order

korin never reorders steps or stages. What the gate shows is what runs, in that order.

## Without a terminal

A gate needs a person. Without a terminal, korin runs only a wizard that declares
`unattended allowed`, and only when you pass `--yes`, which approves every gate. See
[Run in CI](../guides/ci.md).

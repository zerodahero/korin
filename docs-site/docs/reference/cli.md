# Command line

```text
--8<-- "docs-site/docs/generated/help/korin.txt"
```

Every command takes `--color auto|always|never`. `auto` colors a terminal, unless
`NO_COLOR` is set or `TERM` is `dumb`. `CLICOLOR_FORCE` colors output that is not a terminal.

Your [config file](config.md) can set the color, the starting view and `require-enter` for
every run.

## Output

`korin run` writes a run log that reads like a shell session, in your terminal's own
scrollback:

- **Each command is a `$` line** that you can paste into a shell, with its output under it.
  A secret shows as a shell variable, such as `"${TOKEN}"`; see
  [Secrets in the run log](secrets.md#secrets-in-the-run-log). The step's scratch directory
  shows as `${KORIN_OUT}`.
- **The `$` takes the color of how the command ended**: green for exit 0, the warning
  color for a non-zero exit that an `expect` accepted, a signal or a cancel, and red for a
  failure or a timeout. Any ending but exit 0 also gets an exit tag, such as `exit 22` or
  `exit 1 (expected)`, at the right edge of the `$` line. A command that took a second or
  more shows its time there too, as `exit 22 · 3.4s` or `12s`. When the `$` line has no room
  for it, the tag goes on the last output line. Without a terminal, the tag takes a line of
  its own, as `· exit 22`, and no time shows.
- **`↳` notes** under a command say which expect matched, and where a long output went.
- **Each stage opens with a banner** that says how its gate went, such as
  `━━ 2/4 Snapshot ━━━━ approved ━━`. Everything in the stage sits indented under it, except
  each `$`, which hangs in the margin so a command stands out from its output. A stage that
  ends well needs no closing line; one that is skipped or fails says so.
- **Captures show on one `→` line** under the command, such as `→ ready = 3  ·  wanted = 3`.
  Values you gave show the same way: `→ region = us-east-1  (asked)`.
- **`note`, `warn` and `record` show as messages**, each line after a `▌` bar, so they never
  read as command output: a note in italic, a warning after `▌⚠`, and a record after `▌✓`.
- **A long output folds.** A successful command with more than 12 lines shows its first 4,
  then `↳ +N lines · <journal file>`. A failed command shows every line. Press `o`
  at any prompt to open a folded output in full; see [Opening an item](#opening-an-item).
- **A poll leaves one line per try**, such as `↻ try 2 · 1s  ready = 2`, then the try that
  matched in full. See [`poll`](steps.md#poll).
- **The run ends with a short summary**: one line, then the journal's path.

A clean run ends like this:

```text
✓ Delete merged branches · 2 stages · 1s
  journal: ./.korin/runs/20260115T100000Z-delete-merged-branches
```

When the run went other than planned, by a skip, a failure, a retry, a cancel or a failed
check, the line takes the ending's color and every stage shows under it, with how it ended
and how long it took. What stopped the run, and the checks, print above that line:

```text
✗ Roll the api failed · exit 1 · 4s
 ✓ 1/2 Build  3s
 ✗ 2/2 Roll  failed
  journal: ./.korin/runs/20260115T100000Z-roll-the-api
```

In a terminal with color, the bottom of the screen always shows what runs now. While a
stage runs, a progress line sits under the run log. It shows the stage, the step running
now, the step to come, the step's number and the stage's time. Under it, the live window
shows the running command's `$` line, with its time once it passes a second, and the
newest lines of its output, dim:

```text
──────────────────────────────────────────────────────────────────────────────
 ▶ 2/4 Snapshot · step 2 of 3 · next: ⚠ aws rds wait db-cluster-snap…  2.2  0:42
$ aws rds create-db-cluster-snapshot --db-cluster-identifier prod           12s
  {
    "DBClusterSnapshot": {
```

The step to come shows without its kind; one that changes things shows `⚠` before its
command. A guide shows no step to come. On a narrow terminal the progress line drops parts
until it fits on one row: first the step to come, then a poll's time bar, then the number,
then the step count, then the stage's title.

Gates, `confirm`, pauses and dialogs show in the plan pane, in the same place, and are
erased once you answer, so the run log keeps one line for each.

Every prompt in the pane sits in a box, so a glance finds it under the run log. Its hint
names the answers, and `? keys` for the rest:

```text
╭──────────────────────────────────╮
│ ? Run stage 2? [y/N · ? keys]    │
╰──────────────────────────────────╯
```

Press `?` to see every key the prompt takes, and again to see only the answers. The choice
holds for the rest of the run:

```text
╭────────────────────────────────────────────────────────────────────────────╮
│ ? Run stage 2? [y/N · Y all reads · s skip · v values · f full · l legend] │
╰────────────────────────────────────────────────────────────────────────────╯
```

When the prompt's content is taller than the terminal, the hint also names `↑↓ scroll`. A
prompt that takes no keys beyond its answers has no `? keys`.

Set `icons nerd` in your [config file](config.md) to mark the pane and the progress line
with Nerd Font glyphs.

With `--color never` or `NO_COLOR`, or when output is not a terminal, there is no pane and
nothing is erased: korin prints every line in order, prints what a prompt asks about before
it asks, and folds nothing. The journal is always plain text.

### Compact view

In a terminal, the plan pane and the gates show paths and long values in a compact view, so
the commands are easy to read. The run log always shows them in full, so its `$` lines can be
pasted.

- **Paths shorten to a prefix.** The directory korin runs in shows as `<pwd>`, `$TMPDIR` as
  `<tmp>`, and your home directory as `~`. A param, `ask` or capture whose value is an
  absolute path with at least three parts, such as `/opt/ci/build`, shows as its name:
  `<build>/app.tar.gz`. The longest prefix wins.
- **A named prefix only starts a longer path.** When the value is the whole argument, as in
  `-C {build}`, it shows in full: there, the value is the point.
- **An argument too wide for its line is cut.** The view shows its start, then how many
  characters it hides: `…(+1.2k)`.

Press `f` at a gate, a `confirm` or a guide's pause to switch to the full view, which shows
every path and value as it runs. Press `f` again to switch back. The choice holds for the
rest of the run.

#### The legend

A legend says what each prefix stands for, as `<build> = ~/project/build`. It shows:

- under each gate's preview, for every prefix the preview uses;
- under a `confirm` or a pause, for every prefix it uses.

`~` never gets a legend line. Press `l` at a gate, a `confirm` or a pause to hide the legend,
and again to show it. The choice holds for the rest of the run. Set `legend #false` in your
[config file](config.md) to start with it hidden. The full view has no legend.

```korin title="compact.korin"
--8<-- "docs-site/examples/reference/cli/compact.korin"
```

At the gate of stage 2:

--8<-- "docs-site/docs/generated/transcripts/reference/cli/compact.prompt-2.html"

The view changes only what the plan pane and the gates show. The run log and the journal
always hold the full command:

```json
--8<-- "docs-site/docs/generated/transcripts/reference/cli/compact.events.jsonl:11:11"
```

A run without a terminal, such as in CI, always shows the full view.

### Opening an item

Press `o` at a prompt to open a script of the stage to come, or an output folded so far.
With more than one, korin lists them, each with its kind. Type a number and press Enter to
open it; press Esc to go back at once, or Enter with no number.

- **`script`**: a script step's file.
- **`markdown`**: a `.md` script, or the output of a command with an `output markdown` line
  (see [`output`](options.md#output)).
- **`json`**: an output whose stdout parses as JSON, or one whose command has an
  `output json` line. Its opener gets stdout alone, so stderr cannot break the format.
- **`text`**: any other output.

Each kind opens in the program your [config file](config.md#keys)'s `open` block names for
it, such as `nvim -R` for scripts or `jnv` for JSON. A kind with no program opens in the
pager. The program gets a redacted copy, named with the kind's extension.

## `korin run`

```text
--8<-- "docs-site/docs/generated/help/run.txt"
```

- `--param name=value` gives a param, or answers an `ask` in advance. Repeat it for each
  value. Secret values are never taken here: use `KORIN_SECRET_<NAME>`.
- `--yes` approves every gate. It works only without a terminal, for a wizard that declares
  `unattended allowed`. See [Run in CI](../guides/ci.md).
  In a terminal, press `Y` at a prompt instead: it stops the prompts of stages that only read,
  and keeps every other. See [Yes to every read](gates.md#yes-to-every-read-y).
- `--from <stage>` starts at a later stage, by title or number. See
  [Resume after a stop](../guides/resume.md). `--from` with no stage lets you pick one: see
  [Pick a start](#pick-a-start).
- `--skip <stage>` skips a stage, by title or number. Repeat it for each stage. See
  [Skipping a stage](gates.md#skipping-a-stage).
- `--set name=value` gives a capture or an expect of a skipped stage, so the stages that
  read it can still run. A list is a JSON array of strings, JSON is JSON text, and an expect
  is `true` or `false`. A secret capture takes `KORIN_SECRET_<NAME>` instead.
- `--skip-preflight` skips the [preflight](file.md#preflight).
- `--script-lines <n>` shows a script in full at its gate when it has at most `n` lines. The
  default is 20, and `0` never shows one. See [`script`](steps.md#what-the-gate-shows).
- `--kill-grace <seconds>` sets how long korin waits between `SIGTERM` and `SIGKILL` when it
  stops a command.
- `--gates` asks at every gate and pause as usual, even when [`korin trust`](#korin-trust)
  covers the wizard. It lasts for this run only.
- `--require-enter` makes gates and `confirm` take `y` or `n` followed by Enter, instead of a
  single key, and `f` followed by Enter switches the view. `Y` followed by Enter is yes to
  every read. A pause then continues on an empty line or on `y`. Setting `KORIN_REQUIRE_ENTER=1` does the same.

korin checks `--from`, `--skip`, `--skip-preflight` and `--set` before anything runs, even
the preflight. Without a terminal, a skip that leaves a later stage without a value it reads
stops the run there: give the value with `--set`, or skip that stage too.

| Exit code | Meaning |
|---|---|
| 0 | The run completed, or ended early because a `skip ends` stage was skipped. |
| 1 | The run stopped: a gate was declined, a command failed or timed out, an `assert` was false, a poll ran out of time, or korin could not start the run. |
| 3 | The run completed, or ended early, and a [`check`](steps.md#check) failed. |
| 130 | The run was cancelled: Ctrl-C, or korin received `SIGTERM` or `SIGHUP`. |

When a run stops, korin prints why, the step, and the journal path. A cancel wins over a
failure, and a failure wins over a failed check: a run that fails after a failed check exits
1.

### Pick a start

`--from` with no stage lists the wizard's stages. Move with the arrow keys or `j` and `k`,
and press Enter to start at the highlighted stage. `q` or Esc quits before anything runs:
no preflight, and no journal.

```korin title="pick.korin"
--8<-- "docs-site/examples/reference/cli/pick.korin"
```

Under the list, korin names the values a run that starts there may ask for: the ones that
earlier stages would have made. A value you give with `--set` or `--param` is left out. In a
wizard with [`check`](steps.md#check) steps, each row also says how many checks the stage
holds.

--8<-- "docs-site/docs/generated/transcripts/reference/cli/pick.prompt-2.html"

The wizard can go in the stage's place, so you can add `--from` to the end of a command
without moving anything:

```sh
korin run pick.korin --from
korin run --from pick.korin
```

A path in the stage's place counts as the wizard only when the command has no wizard of its
own, the path ends in `.korin`, and the file exists. Otherwise it is a stage's title.

The list needs a terminal. Without one, give the stage: `--from Test`.

### Ctrl-C

Ctrl-C during a command stops that command and the run: korin sends `SIGTERM` to the command
and every process it started, waits for the grace period, then sends `SIGKILL`. A second
Ctrl-C skips the wait. During an `interactive` step, Ctrl-C goes to the program, not to
korin.

## `korin check`

```text
--8<-- "docs-site/docs/generated/help/check.txt"
```

`korin check` parses the wizard, expands every template, and runs every check without running
any command. It exits 1 if it finds an error. `--from <stage>` also checks that a run can
start at that stage. `--from` with no stage lets you [pick one](#pick-a-start), except with
`--format json`.

Warnings point at something that works but likely reads worse than it could. They do not
change the exit code. One warns about a `confirm` that opens a gated stage: the gate has just
asked, so the person answers the same question twice.

```korin title="confirm-twice.korin"
--8<-- "docs-site/examples/reference/cli/warn/confirm-twice.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/cli/warn/confirm-twice.html"

Put the question in a [`gate` line](file.md#gate-text) instead. A `confirm` after a step that
found something to check is what `confirm` is for, and does not warn:

```korin title="confirm-after-read.korin"
--8<-- "docs-site/examples/reference/cli/warn/confirm-after-read.korin"
```

`--format json` prints diagnostics as JSON, one object per problem, for tools and coding
agents:

```json
--8<-- "docs-site/docs/generated/check-json.txt"
```

## `korin plan`

```text
--8<-- "docs-site/docs/generated/help/plan.txt"
```

`korin plan` prints every stage and step, with placeholders for values not known until the
run. It marks each stage as mutating or read-only, with a gate, without one, or with a
guide's pause, and whether a run can start there with `--from`. See [Gates](gates.md#korin-plan) for an example.

## `korin trust`

```text
--8<-- "docs-site/docs/generated/help/trust.txt"
```

`korin trust <file>` lets the wizard run without its gates and pauses, in a terminal, until
the wizard, a module it imports, a script it runs, or an executable it runs by path changes. `confirm`, `ask` and retry
prompts still ask. See [Trust](gates.md#trust-run-a-routine-wizard-straight-through).

```sh
korin trust release.korin
korin trust --list
korin trust --revoke release.korin
```

`--list` shows each trusted wizard, when you trusted it, and whether it is still `current`.
A `stale` wizard changed since; run `korin trust` on it again once you have read the change.

The store is a file in `$KORIN_STATE`, else `$XDG_STATE_HOME/korin`, else
`~/.local/state/korin`; each must be an absolute path to count. korin creates it readable by
you alone, and trusts nothing when the store or its directory belongs to another user, when
others may write to it, or when it is not a trust file. `korin trust` exits 2 when it refuses:
for a wizard with [`trust never`](file.md#trust-never), a script or program it cannot read, or a store it
cannot use.

## `korin fmt`

```text
--8<-- "docs-site/docs/generated/help/fmt.txt"
```

See [Formatting](file.md#formatting) for what it changes.

## `korin modules`

```text
--8<-- "docs-site/docs/generated/help/modules.txt"
```

See [Standard library](stdlib.md).

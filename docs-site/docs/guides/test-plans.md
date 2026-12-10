# Run a manual test plan

A manual test plan has the same shape each time: set up some data, then test by hand, one
thing after another, and write down what you found. A wizard can hold the whole plan. korin
runs the setup commands, shows each test, and records pass, fail or skip in the run's
report.

```korin title="plan.korin"
--8<-- "docs-site/examples/guides/test-plans/plan.korin"
```

## Set up in a stage

Seed the data in stage 1, with its own gate. Do not use the preflight: it runs again on
every run, even one that starts later with `--from`, and it may only read.

Values the setup captures, such as `job` here, go into the checks' text. Each check then
names the exact record to open.

## One check per test

Each [`check`](../reference/steps.md#check) is one thing to test by hand. Its lines say what
to do, what to look for, and what counts as a pass. Mark it with one key: `p` pass, `x`
fail, `-` skip. A fail opens a note box, so the report says what went wrong.

Group checks into a stage per role or area, such as "Apply as a candidate". A plan that
only reads after its setup can use `gates mutating`, so the setup asks once and each later
stage only pauses.

## At the end

After the last stage, korin shows the counts and waits. Press `b` to change a mark given in
haste, or Enter to finish:

--8<-- "docs-site/docs/generated/transcripts/guides/test-plans/plan.prompt-8.html"

A failed check does not stop the plan, but the run exits 3, and the run log names the
report:

--8<-- "docs-site/docs/generated/transcripts/guides/test-plans/plan.html"

The report's Checks table lists every check, with its mark and note:

```markdown
--8<-- "docs-site/docs/generated/transcripts/guides/test-plans/plan.report.md"
```

## Test again

To test one area again after a fix, start at its stage with `--from`. The setup does not run
again, so give the values it made with `--set`:

```sh
korin run plan.korin --from "Review as the employer" --set job=job-42
```

A plan that must undo its setup can end with a stage that does, and reach it with `--from`
when a run stops early.

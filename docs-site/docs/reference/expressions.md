# Expressions

Expressions appear in `when`, `assert`, and a poll's `until` and `fail`. They are small on
purpose: comparison and logic, no arithmetic. Anything more goes through a
[jq capture](captures.md) or a [`script`](steps.md#script).

```korin title="rules.korin"
--8<-- "docs-site/examples/reference/expressions/rules.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/expressions/rules.html"

## Operands

- **Names:** params, captures, `ask` values, and template exports such as `web.ready`. Write
  them bare: `replicas`, not `{replicas}`.
- **Expects:** an expect's name is `true` when it matched.
- **Environment values:** `env.NAME` reads the variable `NAME`, as in `env.API_URL`. See
  [Environment values](#environment-values).
- **Literals:** strings in double quotes (`"OPEN"`), numbers (`2`, `0.5`), and lists of
  strings (`["staging", "production"]`).

## Operators

| Operator | Example | Meaning |
|---|---|---|
| `==`, `!=` | `state == "OPEN"` | Compare text. `2` and `"2"` are equal. |
| `<`, `<=`, `>`, `>=` | `replicas >= 2` | Compare numbers. A value that is not a number stops the wizard. |
| `in` | `env in ["staging", "production"]` | The value is an item of the list. The list can also be a list capture. |
| `~` | `image ~ /:latest$/` | The value matches the regex. |
| `exists` | `exists owner` | An [optional capture](captures.md#optional-captures) has a value. |
| `and`, `or`, `not` | `not (a or b)` | Logic. Use parentheses to group. |

`not` binds tighter than `and`, and `and` tighter than `or`. When in doubt, add parentheses.

A regex can match another value as literal text with `{name}`, as in `image ~ /^{registry}\//`.
See [Values in a filter](captures.md#values-in-a-filter).

## Environment values

`env.NAME` reads an environment variable when the condition runs. It works only in a condition:
a `when`, an `assert`, or a poll's `until` or `fail`.

```korin title="env.korin"
--8<-- "docs-site/examples/reference/expressions/env.korin"
```

--8<-- "docs-site/docs/generated/transcripts/reference/expressions/env.html"

- **An unset variable** reads as `""`.
- **An [env file](file.md#env-files)** adds a dotenv file to read after the environment.
- **`exists env.NAME`** is true when the variable is set and not empty.
- **The value never shows.** A gate shows `env.API_URL` by name. A failed `assert` says, for
  each variable its condition read, whether it was set and where from, as in
  `env.API_URL: set, from the environment`. It never prints the value, since any variable
  may hold a credential.
- **Commands already get the environment** korin runs in, so `{env.NAME}` is not allowed in a
  command or a message. `korin check` says so.
- **`env.KORIN_SECRET_*` is refused.** A secret reaches a wizard as a
  [secret param](secrets.md).
- **`env` is reserved**: no import or template alias may be named `env`. Rename one with `as`,
  as in `use "./env.korin" as config`.

## Values and their text

Every value compares by its text. A number from a jq capture is in jq's canonical form, so
`.replicas` gives `4`, and a boolean gives `true` or `false`. Compare booleans with
`draft == "false"`. A `jq json` capture compares as compact JSON text.

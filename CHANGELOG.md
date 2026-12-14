# Changelog

Notable changes to korin, by release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [0.5.0] - 2026-12-14

### Features

- Better output formatting (#5)
## [0.4.0] - 2026-12-10

### Features

- Add checks and trust (#4)
## [0.3.0] - 2026-11-30

### Features

- Y continues a pause
- Y answers yes to every read
- A stage's gate line asks its own question
- Korin check warns on a confirm that repeats the gate
- Env.NAME reads an environment variable in a condition
- Env file lines feed env.NAME from a dotenv file
- Hang the $ in the run log's left margin
- Step numbers sit dim at the right edge

### Fixes

- Regenerate the grammar with each release's version
- The docs lexer reads env.NAME
- Redact and escape every env file and gate line before it shows
- Env file paths keep their .. for the OS to resolve
- A byte order mark no longer hides an env file's first key
- Step ids stay on rows that end in a continuation mark or a tab

### Documentation

- Publish the packslip signer fingerprint in SECURITY.md
- Show the README's gate in the new shape
- Show the Y hint and right-edge ids, and let env file repeat
- Add step line, step id, gate text, env snapshot and env read to the glossary
## [0.2.0] - 2026-11-24

### Features

- Show the length of hidden input
- Read a user config file
- Pause on read-only stages under gates mutating
- Show a legend for path prefixes
- Add the values view
- Add the preflight block
- Skip stages, with skip rules, --skip, --set and a prompting --from
- Show scripts at the gate, open them in a pager, and pin them
- Write the run log as a shell session
- Replace the ghost and footer with a plan pane
- Show gates, confirms and pauses in the plan pane
- Run dialogs in the plan pane and leave one record each
- Show a running command in a live window and fold long output
- Open folded outputs from the o picker
- Show poll tries as one line each, with the poll's state in the pane
- End the run with a summary, and give the pane back after interactive
- Group the run log under stage banners
- Lay out the words after -- as a nested command
- Show pane steps without their kind, and mark mutating ones
- Set say lines apart with a bar and italic accent text
- Tag each command with how it ended
- Draw a box around the live prompt
- Open each item in the o picker with its own program
- Let a stage opt in to retry after a failure
- Filter values (#3)

### Fixes

- Drop the intro's legend line
- Drop the exit 0 tag, and let Esc leave a number prompt at once

### Documentation

- Describe the run log, the plan pane, folds and poll tries
- Describe retry, output, openers, icons and the new run log marks
- Put a blank line between CONTRIBUTING's list items
## [0.1.2] - 2026-11-11

### Features

- Break long positional arguments onto their own lines
- Color the executable, quoted arguments and path prefixes
- Show a compact view of paths and huge values in the terminal
- Add mode guide, a read-only walkthrough with no gates

### Documentation

- Document mode guide and the compact view
## [0.1.1] - 2026-11-11

### Features

- Make stages stand out and long commands readable
- Answer gates with a single key
## [0.1.0] - 2026-11-10

### Features

- Korin v1 (#1)
- Carbonfox colors and a live, prompt-style run view

### Fixes

- Explain that on takes an expect name
- Keep the journal's event kind on command_start

### Documentation

- Note about name
- Add conform.nvim setup
- Bump for v0.1

### CI

- Mirror the tree-sitter grammar to its own repo


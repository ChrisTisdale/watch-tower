# Watch Tower

Watch Tower is a desktop viewer for tailing and searching log files, written in Rust with GPUI (through `gpui-kit`). It runs on macOS, Windows and Linux (Wayland and X11).

Before changing anything the user sees, read `crates/watch-tower-ui/AGENTS.md`. For system packages and setup, see `docs/getting-started.md`.

## Workflow

1. Branch from an up-to-date `main`.
2. Make the change, with tests and any documentation it affects.
3. Regenerate the [generated files](#generated-files) it affects.
4. Run the [checks](#checks).
5. Read the full diff against the [code style](#code-style).
6. Commit, and report what you tested and what you could not, including platforms.

## Commands

Run the app with its own configuration and state folders, so it doesn't use the user's settings:

```sh
WATCH_TOWER_CONFIG_DIR="$PWD/target/dev-profile/config" \
WATCH_TOWER_STATE_DIR="$PWD/target/dev-profile/state" \
cargo run --bin watch-tower -- path/to/file.log
```

Run some of the tests:

```sh
cargo nextest run -p watch-tower-tail   # one crate
cargo nextest run some_test_name        # matching tests
```

### Checks

All of these must pass before a change is done:

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo nextest run --locked
cargo test --doc --locked
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked
typos
```

CI runs them on Linux and Windows only. Run them on macOS for changes to macOS code. After changing dependencies, also run `cargo deny check`.

### Generated files

Never edit these by hand. CI fails if they are out of date.

| After changing | Run | Updates |
| --- | --- | --- |
| Configuration types | `cargo xtask schema` | `docs/config.v1.schema.json` |
| Command line options | `cargo xtask man` | `resources/man/watch-tower.1` |
| Dependencies | `cargo xtask licenses` | `resources/third-party-licenses.md` |

### Sample logs

`cargo xtask generate-sample-logs` writes logs for manual testing to `target/sample-logs/`:

| File | Use it to check |
| --- | --- |
| `app.log`, `events.jsonl` | Ordinary text and JSON logs |
| `levels.log` | Highlight rules |
| `text.log` | Colors, tabs, Unicode and line endings |
| `hostile.log` | Control characters and invalid UTF-8 |
| `long-lines.log`, `many-matches.log` | The line length and search result limits |
| `empty.log` | An empty file |
| `utf16.log`, `utf16-be.log`, `utf32.log`, `utf32-be.log` | Encodings detected from the byte order mark |
| `utf16-no-mark.log`, `windows-1252.log`, `shift-jis.log` | Encodings that have to be chosen |
| `large.log` | Speed and memory. Add `--include-large`, with a size if 1 GB is too much, such as `--include-large 500MB` |

Existing files are kept. After changing the generator, pass `--existing replace`.

To test following a log, write to one while the app has it open:

```sh
python3 scripts/log-writer.py target/sample-logs/live.log --count 200 --seed 1
```

Add `--truncate-every N` or `--rotate-every N` to test a log that is emptied or replaced. Without `--count`, it runs until it is stopped.

## Architecture

| Path | Responsibility |
| --- | --- |
| `watch-tower/` | The executable: hands files to the running process, or becomes it |
| `crates/watch-tower-ui` | Everything drawn with GPUI |
| `crates/watch-tower-tail` | Reading, indexing and following files |
| `crates/watch-tower-search` | Searching files |
| `crates/watch-tower-text` | Escaping text and preparing lines for display |
| `crates/watch-tower-config` | Settings and setting up the diagnostic log |
| `crates/watch-tower-log` | Formats and files of the diagnostic log |
| `crates/watch-tower-directories`, `crates/watch-tower-paths` | Application folders and path handling |
| `crates/watch-tower-cli` | Command line parsing |
| `crates/watch-tower-ipc` | The protocol between a launch and the running process |
| `crates/watch-tower-platform` | Operating system integration |
| `crates/watch-tower-localization` | Translations and number formatting |
| `crates/watch-tower-build` | Helpers for build scripts |
| `xtask/` | Workspace tasks |

- Put logic that doesn't need GPUI in a crate other than `watch-tower-ui`, where it can be tested without a window.
- Put unsafe code in `watch-tower-platform` only.
- Read logs through `LogSource`, not file paths, in tailing and search.

## Performance

Logs can be larger than memory, grow quickly, and sit on network shares that stop responding.

- Read, scan, copy and search logs on GPUI's background executor, never on the UI thread. This includes checking that a file exists. The UI must keep working if a read never returns.
- Read lines through the paged index and its bounded cache, and search by streaming from disk. Never load a whole log into memory.
- Limit everything a log can make grow, such as line length, search results and copied text. Follow the existing `MAX_*` constants, and tell the user when text or results are cut off.
- When a file grows, continue scanning and searching from where the last run ended. Start over only if the file was truncated or replaced, or the query changed.
- Draw only the visible rows, with `uniform_list`. Keep file access and other slow work out of `render`.
- Redraw and request animation frames only for a visible change, and group bursts of file changes into one update.

## Code style

`cargo fmt` and clippy enforce most of the style. Follow these rules as well:

- **Lints:** fix the cause of a warning. Don't add `#[allow]` or `#[expect]`, or relax the lint configuration, without the user's approval; to ask, give the lint, the location and why it can't be fixed. Generated code is exempt.
- **Comments:** write none by default, including in tests. Add one only if the `missing_docs` lint requires it, or to explain a constraint that the code can't show and a later edit could break. Remove comments that don't meet this from code you change.
- **Blank lines:** put one between items with a body, and after a multi-line statement or block when more code follows. Put none between match arms, consecutive asserts or one-line statements.
- **Imports:** import preludes with a wildcard (`use gpui_kit::prelude::*;`). Use no other wildcards, except `use super::*` in tests.
- **Builders:** name methods that take parameters `with_*`. Provide defaults through the `Default` trait.
- **On/off settings:** use `Toggle`, not `bool`.
- **Errors:** define them as `snafu` enums. Don't unwrap, expect, panic or print to standard output outside tests.
- **Dependencies:** check whether an existing one does the job before adding another, and declare shared versions in the root `Cargo.toml`. Use `grep::regex` for regular expressions, not the `regex` crate.
- **License header:** start every source file with the GPL header used in the other files. Update the copyright year in each file you change.

## Documentation

`docs/` is for users of the app. Keep it brief, and keep design notes and reviews out of it. Update it together with the behavior it describes:

- `configuration.md` for settings
- `command-line.md` for command line options
- `shortcuts.md` for keyboard shortcuts
- `text-encodings.md` for the encodings logs can be read in
- `getting-started.md` for setup, building and running

## Git

- Start commit subjects with a conventional commit type: `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `style:`, `build:`, `ci:` or `chore:`.
- Stage files by name, not with `git add -A`.
- Get the user's approval before each push, and again if the change has grown since.
- Never open a pull request or an issue. Tell the user that they need to open it themselves. Pull requests use `main` as the base.

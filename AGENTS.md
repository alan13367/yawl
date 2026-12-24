# Repository guide

## Project

Yawl is one Cargo package with a Rust 2024 library target and binary target for macOS, Linux, and Windows, plus the desktop app in `desktop/`, a separate workspace with its own lockfile so that building the `yawl` command never downloads its UI framework. It uses blocking I/O and targets Rust 1.99.1 or newer. Keep the binary small and the direct dependency count low and avoid over-engineering the codebase.

Never spawn subagents if not explicitly requested by the user.

## Layout

Each source file except the tests opens with a `//!` comment that says what it does. This is the map; for the files in a directory, run `rg -m1 '^//!' src/tools`.

- `src/main.rs` only calls `yawl::main`. `src/lib.rs` declares every module crate-private and exports `main` and the `desktop` module, so the compiler reports unused code
- `src/app.rs`, `cli.rs`, `print_mode/`, `inspect/`, `onboarding/`, `doctor/`: startup, arguments, one-shot runs, commands that run no turn, first-run setup, and config repair
- `src/agent.rs`: the `Agent` facade, with one `run(TurnRequest)` entry point for every kind of turn. In `agent/conversation/`, `turn.rs` is the turn lifecycle and `step.rs` handles one model response
- `src/session.rs`, `session/`: append-only logs that own the history. An event is written first, then applied by `SessionState::apply` in `state.rs`, which replay also uses. `compaction.rs` holds summaries and the trimming of old tool output, `checkpoint.rs` the `/undo` pre-images
- `src/prompt.rs`: the system prompt, skill catalog, and `AGENTS.md` injection
- `src/provider/`: the provider-neutral protocol, retries, and HTTP, with wire translation in `anthropic.rs`, `openai.rs`, and `codex/`
- `src/config/`: on-disk schema, loading and merging, storage, and validated changes
- `src/chat.rs`, `chat/`: a live session with nothing about the terminal in it. `chat/job.rs` runs each job on a worker thread that owns the `Agent` until it settles
- `src/tui/`: the terminal app. `controller.rs` is the single event loop, `worker.rs` handles input while a job runs, and `render/`, `picker/`, `commands/`, `git/`, `subagents/`, `setup/`, and `remote/` hold one feature each. A `window.rs` file gives the desktop app its parent's feature as plain data
- `src/desktop.rs`, `src/desktop/types.rs`: everything the desktop app uses of this library
- `desktop/src/`: the window, drawn with Rune (pinned to a commit). `app.rs` holds its state and actions, `main.rs` the layout, and the other files one part each. `desktop/icon/yawl.png` is made from `yawl.svg`, and `desktop/package-macos.sh` builds `Yawl.app` and `Yawl.dmg`
- `src/tools/`: `registry.rs` builds each step's tools and dispatches calls, `exec.rs` is the one child-process runner, and each tool has its own file or directory
- `src/subagent/`, `background.rs`, `cancellation.rs`: subagents, background shells, and interrupt tokens
- `src/crypto.rs`: the choice between `ring` and `graviola`; nothing else names either
- `src/text.rs`, `paths.rs`, `terminal_mode.rs`, `trust.rs`, `skills.rs`, `image.rs`: shared helpers
- `src/skill_export.rs` and `skill_export/SKILL.md`: the skill that teaches other harnesses to call Yawl, which Yawl's own skill discovery skips
- `README.md`: user-facing behavior and contracts

Most tests live in `#[cfg(test)]` modules beside their implementation. TUI cross-module tests use focused `*_tests.rs` modules under `src/tui/` so production visibility stays narrow. `src/test_support.rs` holds crate-wide test helpers (unique temp directories and local HTTP request and response writers), and `src/tui/test_support.rs` holds the agent fixture shared by TUI tests. Git unit tests follow their owning child modules; `src/tui/git/test_support.rs` contains shared test-only repository helpers, and `src/tui/git_tests.rs` covers dashboard behavior across children.

## Commands

```sh
cargo fmt --all --check
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --no-default-features --features graviola -- -D warnings
(cd desktop && cargo fmt --all --check && cargo test --all-targets && cargo clippy --all-targets -- -D warnings)
cargo run -- --help
cargo install --path .
(cd desktop && cargo run -- PROJECT)     # the desktop app
```

Run `cargo fmt --all` after editing Rust, in `desktop/` too: Cargo does not reach it from the root. After making code changes, run `cargo install --path .` before manual testing so the local `yawl` command uses the new build. Do not edit generated files under `target/`.

## Code rules

- Follow existing module boundaries and Rust naming conventions. Organize by responsibility, not by file size alone.
- Keep `main.rs` a one-line call into the library, and keep library modules crate-private except `desktop`.
- Keep `agent.rs`, `provider/mod.rs`, `config.rs`, `tui/mod.rs`, `tui/git.rs`, `tui/picker.rs`, `tui/commands.rs`, `tui/render.rs`, `tui/tool_view.rs`, `tools/mod.rs`, `tools/files.rs`, `tools/web.rs`, `tools/browser.rs`, `subagent/manager.rs`, `onboarding.rs`, and `doctor.rs` as facades. Put implementation in their private child modules.
- Preserve established public paths when moving code. Re-export from the facade instead of forcing callers to follow the internal layout.
- Prefer sibling visibility through `pub(super)` over widening internal APIs to `pub(crate)` or `pub`.
- Prefer the standard library over a new dependency. Commit `Cargo.lock` when dependencies change.
- Return errors for recoverable failures. Avoid `unwrap()` in production paths.
- Keep blocking I/O interruptible where the surrounding code supports `Ctrl+C`.
- Add a `// SAFETY:` comment to every `unsafe` block and keep its scope minimal.
- Add focused tests for behavior changes. Preserve provider streaming, session replay, config merging, and terminal escape sanitization invariants.
- Change session history or state only by recording an event; `SessionState::apply` is the only place an event takes effect, for live sessions and replay alike.
- Send untrusted text to the terminal through `crate::text`, and run child processes through `tools::exec::run`. Background shells and the `browser` tool, which talk to a live child, start it in a `background::Group` instead. Build shell invocations with `tools::exec::shell_command`, build every ureq agent with `provider::cancellable_agent`, and canonicalize paths with `crate::paths::canonicalize`.
- Keep OS-specific code in private `unix.rs` and `windows.rs` children selected with `#[cfg(unix)]` and `#[cfg(windows)]`, or in small paired functions, and keep the logic they share testable on every platform. Gate tests that need POSIX behavior with `#[cfg(unix)]`. Windows code must at least type-check for `x86_64-pc-windows-msvc`.
- Define slash commands only in `tui/commands/table.rs`.
- Take the project directory from `Config::work_dir`, or a directory passed down from it. Only startup and the terminal front end may read the process's own directory: one process can serve several projects.
- Keep behavior in the library and only drawing in `desktop/`. A feature that the terminal app gets should reach the window through a `window.rs` child, as plain data from `src/desktop/types.rs`.
- Keep `src/chat` free of terminal code. Logic every interactive front end needs belongs there; layout, keys, menus, and the bell belong in `src/tui`.
- Advertise `web_search` and `web_fetch` in the system prompt only when the current registry actually contains those builtins, not merely when `web_browsing` is enabled in config.
- Keep machine-readable output stable: add JSON fields rather than renaming or removing them, print it through `crate::text::json_line`, and keep `skill_export/SKILL.md` in step with the CLI (its tests check every flag it names against `--help`).
- Update `README.md` when changing CLI behavior, configuration, slash commands, or the custom-tool manifest contract. When a file's job changes, update its `//!` comment; update this file when the map above changes.

Before editing, check `git status` and preserve unrelated work. Before finishing, run the validation commands above and review `git diff`. Changes to the library need the ones in `desktop/` as well, since the app builds against it.

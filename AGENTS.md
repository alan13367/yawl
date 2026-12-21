# Repository guide

## Project

Yawl is one Cargo package with a Rust 2024 library target and binary target for macOS, Linux, and Windows, plus the desktop app in `desktop/`, a separate workspace with its own lockfile so that building the `yawl` command never downloads its UI framework. It uses blocking I/O and targets Rust 1.99.1 or newer. Keep the binary small and the direct dependency count low and avoid over-engineering the codebase.

Never spawn subagents if not explicitly requested by the user.

## Layout

- `src/main.rs`: one-line binary that calls `yawl::main`. `src/lib.rs` declares every module crate-private and exports only `main` and the `desktop` module, so the compiler reports unused code
- `src/app.rs`: startup, session selection, and TUI/print-mode dispatch
- `src/cli.rs`, `src/project_trust.rs`: argument parsing with `--help` text and output formats, and project trust resolution (the question itself is a `tui/setup.rs` screen; inspection resolves it quietly)
- `src/print_mode.rs`: one-shot runs: prompt and bounded stdin reading, `--timeout`, the outcome, and the JSON result object. `print_mode/text.rs` streams plain text, `print_mode/json.rs` turns turn events into JSON lines, and `print_mode/report.rs` collects the final answer, tool counts, edited files, and usage from the events
- `src/exit_status.rs`: process exit codes and the error kinds machine-readable output reports
- `src/inspect.rs`, `src/inspect/`: non-turn commands for people and other agents: `--check` readiness, `--list-models` with optional provider probes, and the session, preset, and tool listings
- `src/skill_export.rs`: the compiled-in `skill_export/SKILL.md` that teaches other harnesses to call Yawl, with `--print-skill` and `--install-skill` targets. Yawl's own skill discovery skips it
- `src/agent.rs`: `Agent` facade: one `run(TurnRequest)` entry point for every kind of turn, plus session, undo, and config operations
- `src/agent/conversation.rs`, `events.rs`: conversation state over a session (a file for the main agent, memory-only for subagents), session switching, undo, and streamed turn events
- `src/agent/conversation/turn.rs`, `conversation/step.rs`: the turn lifecycle (`TurnRequest`, preamble, per-step preparation, provider request with retries, tool execution, compaction) and one model step (`classify` plus one handler per step kind)
- `src/agent/conversation/goal.rs`, `conversation/plan.rs`, `conversation/steer.rs`, `conversation/recovery.rs`, `conversation/context.rs`, `conversation/verify.rs`: goal and planning helpers, live steering, undo and tool-result recovery, context estimates, and the `verify_command` check at the end of a turn
- `src/chat.rs`: `Chat`, what a live session looks like right now (transcript, queue, steers, goal and plan, usage), with nothing about the terminal in it. Interactive front ends build on this module
- `src/chat/job.rs`: `RunningJob` runs a turn, `/compact`, a subagent follow-up, a browser download, or a `!` command on a worker thread that owns the `Agent`, so code that runs meanwhile cannot reach the agent. It steers and cancels the job, and settling returns the agent with what the front end should do next. Dropping it stops the job
- `src/chat/transcript.rs`, `chat/update.rs`, `chat/search.rs`, `chat/diff.rs`, `chat/submission.rs`: transcript reduction from replayed messages and live events, turn events as owned updates, background transcript search, edit-diff calculation with context elision, and submitted messages with their staged images
- `src/chat/shell.rs`: `!` commands on the worker thread: runs the command through `tools/user_command.rs`, decodes each output stream into the live transcript entry, records the run, and decides whether the model replies
- `src/desktop.rs`, `src/desktop/types.rs`: everything the desktop app uses of this library. `open_workspace` and `resume_workspace` lead to a `Session`, the project trust question, or provider `Setup`; `workspaces` lists projects and the scratch group, and `last_workspace` names the one used before. Scratch chats have stable workspace roots but per-session working directories; the types are plain data already safe to show
- `desktop/src/`: the window, drawn with Rune (pinned to a commit). `app.rs` holds its state and what the user's actions do, `main.rs` the layout, and the other files one part each: `sidebar.rs`, `projects.rs` (the sidebar's workspace list, and moving between sessions, where one at work goes on in the background), `timeline.rs` (which rows the conversation has, with the work of each turn grouped apart from its answer), `transcript.rs`, `composer.rs`, `settings.rs`, `icons.rs`, `menu.rs`, `question.rs`, `start.rs`, `remote.rs`, `git.rs`, `panel.rs` (what the side panels share), `processes.rs`, and `subagents.rs`. `timeline.rs` lays out the session and a subagent's log alike, through its `Talk` trait
- `desktop/icon/`, `desktop/package-macos.sh`: the logo, with `yawl.png` made from `yawl.svg`, and the script that builds `Yawl.app` and `Yawl.dmg`
- `src/prompt.rs`: compact system prompt, skill catalog, and `AGENTS.md` instruction injection
- `src/provider/mod.rs`: stable provider facade and re-exports
- `src/provider/types.rs`, `streaming.rs`, `resolution.rs`, `http.rs`: provider-neutral protocol, retries, provider selection, and SSE/HTTP support
- `src/provider/http/interruptible.rs`, `http/ready.rs`, `http/scenarios.rs`: `cancellable_agent`, whose connector fails blocked reads within 100 ms of cancellation or a stall without signals; the Windows TCP transport that waits with `WSAPoll` instead of receive timeouts; and the request scenarios both connector chains are tested against
- `src/provider/anthropic.rs`, `openai.rs`: provider-specific wire translation
- `src/provider/codex/`: Codex facade with separate OAuth, model catalog, Responses, and remote compaction modules. `codex/auth/windows.rs` opens the login page with `ShellExecuteW`
- `src/config.rs`: effective `Config` facade and stable re-exports, including project/scratch workspace identity and session scope
- `src/config/types.rs`, `schema.rs`, `loading.rs`, `storage.rs`, `change.rs`: runtime types, on-disk schema, merge logic, JSON storage, and validated mutations. Scratch loading reads global config only and preserves its explicit root across reloads; trust is settled per chat folder
- `src/tui/mod.rs`: `tui::run` facade and idle submission handling, which returns the job to start
- `src/tui/controller.rs`: the single event loop. It hands the `Agent` to a `chat::RunningJob` for each job and takes it back when the job settles. `controller/window.rs` is the desktop app's `Session`: the same controller without a terminal, read as plain data. `picker/window.rs`, `picker/settings/window.rs`, `git/window.rs`, `setup/window.rs`, and `subagents/window.rs` do the same for menus, the settings page, the Git dashboard, provider setup, and subagents
- `src/tui/commands.rs`, `picker.rs`: slash-command and picker facades with dispatch and shared models
- `src/tui/commands/table.rs`: every slash command defined once: names, `/help` and completion text, and whether it runs while busy
- `src/tui/commands/settings.rs`, `commands/copy.rs`: settings parsing/application plus usage summaries, and transcript-to-clipboard formatting
- `src/tui/commands/modes.rs`, `commands/queue.rs`, `commands/sessions.rs`, `commands/diff.rs`: `/init`, `/goal`, and `/plan`; queued-message editing; new, resumed, and deleted sessions with undo reports; and `/diff` cards
- `src/tui/picker/settings.rs`, `picker/status_bar.rs`: settings/color/provider picker construction and status-bar editor construction
- `src/tui/picker/models.rs`, `picker/render.rs`, `picker/field.rs`: model and reasoning pickers with background Codex catalog refresh, picker rendering, and single-line picker fields
- `src/tui/completion.rs`, `files.rs`, `state.rs`: completion, file mentions, and view state
- `src/tui/worker.rs`: busy-mode input: steering, mid-turn commands and picker actions against the config snapshot, and pending questions
- `src/tui/render.rs`: frame-composition facade and coordinator
- `src/tui/render/cache.rs`: rendered-entry reuse, invalidation, row indexing, and cached image lookup
- `src/tui/render/entries.rs`: individual transcript entry rendering, image preview layout, and user/queued/steer panels
- `src/tui/render/reasoning.rs`: thinking tags, accent-derived thinking colors, duration labels, and reasoning trace formatting
- `src/tui/render/transcript.rs`: visible transcript windows, scrolling and selection reveal, pending inputs, and loading indicators
- `src/tui/render/welcome.rs`, `render/questions.rs`: welcome animation with project details, and question composer
- `src/tui/render/activity.rs`: compact background-terminal and subagent activity strips above the composer
- `src/tui/render/composer.rs`, `render/scroll.rs`: composer borders, mode labels, key hints, and plan handoff choices; transcript scroll bar and the scroll-to-bottom pill
- `src/tui/terminal.rs`, `events.rs`, `input.rs`: terminal lifecycle and input decoding/editing. `terminal/windows.rs` copies text through the Win32 clipboard
- `src/tui/markdown.rs`, `highlight.rs`, `status_bar.rs`: sanitized Markdown, syntax highlighting, and configurable status rendering
- `src/tui/theme.rs`: dark and light palettes for fixed interface colors, terminal background detection, and accent darkening on light backgrounds
- `src/tui/tool_view.rs`: generic tool-card rendering facade
- `src/tui/tool_view/calls.rs`, `tool_view/card.rs`, `tool_view/brief.rs`: per-tool call headers and result summaries, card painting and wrapping, and what a call did as plain data for the window
- `src/tui/git.rs`: Git dashboard entry points, shared state and geometry, and refresh coordination
- `src/tui/git/repository.rs`, `git/jobs.rs`, `git/operations.rs`: Git subprocess execution and data loading, cancellable workers, UI result merging, and blocking repository actions
- `src/tui/git/input.rs`, `git/init.rs`, `git/render.rs`, `git/diff.rs`: dashboard input and commit editing, repository initialization, panel rendering, and diff wrapping/highlighting
- `src/tui/subagents.rs`: facade of the subagent view, with what its parts share: a one-line headline and the color of each state
- `src/tui/subagents/dashboard.rs`, `subagents/takeover.rs`: the list with details on the selected subagent, and one subagent's log with its composer
- `src/tui/processes.rs`, `connection.rs`, `dashboard.rs`: the background-process dashboard, the provider connection flow shared by `/connect` and first-run setup (it shows screens through `ConnectView`), and shared dashboard layout
- `src/tui/setup.rs`: screens shown before a session starts, provider setup and the project trust question, as pickers behind a `Surface`. `setup/screen.rs` draws them full screen under the wordmark; `setup/lines.rs` asks numbered prompts on stderr for piped input
- `src/tui/remote.rs`: `/remote` command, merged host/remote input reader, and host lock screen
- `src/tui/remote/hub.rs`, `remote/server.rs`, `remote/http.rs`, `remote/address.rs`, `remote/qr.rs`: shared session state and input wake-ups between UI and server threads, pairing and SSE/POST routes, minimal keep-alive HTTP/1.1, Tailscale address discovery with pairing secrets, and the QR encoder for the pairing link. `remote/index.html` is the embedded page for phones and computers
- `src/tui/remote/unix.rs`, `remote/windows.rs`, `remote/address/{unix,windows}.rs`: the host terminal reader (`TerminalInput`), the input wake handle and wait (a self-pipe with `poll`, or an event with `WaitForMultipleObjects`), and interface listing with random bytes
- `src/onboarding.rs`, `src/onboarding/`: the setup outcome (configured or skipped), the provider catalog, and model discovery shared with `/connect`
- `src/doctor.rs`, `src/doctor/`: configuration diagnosis, interactive repair, and report rendering
- `src/tools/`: builtin registry and custom-tool discovery
- `src/tools/registry.rs`: per-step tool registry, tool entries and outcomes, and dispatch to each tool
- `src/tools/custom.rs`: custom tool manifests (validation, `{{param}}` shell-quoted expansion, trust-gated discovery cache) and the `define_tool` builtin
- `src/tools/catalog.rs`: per-scan caches for builtin entries, skills, and subagent presets
- `src/tools/output.rs`: bounded excerpts and saved artifacts for verbose command and web output
- `src/tools/shell.rs`: foreground/background shell schemas and execution
- `src/tools/files.rs`: native file-tool facade with shared argument, cancellation, and no-follow open helpers
- `src/tools/files/read.rs`, `files/write.rs`, `files/discovery.rs`: `read_file` whole, line-page, byte-page, and image reads; `write_file` and `edit_file`; restricted-child `list_files` and `search_files`. `files/open.rs` opens files for reading without blocking on FIFOs or devices or following a final symlink, and `files/test_support.rs` holds shared test fixtures
- `src/tools/git.rs`: fixed read-only Git inspection for restricted children, and the settings that stop Git running a repository's own filter commands
- `src/tools/mode.rs`: goal and plan single-call mode entries
- `src/tools/orchestration.rs`: subagent spawn/send/wait/cancel/list entries and dispatch
- `src/tools/skills.rs`: `read_skill` entry and execution
- `src/tools/verify.rs`: runs `verify_command` and says which paths are documents it can ignore
- `src/tools/user_command.rs`: runs a command typed after `!` in the composer: the shell, the deadline, live output, and the bounded text the conversation records
- `src/tools/exec.rs`: the one child-process runner (tools, `!` commands, Git inspection, the Git dashboard, and `/undo` checkpoints): process trees, deadlines, cancellation, head/tail output capture, and `shell_command`, which builds every shell invocation
- `src/tools/exec/unix.rs`, `exec/windows.rs`, `exec/git_bash.rs`: sessions and process groups with nonblocking pipes; Job Objects, suspended starts, and `PeekNamedPipe` polling; and Git for Windows `bash.exe` discovery and command-line quoting
- `src/tools/planning_shell.rs`, `src/tools/user_input.rs`: gated planning inspection and interactive question broker
- `src/tools/web.rs`: web tool facade with the shared HTTP agent, bounded body reads, cancellation, and untrusted-content delimiters
- `src/tools/web/search.rs`, `web/fetch.rs`, `web/html.rs`: `web_search` arguments, the backend chain, page reading, and the result format; page fetch with inline limits and saved full pages; HTML-to-Markdown extraction with bounded concurrency. `web/test_support.rs` holds local HTTP test fixtures
- `src/tools/web/search/duckduckgo.rs`, `search/backends.rs`, `search/pace.rs`, `search/cache.rs`, `search/quality.rs`, `search/passages.rs`: the DuckDuckGo page; SearXNG, Brave, and Firecrawl APIs; DuckDuckGo spacing and cooldowns shared across processes through a state file; the in-memory answer cache; result deduplication, domain filtering, and source spread; and BM25 passage selection for read pages
- `src/tools/browser.rs`: the `browser` tool facade: its schema and `KeptPage`, the paused page a conversation keeps between calls and closes when its turn ends
- `src/tools/browser/steps.rs`, `browser/run.rs`: argument parsing, which accepts what small models write only when its meaning is certain; and the step runner with its report
- `src/tools/browser/connection.rs`, `browser/page.rs`, `browser/helpers.js`: the browser process with its DevTools messages over inherited pipes; loading, waiting, input, scripts, and screenshots; and the functions evaluated inside the page, in a world apart from the page's own variables
- `src/tools/browser/site.rs`, `browser/log.rs`, `browser/keys.rs`: local files answered through request interception instead of a server, bounded console output, and key names
- `src/tools/browser/find.rs`, `browser/install.rs`: browser discovery, and the pinned Chrome Headless Shell download with its checksums and zip reader. `browser/tests.rs` holds whole runs, which return early on machines without a browser
- `src/subagent/manager.rs`: subagent capacity, execution, waiting, and delivery facade
- `src/subagent/manager/capacity.rs`, `manager/execution.rs`, `manager/waiting.rs`, `manager/delivery.rs`, `manager/validation.rs`: admission and queueing, worker threads, blocking observers, deferred results, and input validation
- `src/subagent/manager/format.rs`: snapshot and deferred-result presentation
- `src/subagent/reports.rs`: durable large-report storage and bounded result excerpts
- `src/background.rs`, `src/subagent/`, `src/cancellation.rs`: session-bound shell processes, parallel subagents, and interrupt tokens. `background/{unix,windows}.rs` hold the process-tree `Group`, and `cancellation/{unix,windows}.rs` hold the Ctrl+C handler (SIGINT, or a console control handler) and the Unix `SIGUSR1` thread wake. `lib.rs` re-exports the interrupt helpers
- `src/terminal_mode.rs`: shared raw-terminal lifecycle for the TUI and setup screens, over `unix.rs` (termios) and `windows.rs` (console modes and the `ConsoleInput` key reader). `key_text.rs` turns console key records into UTF-8 on every platform so it can be tested
- `src/paths.rs`, `src/paths/windows.rs`: `canonicalize` without Windows verbatim prefixes, reserved device names, `replace_file`, and Windows file identity from `GetFileInformationByHandle`
- `src/skills.rs`, `src/trust.rs`, `src/image.rs`: skill discovery, project trust, and image input
- `src/text.rs`: terminal-safe text: the one rule for which characters (controls and bidirectional overrides) must not reach the terminal, and `json_line`, which escapes them in machine-readable output
- `src/session.rs`, `src/session/state.rs`: append-only session logs that own the conversation history. Every change is an event written first and then applied by `SessionState::apply`, the one reducer replay also uses. Config-aware helpers allocate matching log/per-chat scratch directories, reopen scratch chats in the same directory, and keep file deletion separate from log deletion
- `src/session/recovery.rs`, `src/session/plans.rs`, `src/session/index.rs`, `src/compaction.rs`, `src/checkpoint.rs`: recovery records, saved plan revisions and implementation handoffs, session-list metadata caching, compaction summaries, shortening of old tool output, removal of tool images a later call replaced, and `/undo` pre-images of the files the file tools touch, with a report of what else changed
- `README.md`: user-facing behavior, contracts, and a concise architecture map

Most tests live in `#[cfg(test)]` modules beside their implementation. TUI cross-module tests use focused `*_tests.rs` modules under `src/tui/` so production visibility stays narrow. `src/test_support.rs` holds crate-wide test helpers (unique temp directories and local HTTP request and response writers), and `src/tui/test_support.rs` holds the agent fixture shared by TUI tests. Git unit tests follow their owning child modules; `src/tui/git/test_support.rs` contains shared test-only repository helpers, and `src/tui/git_tests.rs` covers dashboard behavior across children.

## Commands

```sh
cargo fmt --all --check
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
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
- Update `README.md` when changing CLI behavior, configuration, slash commands, or the custom-tool manifest contract. Update this file when the module layout above changes.

Before editing, check `git status` and preserve unrelated work. Before finishing, run the validation commands above and review `git diff`. Changes to the library need the ones in `desktop/` as well, since the app builds against it.

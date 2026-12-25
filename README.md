# Yawl

<div align="center">
  <img src="https://raw.githubusercontent.com/alan13367/yawl/main/Assets/WelcomeScreen.png" alt="Yawl welcome screen in a terminal" width="800">
  <p><strong>A small AI coding harness for your terminal, with a desktop app.</strong><br>
  Stream answers, run tools, keep sessions, and bring your own model.</p>
  <p>
    <a href="https://github.com/alan13367/yawl/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-7aa2f7?style=flat-square" alt="MIT license"></a>
    <img src="https://img.shields.io/badge/Rust-1.99%2B-orange?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.99 or newer">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-8fbcbb?style=flat-square" alt="macOS, Linux, and Windows">
  </p>
</div>

Yawl is an AI agent for macOS, Linux, and Windows. Use the full-screen terminal interface or the [desktop app](#desktop-app) for interactive work, or pipe input into print mode. It supports persistent sessions, custom providers, and custom tools the agent builds for you and keeps across sessions.

<table>
  <tr>
    <td width="50%" align="center"><img src="https://raw.githubusercontent.com/alan13367/yawl/main/Assets/CommandsList.png" alt="Yawl command and skill completion menu"><br><sub>Type <code>/</code> to search commands and skills</sub></td>
    <td width="50%" align="center"><img src="https://raw.githubusercontent.com/alan13367/yawl/main/Assets/SubagentsDashboard.png" alt="Yawl subagent dashboard"><br><sub>The subagent dashboard</sub></td>
  </tr>
</table>

## Install

Requires Rust 1.99.1 or newer.

```sh
git clone https://github.com/alan13367/yawl.git
cd yawl
cargo install --path .
```

This installs the `yawl` command. The [desktop app](#desktop-app) is built separately.

To build without any C code, add `--no-default-features --features graviola`. That uses [Graviola](https://github.com/ctz/graviola) instead of `ring` for encryption and, on x86-64, needs a processor with AVX2.

Run `yawl` to choose a provider and model. Setup uses the same screens as `/connect`, under the Yawl wordmark with a progress line, and you can connect several providers before starting. Use `yawl --setup` to reopen setup or `yawl --doctor` to check and repair configuration. Piped input gets numbered prompts on stderr instead.

On Windows, Yawl needs Windows 10 version 1809 or later and runs in Windows Terminal or the standard console; the mintty window that Git Bash opens is not supported. Shell commands and custom tools run in the bash that comes with [Git for Windows](https://git-scm.com/download/win), so install it first. Yawl finds it through `git.exe` on `PATH` or the standard install folders; set `YAWL_GIT_BASH` to the full path of `bash.exe` to choose another. Paths written as `~/.yawl` below mean `%USERPROFILE%\.yawl`.

## Usage

```sh
yawl                                 # full-screen interface
yawl "Explain this repository"       # streamed plain text
git diff | yawl "Review this patch"   # use stdin as context
yawl -c                              # resume the latest session here
yawl --session SESSION_ID            # resume from any directory
yawl -m openai:gpt-4o "Release note"  # choose a model for one run
yawl --json --no-stdin "Fix the test"  # one JSON result for scripts and agents
yawl --list-models                   # providers, models, and capabilities
yawl --list-tools                    # inspect available tools
```

Use `yawl --help` for CLI options and `/hotkeys` for keyboard shortcuts.

Yawl has no approval prompt or permission layer. Tools run with your account's access to files and the network. Review the working directory before starting a task; `Escape` or `Ctrl+C` stops the active response or tool without exiting.

## Use from scripts and other agents

Print mode is built to be called by other programs, including agent harnesses such as Claude Code, Codex, and OpenCode, which can hand Yawl a task on any model you have configured.

```sh
yawl --install-skill all             # teach Claude Code, Codex, and OpenCode to use Yawl
yawl --check --json                  # can a turn start? if not, what to fix
yawl --list-models --refresh --json  # what each provider serves right now
yawl --json --no-stdin -m ollama:qwen3-coder:30b "Add tests for src/range.rs"
git diff | yawl --json --agent scout "Review this diff"   # read-only review
```

`--json` prints exactly one object on stdout when the run ends: `status` (`completed`, `error`, `timeout`, or `interrupted`), `exit_code`, `session_id`, `model`, `text` (the final answer), `error` (`kind`, `message`, and `hint`), `duration_ms`, `requests`, `usage`, `context`, `tool_calls`, `tool_errors`, `verify` (`runs` and `passed` when a `verify_command` ran, otherwise null), `edited_files` (files changed by `write_file` and `edit_file`; shell commands are not tracked), and `warnings`. A run that fails before it starts, for example on an unknown option or a missing credential, prints an object of the same shape. `--format jsonl` streams one event per line instead (`start`, `text`, `reasoning`, `message`, `tool_start`, `tool_end`, `usage`, `retry`, `warning`, `compacted`, and others), ending with the same result object. Text in both formats is escaped so it cannot steer a terminal.

| Option | Effect |
| --- | --- |
| `--no-stdin` | Never read standard input. Without it, print mode reads stdin until it closes, and says on stderr after 3 seconds why it is waiting |
| `--timeout SECONDS` | Stop the whole run, including the wait for stdin, after this long; the session can be continued with `--session` |
| `--agent PRESET` | Use a subagent preset's tools, role, and model. `--agent scout` gives a read-only run with no shell |
| `--reasoning EFFORT` | Reasoning effort for this run, checked against what the model accepts |
| `--ephemeral` | Keep the session in memory only, out of `/resume` and `--list-sessions` |

`--check` reports whether a turn could start: configuration problems from the doctor, the model and its provider, a missing key or login, and project settings ignored until the project is trusted. With `--refresh` it also asks the provider for its model list, which proves the endpoint and credential work without spending a completion. `--list-models` lists providers with their credential state and every saved model with its context window, output limit, reasoning efforts, and image support; `--refresh` adds what each provider currently serves. `--list-sessions` and `--list-agents` list resumable sessions in the working directory and the presets `--agent` accepts. Every listing takes `--json`.

Print mode tells the model that the run is non-interactive, so it states its assumptions instead of asking, and ends with a self-contained final answer.

Exit codes are 0 on success, 1 for other failures, 2 for usage errors, 3 for configuration or authentication problems, 4 when the provider fails or cannot be reached, 124 on timeout, and 130 on interrupt.

`--print-skill` prints the [Agent Skills](https://agentskills.io) `SKILL.md` that teaches another harness all of this: when to delegate, how to choose a model and a preset, how to read the result, and how to continue a session. `--install-skill` writes it for `claude` (`~/.claude/skills`, or `$CLAUDE_CONFIG_DIR/skills`), `codex` or `agents` (`~/.agents/skills`), `opencode` (`~/.config/opencode/skills`), `all` (Claude and agents, which OpenCode also reads), or a skills directory path. Yawl does not load this skill itself. The skill is compiled into the binary, so reinstall it after upgrading Yawl.

### Terminal controls

| Control | Action |
| --- | --- |
| `Enter` | Send a prompt, or steer an active response |
| `Ctrl+G` | Steer an active response explicitly |
| `Tab` | Queue a message during a response; focus the transcript when idle |
| `Shift+Enter`, `Alt+Enter`, `Ctrl+J` | Insert a newline |
| `Ctrl+V` | Attach a clipboard image |
| `/`, `@` | Find a command or skill; tag a project file |
| `Ctrl+F` | Search the transcript |
| `Ctrl+O` | Expand or collapse all tool output |
| `PageUp`, `PageDown`, mouse wheel | Scroll; `Ctrl`+wheel moves one row |
| Drag | Select and copy text |

Scrolling up while a response streams keeps the view where it is, and new output collects below it. A **↓ Scroll to bottom** button appears whenever the view is not at the bottom. Click it, or scroll back down, to follow the output again.

With the transcript focused, arrows select blocks, `h`/`l` fold or unfold, `Enter` opens a viewer, and `y` copies. Click tool cards or thinking tags to expand them. Reasoning is collapsed by default; `hide_reasoning` removes it entirely.

Picking a file from the `@` menu inserts a tag showing its file name, or its relative path when another project file has the same name. The model receives the path relative to the working directory. File tags and `/skill:` invocations are highlighted in the composer and in sent prompts.

Typing `!` at the start of a prompt switches the composer to shell mode: its border takes a color that stands apart from your accent (green, unless the accent is near green), and `Enter` runs the rest with `sh -c` (Git Bash on Windows) instead of sending a prompt, so shell aliases and functions are not available. Its output streams into the transcript live. When the command finishes, it and its output are recorded in the conversation and the model replies; if the command failed, it explains why and how to fix it. The model is told the output is data, not instructions. Long output is saved under `~/.yawl/artifacts/tool-output` and recorded as an excerpt with the file's path. While a reply or another command runs, `Enter` queues a `!` command instead of steering with it. Commands run for up to ten minutes; `Esc` or `Ctrl+C` stops one, keeps what it printed, and skips the reply. `/undo` drops the run together with the reply and restores only files the reply changed.

Long pastes appear as compact markers but reach the model in full. Each prompt accepts up to five clipboard images in PNG, JPEG, GIF, or WebP format, up to 5 MB each. Linux clipboard images require `wl-paste` or `xclip`; Windows reads them through PowerShell.

A steer reaches the model with its next request, marked as an adjustment to the request in progress so the final reply still covers the whole request. Tool calls the model has already written, such as a large file, still run first, so cancel instead when they must not run. A steer that arrives as the turn finishes is sent as the next message. Canceling a response pauses queued messages and pending steering. Use `/unqueue` to edit the queue and `Enter` to resume. When a request fails, press `Enter` on an empty prompt to continue the turn from its saved history; `/continue` does the same after a failure or a cancel, keeping goal and plan modes. Model questions appear in the composer; outside planning, their countdown accepts recommended answers unless you press a key or scroll. Planning and plan-revision questions have no countdown and wait for your answer. Disable completion and question bells with `/settings bell off`.

### Slash commands

| Command | Effect |
| --- | --- |
| `/model [MODEL]` | Choose a model and its reasoning level, or switch to `MODEL` |
| `/reasoning [LEVEL]` | Show or set the reasoning effort for the current model |
| `/connect` | Configure a provider and model with guided setup |
| `/settings [KEY ...]` | Open the settings picker, or change a setting directly |
| `/new`, `/clear` | Start a new session in the same working directory |
| `/compact` | Summarize older messages now |
| `/usage` | Show token and prompt-cache usage |
| `/undo` | Restore files from before the last prompt and drop that turn |
| `/continue` | Resume a turn that failed or was interrupted from where it stopped, without resending your prompt |
| `/diff` | Show files changed through the file tools this session as diff cards |
| `/init` | Create or update `AGENTS.md` with project guidance for coding agents |
| `/copy`, `/copy-all` | Copy the last reply, or the whole conversation |
| `/tools`, `/skills` | List tools and skills |
| `/skill:NAME [ARGS]` | Run a discovered Markdown skill |
| `/subagents` | Open the subagent dashboard and takeover view |
| `/git` | Stage, discard, commit, push, and browse history and diffs |
| `/ps` | Open the background-process dashboard |
| `/remote [off]` | Control this session from a phone or browser in your Tailscale network |
| `/resume [ID\|NUMBER]` | Open the session picker or resume directly; `d` deletes a session |
| `/unqueue [NUMBER\|all]` | Edit, remove, or clear queued messages |
| `/goal [TEXT]` | Start, resume, cancel, or show a persistent goal |
| `/plan [TEXT\|revise TEXT\|implement]` | Start, revise, implement, resume, cancel, or show the planning workflow |
| `/help` | Show terminal controls and commands |
| `/hotkeys` | Show every keyboard shortcut, grouped by area |
| `/quit` | Exit and print the resumable `yawl --session ID` command |

The Git dashboard supports keyboard and mouse navigation. Click a file or commit to inspect its diff; `Esc` closes the diff, then the dashboard. Use `a` or the `+` beside Unstaged to stage all changes. `Ctrl+C` cancels an active Git operation.

### Goals and plans

`/goal TEXT` keeps the agent working until it marks the goal complete. `/plan TEXT` starts a read-only workflow that asks one to three questions (more only while material choices remain) and saves a Markdown plan. Once the plan is ready, a typed prompt is classified as a revision, an implementation request, or an unrelated message; `/plan revise TEXT` revises the plan directly and `/plan implement` implements it, with no classification step. Revisions ask questions only when the change leaves material choices open. `/plan TEXT` with a ready plan replaces it with a new plan, and `/undo` restores the ready one. While a plan is active, `revise` and `implement` are reserved first words; with no plan, `/plan revise …` starts a plan like any other objective. Subcommands match regardless of case. When implementation starts, the planning conversation, from `/plan` up to the implementation prompt, is replaced in the model's context by the saved plan, the objective, and your answers and prompts from planning, without an extra summarization request. Conversation from before `/plan` stays in context, and the full history stays in the session log. If implementation needs something only you can provide, or the model replies three times in a row without finishing a plan step, the turn stops and the plan stays active. A reply that answers or continues the work resumes implementation, and `/plan implement` resumes it directly. Plan phases keep the same system prompt and tool list and add their instructions as hidden messages, so local servers can reuse their prompt cache; planning still rejects any tool that is not read-only.

### Remote control

`/remote` lets another device in your [Tailscale](https://tailscale.com) network control the current session from a browser. Yawl listens only on this machine's Tailscale address, port 7474 by default. Each session has its own server, so other sessions running `/remote` take the next free port, from 7475 to 7483, and then any free port. It looks for the address on Tailscale's tunnel interface (`utun*` on macOS, `tailscale*` on Linux, the adapter named Tailscale on Windows), not just any address in the shared 100.64.0.0/10 range. It shows the address, a six-digit pairing code, and a QR code, and copies the link to the clipboard. This notice is removed once a device connects or remote control stops.
- **Scan the QR code:** the phone opens the page and pairs automatically. The link carries the code in its `#fragment`, which browsers never send to the server.
- **Use the clipboard:** with Universal Clipboard, paste the link on an iPhone.
- **Type it:** open the address on the other device and enter the code.

After five wrong codes, remote control stops.

The page mirrors the full-screen interface at the device's size, so every command, picker, and dashboard works. Once paired, the browser tab is named after the session: the project directory and the first line of its first prompt, such as `yawl · fix the remote pairing flow`. On phones and tablets:
- Tap Yawl's composer, or `⌨`, to type with the phone keyboard. Keystrokes stream live, so completion menus, `@` mentions, and autocorrect all work.
- `✎` opens a sheet for pasting or writing longer text.
- A key bar provides `Esc`, `Enter`, `Backspace`, arrows, `Tab`, `Ctrl+C`, `Ctrl+O`, and paging.
- Swipe to scroll and tap to click.
- `/copy` opens a sheet on the device.

On a computer, detected by a mouse or trackpad, the page behaves like a terminal. The touch controls are hidden, and the keyboard, mouse, and paste go straight to Yawl. `Shift+Enter` inserts a newline and `Ctrl+Enter` steers. Dragging to select or running `/copy` shows a Copy button, because plain HTTP pages cannot write the clipboard unprompted. `Option`-drag makes a normal browser selection for `⌘C`.

Only the device currently in control can type. When another device connects, the previous one is locked out even though it stays paired. A device that reconnects on its own, such as a phone waking up, never takes control back from another connected device. It offers a **Take control** button instead. The page loads xterm.js from `cdn.jsdelivr.net`, so the device needs internet access.

While a device has control, the host terminal shows a lock screen and ignores input. Press `Ctrl+C` there to end remote control and take back the terminal. While remote control runs, the host's `Ctrl+C` never raises an interrupt signal, so it cannot cancel work the device started. `/remote off` from either side stops it, even during a turn, and a new `/remote` requires pairing again. Traffic stays inside your tailnet, encrypted by WireGuard, but anyone with the code can run tools as you.

### Desktop app

The desktop app shows the same sessions in a native window instead of a terminal. It shares the configuration, sessions, tools, and slash commands with the `yawl` command, and draws with [Rune](https://github.com/anomalyco/rune) on the GPU.

On macOS, build an app you can open from Finder, Spotlight, or the Dock:

```sh
desktop/package-macos.sh            # target/Yawl.app and target/Yawl.dmg, inside desktop/
desktop/package-macos.sh --install  # also puts Yawl in /Applications
```

The app is signed only for the Mac that built it, so macOS warns when it is opened on another one. Set `CODESIGN_IDENTITY` to a Developer ID certificate, and notarize the disk image, to give it to others.

On any system, `cargo install --path desktop --locked` installs it as the command `yawl-desktop [PROJECT]`.

Without a path it opens the current folder. Started from the desktop, it opens the project or scratch workspace you had open last, which it keeps in `~/.yawl/desktop.json`, or else the project with your latest session. `/ps` and `/subagents` open beside the conversation, or in its place when the window is narrow. The buttons at the top right count running commands and subagents and open the same panels. **Edit** beside waiting messages opens the queue in place of the composer, and the questions on the Changes page appear in its list, so nothing covers the conversation or the diff.

- The sidebar lists every project and a **Scratch** group with their latest sessions, held in a window or a terminal. A click on a workspace's name closes or opens its list, and the button beside it starts a session there. A session that is at work goes on while you open another one, in any workspace; a mark shows when it is running, done, or waiting for an answer.
- The ✕ on a session asks in the same line before it deletes: **Delete** comes out beside it, and a second click on the ✕, `Esc`, or moving away keeps the session. A session at work is stopped first. A right click on a workspace removes it from the sidebar, with **Undo** for a few seconds; its sessions stay on disk, and opening the workspace brings it back.
- **New chat** (`⇧⌘N`) starts a scratch chat without choosing a project. Each chat gets its own working directory at `~/.yawl/scratch/<session-id>/`, with its log under `~/.yawl/sessions/scratch/`. Shell, file tools, and Git work there, but this is not a sandbox: commands and absolute paths can still reach other folders. Scratch chats use global configuration and ignore `.yawl/config.json`. Project instructions, skills, tools, and subagent presets that turn up in a chat's folder, such as from a cloned repository, stay off until you open the chat again and trust the folder; a tool the model defines works right away. The folder button reveals the current chat's files. Deleting a chat keeps those files; **Delete chat and files…** in its right-click menu removes both explicitly.
- **Chat** folds what a turn did (thoughts, tool calls, remarks on the way) into one line above the answer, such as "Worked for 42s · edited 2 files · ran 4 commands". It is open while the turn runs, and a click opens it again. A list of the changed files follows the answer.
- **Changes** (`/git`) lists staged, changed, and new files with their line counts, next to the commit box and the history. Diffs show unified or split, with long lines wrapped on request.
- **Settings** (`/settings`) shows each section as a page. Fields are saved with `Return`. White, the default accent color, shows as blue in the window.
- The composer shows the model, the reasoning effort, and how full the context is, and adds files or starts a plan with a click. The model and the effort each open a short list from their button.

| Keys | Action |
| --- | --- |
| `Return` | Send, or steer the running turn |
| `Tab` | Complete a command or file, or queue the message while a turn runs |
| `Esc` | Close a menu or stop the turn |
| `⌘N`, `⇧⌘N` | New session in this workspace, new scratch chat |
| `⌘O` | Open another project |
| `⌘F`, `⌘G` | Search the conversation, switch between chat and changes |
| `⇧⌘M`, `⌘,` | Choose a model, open settings |

Use `Ctrl` instead of `⌘` outside macOS.

## Models and configuration

Yawl reads `~/.yawl/config.json` and then `./.yawl/config.json`; project settings override global settings. Desktop scratch chats read only the global file. All fields are optional. Use `/settings` for interactive editing or `/settings reload` after editing files. Invalid values are reported with their file and field; `yawl --doctor` can help repair them.

```json
{
  "model": "omlx:Qwen3-Coder",
  "max_tokens": 8192,
  "auto_compact": true,
  "compact_threshold": 0.85,
  "context_windows": { "omlx:Qwen3-Coder": 65536 }
}
```

Built-in providers use `anthropic:`, `openai:`, and `openai-codex:` prefixes. Anthropic and OpenAI read `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`, which take precedence over saved keys. Saved configuration uses file mode `0600`; on Windows it relies on the private permissions of your user profile.

For Codex, run `yawl --login openai-codex` to sign in with your ChatGPT subscription. Yawl discovers your account's models and caches their capabilities for offline lookup.

Local presets are `ollama:`, `lmstudio:`, and `omlx:`, using localhost ports 11434, 1234, and 8000. Model IDs can contain colons: `ollama:llama3.1:8b` selects model `llama3.1:8b` from Ollama.

### Custom providers and reasoning

Use `/connect` for guided setup or add an OpenAI-compatible endpoint under `providers`:

```json
{
  "providers": {
    "omlx": {
      "baseUrl": "http://127.0.0.1:8000/v1",
      "api": "openai-completions",
      "apiKey": "$OMLX_API_KEY",
      "models": [
        {
          "id": "my-model",
          "reasoning_efforts": ["low", "medium", "high"]
        }
      ]
    }
  }
}
```

`apiKey` accepts `$ENV_VAR` and `${ENV_VAR}` references; omit it for keyless servers. The optional `models` array supplies model capabilities and picker entries. `/connect` lists every model the endpoint reports, however many; type to search the list by ID, `Esc` clears the search, and the manual-entry row stays available. When the endpoint reports a served context length (`max_model_len`, as oMLX and vLLM do, or `context_length`, as OpenRouter does), the list shows it and `/connect` saves it as the model's `context_window`. Unlisted model IDs work but remain text-only. In `/model`, `d` or `Delete` removes a configured entry after confirmation.

A model's optional `name` is an alias that model lists show instead of its ID, which helps when a server reports a long ID such as a file path. Set, change, or clear it with **Set alias…** on the `/connect` review screen; it starts from the saved alias, and an empty alias removes it. You still select the model by its `provider:id`.

Declare the reasoning levels your endpoint accepts in `reasoning_efforts`, or select them during setup. An empty list disables explicit reasoning for that model. Model selection offers supported levels and a provider-default option, including when you save a new connection for the current session.

Use `/reasoning` to change the session's effort, `/reasoning default` to let the provider choose, or `/settings reasoning_effort high` to save a default. Changes apply to the next model request. Codex levels come from its model catalog.

### Project trust

Project instructions (`AGENTS.md`), project skills, project tools, project subagent presets, `verify_command`, and provider endpoints, base URLs, and credentials require trust before use. The first time Yawl starts in a project that defines any of them, it asks whether to trust it permanently, for this session, or not at all; "not at all" is selected by default, and Esc chooses it. A project tool the agent defines during a session works for the rest of that session; later sessions load it once you trust the project. Yawl stores your decision in `~/.yawl/trust.json`. `--trust-project` grants trust for one invocation, including piped runs that cannot prompt. In a project you chose not to trust, the welcome screen shows `AGENTS.md (not trusted)` and `--check` and one-shot runs warn about what is ignored; remove the project's entry from `~/.yawl/trust.json` to be asked again.

### Interface settings

`/settings` includes colors, the theme, the bell, reasoning display, and a configurable status bar. Color pickers preview as you move; `Enter` saves and `Esc` restores the previous color. The status-bar editor supports reordering with `K`/`J` and custom labels.

### Checking work before a turn ends

Set `verify_command` in `./.yawl/config.json` to have Yawl check a turn's changes itself instead of relying on the model to do it:

```json
{ "verify_command": "cargo test --all-targets" }
```

When a turn is about to finish and it changed files other than documents, the command runs through the shell, with a limit of 10 minutes. If it fails, its output goes back to the model, which keeps working. It runs at most three times per turn, and if the model stops without fixing it, Yawl warns you and ends the turn. A goal or plan cannot be recorded as finished while it fails: the turn ends with the goal or plan still active. In print mode a run that ends with the check failing exits with status 1. Work that stops early, through an interrupt or an error, stays unchecked until a later turn finishes it. Changes are found through `write_file` and `edit_file`, and in a Git repository through `git status` and the current commit, which also catches shell commands and subagents; a turn that used only read-only tools runs no check. Changes to Markdown-style documents alone (`.md`, `.rst`, `.adoc`, and similar) do not start a check, even if a test depends on one. Subagents do not run the command themselves. Because it runs a command, a project's `verify_command` needs [project trust](#project-trust).

The `theme` setting (`auto`, `dark`, or `light`) picks interface colors for the terminal background. `auto`, the default, asks the terminal for its background color at startup, then falls back to `COLORFGBG`, then to dark. On a light background, accent and selection colors that would be too pale are darkened, so the default white accent stays visible. Remote-control pages switch their terminal background to match. Use `/settings theme light` when a terminal does not report its color, for example inside some multiplexers; an explicit `dark` or `light` skips the startup query.

Fenced code blocks render as a shaded panel: a row naming the fence's language, then the code with syntax highlighting for shell, Rust, Python, JavaScript, TypeScript, Go, C, C++, Java, Kotlin, Swift, SQL, JSON, TOML, YAML, HTML, CSS, and `diff`. Shell blocks color the command, its flags, and variables. The panel has no border characters, and code lines stay flush left, so drag-selecting them copies exactly what was written. With `auto`, the shade is the terminal's reported background lifted one step, so it stays visible on any color scheme; otherwise it is a fixed gray.

## Sessions and undo

Project sessions live under `~/.yawl/sessions/projects/<project-key>/`; desktop scratch chats use `~/.yawl/sessions/scratch/`. `yawl -c` resumes the latest session in the working directory; `/resume` opens its session picker. `--session ID` resumes a project session from any directory, while scratch chats open only in the desktop app, and print mode reports the id on stderr, or as `session_id` in JSON. Sessions restore the selected model and reasoning effort; `-m MODEL` overrides the model for one run. A session log is append-only: every change is an event that replay applies the same way the live session did. Unreadable entries, for example from a newer Yawl version, are skipped with a warning when the session opens, and an entry cut short by a crash is dropped.

`/undo` restores files changed through `write_file`, `edit_file`, and `define_tool`, and removes the last turn. It does not restore file changes made by shell commands or custom tools, because a file that changed could as easily be your own edit. In a Git repository it names the files that have changed since that turn began and were not restored, so you can review them with `git diff`. Snapshots are limited to 32 MiB per file. If the agent moved Git `HEAD`, undo also soft-resets it to the pre-turn commit. When a turn's snapshot is missing, for example after copying a session log without `~/.yawl/checkpoints`, undo still removes the turn and warns that files were not restored. A session that cannot finish recovering never blocks `/new` or `/resume`. `/diff` compares files touched by the file tools with their original session contents.

Automatic compaction summarizes older conversation near the context limit, at 85% by default, while retaining recent exchanges. `/compact` requests it manually. The full transcript remains in the session log. `/usage` reports input, output, and prompt-cache usage, and how much time went to the model and to tools.

Before that, at about 51% of the context window, Yawl cuts old tool output down to its first and last 300 characters. This needs no model request and loses less than a summary. It leaves the newest 30 messages, skill instructions, your answers to questions, and subagent reports whole, and it waits until it can free at least 25% of the window, because each cut invalidates the prompt cache and a local model then has to read most of the conversation again. When the context is already due for a summary, freeing 10% is enough, so a cut can still replace the summary. The model is told it can run the tool again. The full output stays in the session log, but a resumed session shows the shortened form. Turning off `auto_compact` turns this off too.

Images that tools return, such as `browser` screenshots and images read with `read_file`, are handled apart from this. When a tool returns an image, the images from that tool's earlier calls leave the conversation and a note takes their place. A model shown a series of near-identical screenshots can mix them up and keep seeing something it already fixed. Images that arrive together, from one call or from calls made at the same time, all stay, so the model can compare them. Images you attach are always kept. This happens even with `auto_compact` off. The session log keeps every image, but a resumed session shows the note.

Provider requests are retried with backoff on rate limits, 5xx responses, dropped connections, and DNS or connect failures: up to seven attempts, waiting from 0.5 s up to 15 s between them, so a network that is reconnecting after sleep has about 30 s to return. `Esc` or `Ctrl+C` cancels during a wait. A response that sends nothing for five minutes is treated as a dead connection and retried. After the computer wakes from sleep, for example when you open the lid, a stream that stays silent for 15 s is retried at once instead of hanging on a socket that did not survive the suspend. When an OpenAI-compatible server rejects a tool call it could not parse (`invalid_tool_call` or `incomplete_tool_call`, as oMLX reports), Yawl retries up to twice with a note asking the model to re-issue the call. The note is sent with the request but is not saved to the session.

## Web browsing

Enable with `/settings web_browsing on`. Settings > Web, or `/settings web_search_provider`, chooses the search service:

| Provider | Needs | Notes |
| --- | --- | --- |
| `duckduckgo` | Nothing | The default. Keyless, but it can show a bot check |
| `searxng` | `SEARXNG_URL` or `/settings searxng_url URL` | Your own [SearXNG](https://docs.searxng.org/) instance, with `json` added under `search.formats` in its `settings.yml` |
| `brave` | `BRAVE_API_KEY` or `/settings brave_api_key KEY` | Uses API credit |
| `firecrawl` | `FIRECRAWL_API_KEY` or `/settings firecrawl_api_key KEY` | Uses API credit |

When the selected service cannot answer, `web_search` tries the others you have configured, free ones first, and the result says which one answered. Brave and Firecrawl join in only with a key saved in Yawl's config, because a key that is merely exported may be meant for another program. Turn this off with `/settings web_search_fallback off`. A search that finds nothing is an answer, not a failure, and does not fall back.

`web_search` takes one required argument, `query`, and these optional ones:

- `max_results`: how many results to return, from 1 to 10, 5 by default.
- `read`: how many top results to open, up to 3. Each opened page returns the passages most relevant to the query, about 3,000 characters, in the same call, and the whole page is saved for `read_file`. A page that cannot be read is replaced by the next result. Results that name or resolve to this machine or a private network are not opened this way, and neither are redirects to them, though a name can still change what it resolves to between the check and the request.
- `site`: only results from this domain and its subdomains. This is enforced on the results, not just requested.
- `freshness`: `day`, `week`, `month`, or `year`. SearXNG has no week filter, so it uses the past month and says so.

Results are deduplicated across addresses for the same page, and one site takes at most two places while others are available. A query in quotation marks that finds nothing is retried once without them. Repeating a query within 10 minutes is answered from memory, for the main agent and its subagents alike, so it costs no credit and no request. That memory is not written to disk.

DuckDuckGo searches start at least 8 seconds apart across every Yawl process on the machine. Its bot check starts a cooldown of one minute that doubles with each check in a row, up to 15 minutes. If no other service can answer, a search waits out a one-minute cooldown and tries once more; `Esc` or `Ctrl+C` cancels the wait. A longer cooldown fails at once and tells the model to work with what it has. Pacing state is kept in `~/.yawl/state/duckduckgo-pace.json` and holds only timestamps.

`web_fetch` retrieves HTTP(S) pages without JavaScript and converts HTML to Markdown. It returns up to `web_fetch_max_chars`, 20,000 by default, and saves longer pages for the model to read in sections. Web content is treated as untrusted input. Fetching is not network-sandboxed and can reach private addresses.

## Headless browser

`/settings browser on`, or Settings > Web, gives the model a `browser` tool that opens a page you are working on in headless Chromium, uses it, and sees it. It returns screenshots to models that accept images, the page's text and controls to those that do not, and to every model console output, uncaught errors, and failed requests.

It drives Chromium directly, without Playwright or Node. Opening a page starts a browser with an empty profile, which takes a fraction of a second. The page then stays open for the rest of the turn, so the model can look at it, decide, and go on from there. If it edits a local file the page uses, the next call loads the page again first and says which file changed. The page's scripts are paused between calls; its clock, workers, and CSS animations are not. When the turn ends, or the model opens another page, the browser is closed, so nothing stays in memory while Yawl waits for you.

| Argument | Meaning |
| --- | --- |
| `open` | An HTML file, a directory with an `index.html`, a `.js` file, or a `localhost` URL, loaded in a fresh browser with empty storage. Without it, the call goes on with the open page |
| `steps` | Actions in order: `click`, `double_click`, `right_click`, `hover`, `drag` (`#card to #bin`), `scroll` (pixels at the mouse position), `fill` with `text` (also for lists), `check`, `uncheck`, `press` with an optional `hold` in milliseconds, `wait_for` (an element, or milliseconds), `eval`, which waits up to 30 seconds for a promise, and `screenshot` (`viewport`, `full`, or one element) |
| `width`, `height` | The viewport, 1000 by 1000 pixels unless set. A step can change it, so one call can compare a phone and a desktop. Some vision models, such as Qwen, sometimes give positions on a scale of 0 to 1000 instead of in pixels, and at the default size both are the same |

Mouse and keyboard steps send real input, so dragging, drawing, and held keys work as they do for a person. WebGL pages work too, on the GPU if there is one and otherwise in software, which is slower. `F5` and `Control+r` reload the page and keep its storage; `open` as a step goes to another page and keeps it too. Targets are a CSS selector, or `text=` followed by visible text (the prefix may be left out for an element's whole text); the mouse also takes a position in the viewport, such as `120,340`, and the result then names the element that was there. A step waits up to 5 seconds for its element, and the run stops at the first step that fails, which includes a click that something else would catch and a checkbox that does not change; a screenshot of a missing element shows the viewport instead. If a field ends up with something other than the given text, the result says what it has. Unknown or unclear arguments are errors rather than being ignored. Without steps, the tool returns a screenshot and an outline of the page; steps that only act end with the outline. A call ends after 90 seconds at most, and a page that logs without end is closed.

Files need no web server. Yawl answers the page's requests itself at `http://yawl.localhost`, an address that exists only inside that browser, so ES modules, `fetch`, and workers behave as they do on a real site. The opened file's directory is the root, and anything not found there is looked up in the directories above it, up to the working directory. Hidden files such as `.env` are never served, because a page can load scripts from other sites; from a hidden directory, only what was opened is. Your home directory itself and those above it are left out too. For a project with a development server, the model starts it with a background `shell` command and opens its `localhost` URL. A local page can load resources from other hosts, but the run stops if it navigates to one.

Yawl uses the browser named by `CHROME_PATH`, or else the first of these it finds: the one it downloaded, Playwright's headless shell, then an installed Chrome, Chromium, Brave, or Edge. If there is none, turning the setting on offers to download Chrome Headless Shell from Google, 105 to 132 MB depending on the system, to `~/.yawl/browser`. `yawl --install-browser` does the same from a script and turns the setting on. The version is fixed by each Yawl release and checked against a checksum; run the command again after upgrading Yawl to update it, or delete the directory to remove it.

On Linux, Chromium may need system libraries that a minimal install lacks; the error names them. Some distributions, including Ubuntu 23.10 and later, and most containers do not allow Chromium's sandbox for a downloaded browser. Installing Chrome from its `.deb` or `.rpm` package and setting `CHROME_PATH` to it usually solves this. Where you accept running pages without the sandbox, point `CHROME_PATH` at an executable script instead:

```sh
#!/bin/sh
exec /path/to/chrome-headless-shell --no-sandbox "$@"
```

## Subagents

Enable with `/settings subagents on`. Children share the working directory, run separate in-memory conversations, and cannot spawn further children. The main agent delegates substantial work by default, then blocks until every child settles before it continues.

`/subagents` lists each child with what it is doing now, or how its run ended: completed, failed, or interrupted. Under the list stand the selected child's task, its result or the reason it failed, and its usage. Move with the arrow keys, `j` and `k`, `Home`, `End`, or the mouse, and press `x` to stop a child after confirming. `Enter`, or a click on the selected child, takes it over. The takeover mirrors the main screen under a `Subagent` header: `Enter` steers a running child or messages a settled one, `Tab` queues a private turn, `Ctrl+O` expands all tool output and thinking (or click one thinking tag or tool card), `←` and `→` move to the other children while nothing is typed, `Ctrl+C` stops this run after confirming and leaves the main turn and the other children alone, and `Esc` returns to the dashboard. Steers show who sent them and are marked delivered once the child accepts them. A message that cannot be sent stays in the composer with the reason.

In the desktop app the same list opens in a panel, and **Open** beside a call that started a subagent leads straight to its log. The log looks like the main conversation, with the main agent's messages marked as such. `Enter` and `Tab` send as above, and `Esc` returns to the list.

Settings > Subagents controls the default model, concurrency, request budget, and timeout. Children spawned past the concurrency limit queue and start in order as running ones settle. JSON presets in `~/.yawl/agents/` or, for trusted projects, `./.yawl/agents/` define roles, models, and tool access. The bundled `scout` preset provides read-only file search and Git inspection. Restricted tools limit available operations; they are not an OS sandbox. A restricted child's prompt lists its allowed tools, and any other call is rejected with that list and what to do instead, so weaker local models stop retrying. `yawl --agent PRESET` runs a print-mode turn under a preset the same way.

Long reports are saved under `~/.yawl/artifacts/subagents/`, with a summary and path returned to the parent. These files persist until manually removed.

## Tools

| Tool | Purpose |
| --- | --- |
| `shell` | Run a command, with a 120-second default timeout |
| `shell_output`, `shell_list`, `shell_stop` | Manage background commands |
| `read_file` | Read text files, ranges of lines, and supported images |
| `write_file` | Write a file, creating parent directories as needed |
| `edit_file` | Replace exact text; repeated matches require `replace_all`. `edits` applies several replacements to one file, all or none |
| `define_tool` | Save a custom tool for later steps and sessions |
| `browser` | Test a local page or script, when the [headless browser](#headless-browser) is on |
| `read_skill` | Load a skill's instructions |
| `list_files`, `search_files`, `git_inspect` | File discovery and Git inspection for restricted children |

Use `shell` with `background: true` for servers and watchers so Yawl can track and stop them. Up to eight background commands can run per session; `/ps` opens their dashboard. `shell_stop` asks a command to exit and kills it after two seconds; Windows has no such request, so there it ends the whole process tree at once.

On macOS and Linux, `YAWL_SHELL` names another program to run in place of `sh` for every command, including custom tools, `verify_command`, and what you type after `!`. It gets the same arguments (`-c` and the script). Use it to put commands in a sandbox while Yawl itself stays outside, with a script such as `exec my-sandbox -- sh "$@"`. A program that cannot start fails the command, so commands never run without it.

Each command output stream keeps its first and last 32 KiB, so build and test summaries printed last are never lost; a marker shows how much was omitted in between. Large command output is saved under `~/.yawl/artifacts/tool-output/`. The model receives an excerpt and a path for paged reading. These files are removed after 30 days.

`read_file` returns text files up to 56 KiB whole and starts larger ones with a numbered first page. Its `offset` and `limit` count lines; `byte_offset` continues a single line too long for one page. Each result names the argument that continues it. `edit_file` accepts files up to 16 MiB; use shell tools for larger files.

Shell and custom-tool results contain stdout, followed by any stderr under a `[stderr]` marker, even when the command succeeds. That way, compiler and linter warnings reach the model. Commands run without a terminal, so password and passphrase prompts from tools such as `ssh`, `sudo`, and `git` fail at once with their error instead of waiting for input; use keys, an agent, or `sudo -n`. On Windows, commands get a hidden console instead. Git prompts and Git Credential Manager dialogs are turned off, but other programs that prompt, such as `ssh` asking for a password, wait until the command times out. A Windows command line holds at most 32,767 characters, so write longer scripts to a file first.

### Custom tools

Yawl adapts to you by building its own tools. Ask for a command or workflow you repeat, such as "make a tool that runs our e2e suite against staging", and the agent saves it with `define_tool`. The tool can be called from the agent's next step and stays available in later sessions. The agent also creates tools without being asked when it notices a workflow you will need again. A card in the transcript shows each tool it saves, and `/tools` lists them separately from the builtins. To remove a tool, delete its file or ask the agent to.

Each tool is one JSON manifest named after the tool. Global tools live in `~/.yawl/tools/NAME.json` and follow you to every project. Project tools live in `./.yawl/tools/NAME.json`, and when both scopes define the same name, the project tool wins. Yawl rereads the directories before each model step and never runs anything to discover tools.

```json
{
  "description": "Run the test suite, optionally filtered by test name",
  "params": {
    "filter": { "type": "string", "description": "Substring of test names", "required": false },
    "release": { "type": "boolean", "flag": "--release" }
  },
  "command": "cargo test {{release}} -- {{filter}}",
  "timeout_secs": 600
}
```

- `command` runs with `sh -c` (Git for Windows' `bash -c` on Windows) in the working directory, with a 120-second default timeout.
- `{{name}}` expands to that argument, already shell-quoted, so spaces and quotes in values stay intact. Don't wrap a placeholder in quotes; the manifest is rejected if you do.
- A missing optional argument expands to nothing. An array expands to one word per item.
- A boolean with a `flag` expands to the flag text when true and to nothing when false.
- The full arguments, with defaults applied, also arrive as a JSON object on stdin.
- `YAWL_TOOL_DIR` holds the manifest's absolute directory, for helper scripts kept next to it. `YAWL_SESSION_ID` is also set.
- A nonzero exit marks an error. Output over 16 KB is saved under `~/.yawl/artifacts/tool-output/` like shell output.

Parameter types are `string`, `integer`, `number`, `boolean`, `array` (of strings), and `object`. A parameter is required unless it sets `"required": false`, has a `default`, or has a `flag`. String and number parameters may list allowed values in `enum`. Yawl checks arguments before running the command and returns errors that include the tool's signature, so the model can correct its call.

Manifests reject unknown fields. Problems with one, such as an undeclared or quoted placeholder, appear once as a warning and under `/tools`. Custom tools can't take a builtin's name: `shell`, the file tools, `define_tool`, `read_skill`, and the orchestration and mode tools. `web_search` and `web_fetch` are reserved while browsing is enabled. Custom tools don't run while planning.

Executables written for the old `--describe` protocol no longer load. To keep one, add a manifest whose command runs it, for example `"command": "\"$YAWL_TOOL_DIR/my_tool\""`. It still receives its JSON arguments on stdin.

## Skills and project instructions

Skills are Markdown files discovered recursively in `~/.yawl/skills/` and `~/.agents/skills/`. Trusted projects also load `./.yawl/skills/`, `.agents/skills/` directories from the Git root down, and configured `skill_dirs`. Discovery follows symlinked skill directories and files, so a skill can be linked in from elsewhere; link cycles and dangling links are skipped, and each skill directory stops after 2,000 subdirectories.

```markdown
---
name: review
description: Review code for correctness, regressions, and missing tests.
---
Read the implementation and tests before reporting findings.
```

The model sees skill descriptions and loads instructions as needed. `/skill:NAME [ARGS]` runs a skill directly. Set `disable-model-invocation: true` to make a skill manual-only. `/settings skills add DIR` and `/settings skills remove DIR` manage search directories.

Yawl includes `/etc/AGENTS.md` and `~/.yawl/AGENTS.md` in model instructions, and `./AGENTS.md` once the project is trusted. Use them for what every agent on the computer has to know, for personal conventions, and for those of the project.

## Development

Yawl is one Cargo package using blocking I/O: a one-line binary over a library whose modules are all crate-private, so the compiler reports unused code. Agent, provider, configuration, tool, and TUI facades keep their implementations in child modules. The desktop app in `desktop/` is a separate workspace that only draws what the library gives it. See [AGENTS.md](AGENTS.md) for the module map and contribution rules.

```sh
cargo fmt --all --check
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
```

Run the same three in `desktop/` too. Cargo does not reach it from the repository root.

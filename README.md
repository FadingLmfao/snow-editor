# Snow Editor ❄️

**A fast, lightweight code editor built with Rust.**

Snow Editor is an open-source desktop code editor designed to offer a clean, focused and performant alternative to traditional development environments.

Built from the ground up with Rust, Snow Editor puts performance and user experience first. It combines a custom-built editing experience with a carefully designed interface, without relying on Electron or a web-based runtime.

Created as a passion project and vibe coded for fun, Snow Editor is an ongoing experiment in building a genuinely enjoyable coding environment.

---

## Screenshots

Snow Editor features a minimal, floating-window design with two carefully designed themes.

| Nocturne (Dark) | Porcelain (Light) |
|---|---|
| ![Nocturne](docs/screenshots/welcome.png) | ![Porcelain](docs/screenshots/welcome-porcelain.png) |

### Inside the editor

| Code Editor | Git Integration |
|---|---|
| ![Editor](docs/screenshots/editor.png) | ![Git](docs/screenshots/git.png) |

| Command Palette | Go to Symbol |
|---|---|
| ![Commands](docs/screenshots/command-palette.png) | ![Symbols](docs/screenshots/symbols.png) |

| Project Search | Project Replace |
|---|---|
| ![Search](docs/screenshots/project-search.png) | ![Replace](docs/screenshots/search-replace.png) |

| Replace Confirmation | Task Output |
|---|---|
| ![Replace confirmation](docs/screenshots/replace-confirm.png) | ![Tasks](docs/screenshots/tasks.png) |

| Git Commit | Disk Change Warning |
|---|---|
| ![Git commit](docs/screenshots/git-commit.png) | ![Disk conflict](docs/screenshots/disk-conflict.png) |

| Console | Task Picker |
|---|---|
| ![Console](docs/screenshots/console.png) | ![Task picker](docs/screenshots/task-picker.png) |

| Keyboard Shortcuts | Settings |
|---|---|
| ![Shortcuts](docs/screenshots/shortcuts.png) | ![Settings](docs/screenshots/settings.png) |

| Porcelain in action | Empty workspace |
|---|---|
| ![Porcelain](docs/screenshots/porcelain.png) | ![Empty](docs/screenshots/empty.png) |

| Git Diff |
|---|
| ![Git diff](docs/screenshots/git-diff.png) |

| Diagnostics | Completion |
|---|---|
| ![Diagnostics](docs/screenshots/lsp-diagnostics.png) | ![Completion](docs/screenshots/lsp-completion.png) |

| Hover | Language Servers |
|---|---|
| ![Hover](docs/screenshots/lsp-hover.png) | ![Language servers](docs/screenshots/lsp-settings.png) |

---

## Features

Snow Editor already includes a range of tools for everyday development.

**Code Editing**
- Syntax highlighting across 13 language groups.
- Undo and redo with intelligent grouping.
- Automatic indentation and bracket closing.
- Find and replace within the current document.
- Toggle line comments (`Ctrl + /`).
- Move lines up and down (`Alt + Up / Down`) and duplicate lines (`Ctrl + Shift + D`).
- Matching bracket highlighting with a cached pair lookup.
- Line numbers, current-line highlight and indentation guides.
- Go to Symbol (`Ctrl + T` or `@` in the palette) with a heuristic outline for Rust, JavaScript/TypeScript, Python, C-like languages, Shell, TOML and Markdown.

**Language Intelligence (LSP)**
- Built-in Language Server Protocol client with lazy per-workspace server startup, auto-detected servers on `PATH` and per-language overrides in `settings.json`.
- Inline diagnostics (squiggles, gutter dots, hover messages, header error/warning counts) with `F8` / `Shift + F8` next/previous problem navigation.
- Code completion (`Ctrl + Space` or the server's trigger characters) with keyboard/click selection; accepting applies the server's text edit and additional edits such as imports as one undo step.
- Hover information on pointer dwell or `Ctrl + Shift + I`, rendering markdown headings, inline code and code blocks alongside any diagnostics at the token.
- Go to definition with `F12` or `Ctrl + Click`, including cross-file jumps.
- Format Document (`Shift + Alt + F`) and format-on-save (on by default; toggle in Settings), with a safe fallback that saves unformatted content if formatting is unavailable or slow.
- Language-server status and restart control in Settings → Language Servers; untitled buffers are synced after their first save.

**Workspace Management**
- Built-in file explorer with create, rename and delete for files and folders.
- Horizontal editor tab strip above the code with file badges, dirty dots, hover close buttons, middle-click close and a `+` button for new files; the sidebar stays focused on files, search, Git and settings.
- Quick file search with `Ctrl + P`.
- Project-wide search and replace across files with case and regular-expression options, a confirmation step, unsaved-file skipping and automatic reload of open clean tabs.
- External-change watcher: clean open files reload automatically when changed on disk; dirty tabs show a `Disk changed` chip and warning instead of silently merging. The file tree also refreshes automatically when files or folders are created, deleted or renamed externally.
- Automatic workspace and session restoration: the last folder, saved open documents and active document return on the next launch (`--no-restore` opts out).
- Optional **Auto-save** toggle in Settings for dirty saved files, with tabs showing a `Disk changed` conflict skipped until resolved.
- Untitled-buffer recovery: unsaved Untitled drafts are snapshotted to `drafts.json` in the config folder and restored as dirty tabs on the next launch (`--no-restore` disables recovery).
- Git integration: branch, upstream and ahead/behind status in a sidebar Git panel; changed-file list with status badges; per-file Stage/Unstage, Stage all and a Commit dialog; unified diff overlay with line numbers and +/- colouring (open from the diff button on a changed file or **Git: Show Diff for Active File**); modification markers on files in the tree and a branch/change-count footer. Clicking a changed file opens it.
- Save all dirty documents (`Ctrl + Alt + S`) and revert a file from disk with a confirmation dialog.

**Multiple Cursors**
- **Alt-click** in the text to add or remove a cursor. **Alt+Shift-drag** selects a column across lines. Tabs and Unicode display widths determine column positions, and short lines clamp to their end.
- Typing, bracket pairing, newline indentation, Backspace/Delete, Tab/Shift+Tab and cursor movement apply to every selection. Each edit is one undo step that restores every cursor.
- Copy joins selections in document order with newlines. Paste distributes lines when their count matches the cursor count, otherwise the complete clipboard text is inserted at every cursor. Cut removes selected ranges and leaves empty carets untouched.
- Click normally or press **Escape** to return to one cursor. The editor footer shows the cursor count.
- Line comments, move/duplicate line commands, find navigation and LSP actions continue to target the primary selection. Column selections contain real text only, with no virtual padding.

**Developer Tools**
- Command palette for quick access to editor actions.
- Built-in task runner for Cargo (`check`, `test`, `run`) and the current script file (`.py`, `.js`/`.mjs`/`.cjs`, `.sh`/`.bash`, `.rb`).
- Workspace task configuration: define named tasks in `tasks.json` (or `.snow/tasks.json`) at the workspace root and run them through **Run Workspace Task…** in the command palette. Supports direct programs with `args`, shell commands when `args` is omitted, and per-task `cwd`/`options.cwd` inside the workspace.
- Integrated command console in the output drawer: open it with `` Ctrl + ` `` or the terminal button/command palette, type any shell command (for example `cargo build`, `cargo run` or `git status`), and stream its output in the workspace root. Up/Down browses recent command history.
- Live streaming command output in an in-editor drawer, with stop (`Shift + F5`), clear, toggle (`Ctrl + Shift + U`), close and exit status.
- Customisable keyboard shortcuts: open Keyboard Shortcuts (Settings or command palette), click any shortcut row, press the new chord, and it is saved immediately. Right-click an editable row and choose **Remove shortcut** to unbind it. Unbound rows display **Unbound** and can be clicked to assign a new chord. Conflicts are rejected, and `Reset all` restores the defaults. Overrides live under `keybindings` in `settings.json`.
- Full shortcut reference sheet with Editing, View, Run and Mouse sections.

**Personalisation**
- Nocturne dark theme.
- Porcelain light theme.
- Adjustable editor font size and configurable indentation.
- Refined UI typography, consistent explorer spacing, soft card shadows and visible keyboard focus on shared controls.
- Custom SVG icon system with 43 editable assets in `assets/icons/`, parsed and painted in-engine (including search, case-sensitive, regex, replace, keyboard and diff glyphs).

---

## Keyboard Shortcuts (selected)

| Action | Shortcut |
|---|---|
| Command palette | `Ctrl + Shift + P` |
| Go to file / line / symbol | `Ctrl + P` / `Ctrl + G` / `Ctrl + T` |
| Find / replace / search in folder | `Ctrl + F` / `Ctrl + H` / `Ctrl + Shift + F` |
| Save / save as / save all | `Ctrl + S` / `Ctrl + Shift + S` / `Ctrl + Alt + S` |
| Toggle line comment | `Ctrl + /` |
| Move line up / down | `Alt + Up` / `Alt + Down` |
| Duplicate line | `Ctrl + Shift + D` |
| Run default task / stop task | `F5` / `Shift + F5` |
| Open console | `` Ctrl + ` `` |
| Toggle output drawer | `Ctrl + Shift + U` |
| Run workspace task | Command palette → `Run Workspace Task…` |
| Show diff for active file | Command palette → `Git: Show Diff for Active File` |
| Show files / Git | `Ctrl + Shift + E` / `Ctrl + Shift + G` |
| Toggle sidebar / theme | `Ctrl + B` / `Ctrl + Alt + T` |
| Go to definition | `F12` or `Ctrl + Click` |
| Trigger completion | `Ctrl + Space` |
| Show hover information | `Ctrl + Shift + I` |
| Format document | `Shift + Alt + F` |
| Next / previous problem | `F8` / `Shift + F8` |

The in-app Keyboard Shortcuts sheet is the full, rebindable reference.

---

## Task Configuration

Add a `tasks.json` file at the workspace root (or `.snow/tasks.json`):

```json
{
  "tasks": [
    { "label": "Build", "command": "cargo", "args": ["build"] },
    { "label": "Check", "command": "cargo check" },
    { "label": "Run script", "command": "python", "args": ["scripts/run.py"], "cwd": "tools" }
  ]
}
```

- When `args` is present, the command is executed directly with those arguments. Without `args`, the command string is run through the platform shell (`cmd /C` on Windows, `sh -c` elsewhere).
- `cwd` (or VS Code-style `options.cwd`) is optional and must resolve to a directory inside the workspace.
- Tasks load when the workspace opens or refreshes. Open the command palette and choose **Run Workspace Task…**, or bind a shortcut to it from the Keyboard Shortcuts sheet (it appears there as “Run workspace task”).
- The included `samples/atlas/tasks.json` has runnable examples.

---

## Language Servers (LSP)

Snow Editor includes a built-in Language Server Protocol client. Servers are
auto-detected on `PATH` and started lazily for the workspace the first time a
matching file is opened.

| Language | Language id | Auto-detected server |
|---|---|---|
| Rust | `rust` | `rust-analyzer` |
| JavaScript / JSX | `javascript`, `javascriptreact` | `typescript-language-server --stdio` |
| TypeScript / TSX | `typescript`, `typescriptreact` | `typescript-language-server --stdio` |
| Python | `python` | `pyright-langserver --stdio` or `pylsp` |
| Go | `go` | `gopls` |
| C / C++ | `c`, `cpp` | `clangd` |
| Lua | `lua` | `lua-language-server` |
| Shell | `shellscript` | `bash-language-server start` |
| JSON | `json` | `vscode-json-language-server --stdio` |
| CSS / SCSS / LESS | `css` | `vscode-css-language-server --stdio` |
| HTML | `html` | `vscode-html-language-server --stdio` |
| YAML | `yaml` | `yaml-language-server --stdio` |
| TOML | `toml` | `taplo lsp stdio` |
| Markdown | `markdown` | `marksman server` |

Java, C#, Kotlin, Swift and Zig have no built-in auto-detection; configure an
override for them. Install the server and make sure it is on `PATH` (or use an
absolute command in `settings.json`).

**What the client provides**

- **Diagnostics** — inline squiggles and gutter dots from
  `textDocument/publishDiagnostics`; hover a diagnostic for its message; the
  editor header shows error/warning counts; `F8` / `Shift + F8` jump to the
  next/previous problem in the active file.
- **Completion** — `Ctrl + Space` or automatic triggering on the server's
  trigger characters (for example `.` and `:` in Rust). Navigate with
  Up/Down/PageUp/PageDown, accept with `Enter`/`Tab` or a click, dismiss with
  `Esc`. Accepting applies the server's `textEdit` (or inserts at the caret)
  plus any additional edits as one undo step.
- **Hover** — rest the pointer on a token for ~450 ms or press `Ctrl + Shift + I`
  at the caret. Markdown prose and fenced code blocks render in a floating
  card, with diagnostics at the token shown above the server hover.
- **Go to definition** — `F12` at the caret or `Ctrl + Click` on a token; opens
  the target file and selects the definition range.
- **Formatting** — **Format Document** (`Shift + Alt + F`) and format-on-save
  (enabled by default; toggle in Settings → Language Servers). Formatting runs
  before the explicit save is written; if the server is unavailable or takes
  longer than ~450 ms, the file is saved unformatted instead of failing.
- Manual formatting skips outdated results if the document changes while the server is responding.
- **Server management** — Settings → Language Servers lists detected servers
  with live status and has **Language servers** / **Format on save** toggles
  plus **Restart language servers**; **Restart Language Servers** is also a
  command-palette action. Server failures are reported in the status list and
  as toasts, and are never silently auto-restarted.
- Transient `ContentModified` (`-32801`) request errors are retried up to twice
  with 80 ms / 120 ms backoff before being surfaced; ordinary RPC errors and
  timeouts are never retried, and shutdown/close cancels pending retries.

**Configuration** (`settings.json`)

```json
{
  "lsp_enabled": true,
  "lsp_format_on_save": true,
  "lsp_servers": {
    "rust": { "command": "rust-analyzer", "args": [] },
    "python": { "command": "pylsp", "args": [] },
    "java": { "command": "jdtls", "args": [] }
  }
}
```

- `lsp_enabled` (default `true`) turns the whole client on/off; no servers are
  started while it is off.
- `lsp_format_on_save` (default `true`) controls formatting before explicit
  saves (Save, Save As, Save All, close-and-save). Auto-save never formats.
- `lsp_servers` is keyed by language id. `command` may be a name on `PATH` or an
  absolute path; `args` is optional and passed directly (no shell). An override
  wins over auto-detection. Set `"command": ""` to disable a language
  explicitly.
- One server is started per language per workspace, rooted at the open folder
  (or the file's own folder when no workspace is open). Server stderr is
  drained and its tail is included in failure messages.
- Untitled buffers have no file URI: diagnostics, completion, hover,
  definition and formatting become available after the file has been saved.
- Syntax highlighting, Go to Symbol and bracket matching are built-in and work
  without a language server.

---

## Design Philosophy

Snow Editor takes a different approach to the traditional IDE layout.

Rather than filling the screen with heavy toolbars and nested panels, the interface uses a floating layout designed to keep attention on the code, with a quiet horizontal tab strip for open documents.

The goal is to create an environment that feels modern, comfortable and uncluttered without sacrificing useful functionality.

Two carefully developed themes provide different visual experiences:

- **Nocturne** – A warm, dark graphite interface with subtle ember accents.
- **Porcelain** – A light, paper-inspired interface with softer tones and warm accents.

---

## Supported Languages

Snow Editor currently provides syntax highlighting for:

- Rust
- JavaScript
- TypeScript
- Python
- Java
- C / C++
- C#
- Go
- Kotlin
- Swift
- Zig
- HTML
- CSS
- JSON
- Markdown
- TOML
- YAML
- Shell

Additional language support may be introduced as development continues.

---

## Getting Started

### Requirements

- Windows 11 (primary development and tested platform).
- Rust 1.93 or newer.
- Cargo.
- Git on `PATH` for the Git panel, staging and commits (optional; the editor works without it). Committing also requires a configured Git identity.

Linux and macOS have fallback support but have not yet been fully tested.

### Running Snow Editor

Clone the repository:

```bash
git clone https://github.com/FadingLmfao/snow-editor.git
cd snow-editor
```

Run the editor:

```bash
cargo run --release
```

To open the included example project:

```bash
cargo run --release -- samples/atlas
```

To build the release executable:

```bash
cargo build --release
```

The compiled executable will be available in `target/release/`.

---

## Project Structure

The `src/` folder is organised by domain rather than as flat files:

```text
src/
  main.rs         Native window setup and CLI argument parsing
  lib.rs          Library root and public module declarations
  process.rs      Shared process-tree ownership (Job Objects / process groups)
  app/            Egui shell split by responsibility: state, tabs, session,
                  settings, workspace_sync, dispatch, commands/ (catalogue and
                  shortcuts), dialogs/, palette/, explorer/, editor_view/,
                  chrome/, output, git_view, diff_view, widgets, fixture,
                  lsp/ (LSP coordination and edit conversion)
  editor/         Document model, buffer, positions/conversions, selection,
                  line endings, undo/redo and in-file search
  git/            Git status/stage/commit backend and unified diff parser
  tasks/          tasks.json config/resolution, runner, process-tree lifecycle
                  and output streaming
  lsp/            Language Server Protocol client: JSON-RPC transport, protocol
                  types, server registry and per-workspace session service
  workspace/      Indexing/fuzzy match, project search, atomic replace,
                  filesystem operations and external-change watchers
  config/         Settings persistence, recent files/session and draft recovery
  syntax/         Language definitions, lexer/highlighter and symbol extraction
  ui/             Theme palette, SVG icon engine, app icon, native dialogs
assets/icons/     Editable SVG icon set (43 files)
docs/             Architecture standards (ARCHITECTURE.md) and screenshots
examples/         Micro-benchmark example
samples/atlas/    Demo Rust workspace including tasks.json
AGENTS.md         Contribution rules for humans and AI-assisted changes
```

Module ownership, size guidelines and contribution standards are documented in
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md); read it (and
[`AGENTS.md`](AGENTS.md)) before adding a new subsystem or growing a module.

---

## Current Development Status

Snow Editor is an early-stage project and is actively being developed.

The core editing experience, workspace management, search and replace, themes, developer tools, command console, workspace task configuration, Git status/staging/commit/diff viewer, task runner, external-change watching, auto-save/draft recovery and session restoration are already implemented.

However, Snow Editor is not yet intended to be a complete replacement for more established development environments.

### Not Yet Implemented

Some larger features are still planned for the future:

- Extension system.
- Integrated terminal.
- Debugger integration.
- Additional formatter/linter integrations beyond LSP formatting.

These are potential areas of future development rather than promises of specific release dates.

### TODO / Roadmap

Keep this checklist updated as work lands.

**Done**
- [x] Fast custom editor surface, virtualized rendering and syntax highlighting.
- [x] File explorer, quick open, project-wide regex search/replace and file operations.
- [x] Nocturne and Porcelain themes plus adjustable font size and indentation.
- [x] Find and replace, undo/redo grouping, auto-indent and bracket closing.
- [x] SVG icon system: 43 editable assets in `assets/icons/`.
- [x] Toggle line comments, move/duplicate lines and matching-bracket highlighting.
- [x] Go to Symbol (`Ctrl + T` / `@`).
- [x] Task runner with streaming output drawer for Cargo and scripts.
- [x] Command console in the output drawer for arbitrary workspace shell commands, with history, streaming output and stop/clear.
- [x] Unified workspace task configuration from `tasks.json` with a task picker, validation and direct/shell execution.
- [x] Horizontal editor tab strip; open documents moved out of the sidebar.
- [x] Command palette and command icons for all new actions.
- [x] Git sidebar panel (branch, upstream, ahead/behind, changed files) with per-file Stage/Unstage, Stage all, Commit dialog, tree markers and footer branch indicator.
- [x] Git diff viewer: unified diff overlay with old/new line numbers, +/- colouring and added/removed counts for changed and untracked files.
- [x] Project-wide replace with confirmation, unsaved-file skipping and clean-tab reload.
- [x] External-change watcher: auto-reload clean open files and `Disk changed` conflict chip for dirty tabs.
- [x] Workspace tree watcher: directory metadata polling auto-refreshes the file tree when files/folders are created, deleted or renamed externally.
- [x] Auto-save option for dirty saved files and Untitled-buffer crash recovery (`drafts.json`).
- [x] Session restore for the last workspace, saved open documents and active document.
- [x] Save All and Revert File from Disk (with confirmation).
- [x] Click-to-rebind keyboard shortcuts, conflict detection, `Reset all` and persisted `keybindings` settings.
- [x] Discoverable shortcut removal through the Keyboard Shortcuts row context menu.
- [x] Documentation screenshots refreshed for the current UI.
- [x] LSP client: diagnostics, completion, hover, go-to-definition, format document and format-on-save, with auto-detected servers, settings overrides, status/restart UI and `F8`/`F12`/`Ctrl+Space`/`Shift+Alt+F` bindings.

- [x] Multi-cursor editing and column selection with Alt-click, Alt+Shift-drag and grouped undo/redo.

**Planned / next**
- [ ] Extension API and third-party plugins.
- [ ] Integrated terminal with a PTY and prepared stdin tasks.
- [ ] Debugger integration (DAP) and breakpoints.
- [ ] Code folding and word wrap.
- [ ] Git branch switching, hunk staging, commit history and push/pull.
- [ ] Inline conflict resolution/merge view for external changes.
- [ ] Replace preview with per-match selection and cross-file undo.
- [ ] Additional formatter and linter integrations beyond LSP formatting.
- [ ] User themes/theme editor and per-workspace settings.
- [ ] Keybinding profiles and import/export.
- [ ] Test/CI hardening and Linux/macOS verification.
- [ ] Accessibility, IME and screen-reader improvements.

### Known Limitations

- Git integration supports status, per-file stage/unstage, Stage all, commit and a unified diff viewer. The diff shows unstaged changes first and falls back to staged changes; untracked text files are rendered as synthetic new-file diffs, binary untracked files show a binary header, and output is capped at 12,000 parsed lines. It has no branch switching, hunk staging, push/pull, commit history or side-by-side diff yet. It requires the `git` executable on `PATH`; a missing Git or non-repository folder is shown as a friendly panel message. Commits include everything staged in the repository (even when the open workspace is a subfolder), run hooks normally and need a configured Git identity.
- Project-wide replace has no undo history; it skips open tabs with unsaved changes and binary/oversized/non-UTF-8 files, and has no per-match preview yet. Literal mode replaces literally; regex mode expands `$1`/`${name}` captures. Confirmation counts come from the search snapshot while files are matched again when the replace runs. Each changed file is rewritten atomically: the new contents are staged in a temporary file in the same directory, flushed and synced, then swapped in, so a failed or interrupted write leaves the original intact and is reported per file. Replacement therefore needs a writable target directory; on Windows a target held open without delete sharing fails safely, per-file ACLs/attributes are not carried over (the replacement inherits the directory's), and hard links to the old file keep the old contents. Read-only files and symlink targets are refused.
- External-change detection uses polling rather than a native filesystem watcher: open saved files are compared every 900 ms (modification time and size) and indexed directories every 1.2 s. Directory changes trigger a full workspace rescan, which can be costly in very large repositories, and same-size file edits within one timestamp tick could be missed. Dirty buffers are never auto-merged: saving overwrites the disk version; click the `Disk changed` chip or run Revert File from Disk to reload.
- Auto-save is a 1.2 s periodic timer rather than an idle debounce, so it can write while you are still typing; it only touches files that already have a path and skips tabs showing a `Disk changed` conflict. Untitled buffers are never written to a project file: they are snapshotted to `drafts.json` (~500 ms debounce, at most 16 drafts of up to 2 MiB each). Recovered drafts reopen as dirty tabs with no undo history, and `--no-restore` disables loading and managing drafts.
- The task runner and console are one-way (no PTY or interactive stdin), support one task at a time, and terminate the task's whole process tree — descendants included — when it is stopped or dropped, or when a foreground task exits and leaves descendants behind. Reader threads are shut down once the tree ends, so all output lines are delivered before `Finished` and the event stream then closes. Console commands run through `cmd /C` on Windows and `sh -c` elsewhere, so interactive programs will not work; the last 50 commands are kept in history. Output is plain text (ANSI colours are not interpreted) and capped at 5,000 lines.
- Workspace tasks are loaded from `tasks.json` (or `.snow/tasks.json`) on workspace open/refresh, not live-reloaded on every edit to the file; invalid or oversized configs are reported in the task picker. A task's `cwd` must resolve inside the workspace, and configured tasks run through the same one-way pipeline (no PTY/stdin).
- Go to Symbol uses heuristic line scanning rather than a full parser.
- Bracket matching handles literal bracket characters and does not skip brackets inside strings or comments.
- Toggle Line Comment supports languages with line comments (`//` or `#`); HTML, CSS, JSON, Markdown and Plain Text report that they are unsupported.
- Session restore reopens saved documents only; unsaved Untitled buffers are restored separately from recovery drafts (`drafts.json`), which are disabled by `--no-restore`.
- Shortcut rebinding covers commands listed in the Keyboard Shortcuts sheet; custom overrides are saved in `settings.json`.
- Language servers are configured globally in `settings.json` (`lsp_servers`); there is no per-workspace LSP config file or GUI for server commands yet. One server per language per workspace is started, lazily on the first matching file; untitled buffers are not synced, and a crashed server is not auto-restarted (use **Restart Language Servers**). Document sync is full-text (debounced), completion snippets are flattened to plain text (`snippetSupport: false`), and formatting during save waits at most ~450 ms before falling back to saving unformatted content. Diagnostics are the pushed `publishDiagnostics` set for files the server has been told about (open documents); there is no problems panel, rename/refactor, signature help, code actions or pull diagnostics yet. Java, C#, Kotlin, Swift and Zig require a manual server override. The editor expects the server to speak LSP over stdio and honour UTF-16 positions (UTF-8/UTF-32 encodings are converted, but not exercised by built-in auto-detection).
- No extension system, debugger, integrated terminal, branch switching or push/pull yet.

---

## Contributing

Snow Editor is open source, and contributions are welcome.

Whether it's fixing bugs, suggesting improvements, improving documentation or contributing new features, community involvement is appreciated.

Feel free to open an issue or submit a pull request.

Before starting work, read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and
[`AGENTS.md`](AGENTS.md) so new code lands in the owning module and follows the
size, boundary and safety conventions. Before opening a pull request, please run:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

---

## License

Snow Editor is distributed under the **MIT License**.

See [LICENSE](LICENSE) for details.

---

<p align="center">
  <strong>Snow Editor</strong>
  <br/>
  A quieter, faster way to code.
  <br/><br/>
  <sub>Open source · Built with Rust · Made with care ❄️</sub>
</p>

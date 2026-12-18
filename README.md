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

| Project Search | Task Output |
|---|---|
| ![Search](docs/screenshots/project-search.png) | ![Tasks](docs/screenshots/tasks.png) |

| Keyboard Shortcuts | Settings |
|---|---|
| ![Shortcuts](docs/screenshots/shortcuts.png) | ![Settings](docs/screenshots/settings.png) |

| Porcelain in action | Empty workspace |
|---|---|
| ![Porcelain](docs/screenshots/porcelain.png) | ![Empty](docs/screenshots/empty.png) |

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

**Workspace Management**
- Built-in file explorer with create, rename and delete for files and folders.
- Multiple open documents with dirty indicators, quick close and reopen.
- Quick file search with `Ctrl + P`.
- Project-wide search with regular expression support.
- Automatic workspace and session restoration: the last folder, saved open documents and active document return on the next launch (`--no-restore` opts out).
- Git integration: branch, upstream and ahead/behind status in a sidebar Git panel, changed-file list with staged badges, and modification markers on files in the tree. Clicking a changed file opens it.
- Save all dirty documents (`Ctrl + Alt + S`) and revert a file from disk with a confirmation dialog.

**Developer Tools**
- Command palette for quick access to editor actions.
- Built-in task runner for Cargo (`check`, `test`, `run`) and the current script file (`.py`, `.js`/`.mjs`/`.cjs`, `.sh`/`.bash`, `.rb`).
- Live streaming command output in an in-editor drawer, with stop (`Shift + F5`), clear, toggle (`Ctrl + Shift + U`) and exit status.
- Customisable keyboard shortcuts: open Keyboard Shortcuts (Settings or command palette), click any shortcut row, press the new chord, and it is saved immediately. Conflicts are rejected, and `Reset all` restores the defaults. Overrides live under `keybindings` in `settings.json`.
- Full shortcut reference sheet with Editing, View, Run and Mouse sections.

**Personalisation**
- Nocturne dark theme.
- Porcelain light theme.
- Adjustable editor font size and configurable indentation.
- Custom SVG icon system with 40 editable assets in `assets/icons/`, parsed and painted in-engine.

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
| Toggle output drawer | `Ctrl + Shift + U` |
| Show files / Git | `Ctrl + Shift + E` / `Ctrl + Shift + G` |
| Toggle sidebar / theme | `Ctrl + B` / `Ctrl + Alt + T` |

The in-app Keyboard Shortcuts sheet is the full, rebindable reference.

---

## Design Philosophy

Snow Editor takes a different approach to the traditional IDE layout.

Rather than filling the screen with toolbars, panels and tabs, the interface uses a floating layout designed to keep attention on the code.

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
- Git on `PATH` for the Git panel and Git status refresh (optional; the editor works without it).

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

## Current Development Status

Snow Editor is an early-stage project and is actively being developed.

The core editing experience, workspace management, search, themes, developer tools, Git status integration, task runner and session restoration are already implemented.

However, Snow Editor is not yet intended to be a complete replacement for more established development environments.

### Not Yet Implemented

Some larger features are still planned for the future:

- Extension system.
- Language Server Protocol (LSP) support.
- Intelligent code completion.
- Integrated terminal.
- Debugger integration.
- Code formatting and linting integrations.
- Multi-cursor editing.

These are potential areas of future development rather than promises of specific release dates.

### TODO / Roadmap

Keep this checklist updated as work lands.

**Done**
- [x] Fast custom editor surface, virtualized rendering and syntax highlighting.
- [x] File explorer, quick open, project-wide regex search and file operations.
- [x] Nocturne and Porcelain themes plus adjustable font size and indentation.
- [x] Find and replace, undo/redo grouping, auto-indent and bracket closing.
- [x] SVG icon system: 40 editable assets in `assets/icons/`.
- [x] Toggle line comments, move/duplicate lines and matching-bracket highlighting.
- [x] Go to Symbol (`Ctrl + T` / `@`).
- [x] Task runner with streaming output drawer for Cargo and scripts.
- [x] Command palette and command icons for all new actions.
- [x] Git sidebar panel (branch, upstream, ahead/behind, changed files, staging badges) with tree markers and footer branch indicator.
- [x] Session restore for the last workspace, saved open documents and active document.
- [x] Save All and Revert File from Disk (with confirmation).
- [x] Click-to-rebind keyboard shortcuts, conflict detection, `Reset all` and persisted `keybindings` settings.
- [x] Documentation screenshots refreshed for the current UI.

**Planned / next**
- [ ] Extension API and third-party plugins.
- [ ] LSP client: diagnostics, completion, hover, go-to-definition and format-on-save.
- [ ] Integrated terminal with a PTY and prepared stdin tasks.
- [ ] Debugger integration (DAP) and breakpoints.
- [ ] Multi-cursor editing and column selection.
- [ ] Project-wide replace across files.
- [ ] File watcher and automatic reload when files change externally.
- [ ] Code folding and word wrap.
- [ ] Git actions beyond status: diff view, stage/unstage, commit and branch switching.
- [ ] Formatter and linter integrations.
- [ ] Auto-save option and untitled-buffer recovery.
- [ ] User themes/theme editor and per-workspace settings.
- [ ] Unified task configuration (for example from `tasks.json`).
- [ ] Keybinding profiles, import/export and a discoverable unbind action.
- [ ] Test/CI hardening and Linux/macOS verification.
- [ ] Accessibility, IME and screen-reader improvements.

### Known Limitations

- Git integration is read-only status: the panel shows branch and working-tree changes but does not stage, commit, diff or switch branches. It requires the `git` executable on `PATH`; a missing Git or non-repository folder is shown as a friendly panel message.
- The task runner is one-way (no PTY or interactive stdin), supports one task at a time, and kills only the direct child on stop. Output is plain text (ANSI colours are not interpreted) and capped at 5,000 lines.
- Go to Symbol uses heuristic line scanning rather than a full parser.
- Bracket matching handles literal bracket characters and does not skip brackets inside strings or comments.
- Toggle Line Comment supports languages with line comments (`//` or `#`); HTML, CSS, JSON, Markdown and Plain Text report that they are unsupported.
- Session restore reopens saved documents only; unsaved Untitled buffers are not persisted.
- Shortcut rebinding covers commands listed in the Keyboard Shortcuts sheet; custom overrides are saved in `settings.json`.
- No extension system, LSP, debugger, terminal, multi-cursor or source-control write actions yet.

---

## Contributing

Snow Editor is open source, and contributions are welcome.

Whether it's fixing bugs, suggesting improvements, improving documentation or contributing new features, community involvement is appreciated.

Feel free to open an issue or submit a pull request.

Before opening a pull request, please run:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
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

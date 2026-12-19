# Snow Editor — Architecture & Contribution Standards

This document defines the permanent architecture and contribution conventions for
Snow Editor. It is derived from the architectural review that preceded the
domain/module refactor (its standards and verification sections) and the
implementation work it drove. The rules here apply to **every** future change,
not only to the refactor itself.

Read [`AGENTS.md`](../AGENTS.md) first if you are an AI assistant or a new
contributor. This file is the reference for module ownership, boundaries and
quality gates.

---

## 1. Principles

1. **One clear responsibility per module.** A module should have a single
   sentence describing what it owns. "It belongs to the same domain" is not a
   reason to keep unrelated code together.
2. **Small, navigable files.** Keep files small by default; split when
   responsibilities diverge, not to chase a line count. See §4.
3. **Explicit, narrow interfaces.** Public surface is the API other modules
   actually need. Prefer private / `pub(super)` / `pub(in crate::app)` and
   re-export only the façade.
4. **Separation of concerns.** Application state, UI rendering, business logic,
   filesystem operations, process execution, editor document state,
   configuration, git and syntax processing live in distinct layers (§6).
5. **Straightforward Rust.** No controller framework, no speculative
   abstractions, no duplicate state, no circular dependencies, no wrapper types
   that add nothing.
6. **Preserve compatibility.** Existing behaviour, UI, shortcuts, configuration
   formats and public interfaces are preserved unless a genuine safety or
   correctness fix requires a documented change.
7. **Safety is part of the design.** Atomic file replacement and process-tree
   lifecycle are architectural requirements, not optional extras (§7).
8. **Errors are surfaced.** Never silently ignore a failure or hide it behind a
   swallowed `Result`/`Option` in a way the user cannot see.

---

## 2. System overview

```text
src/
  main.rs        Native window bootstrap + CLI argument parsing
  lib.rs         Library root and domain declarations
  process.rs     Shared process-tree ownership (Windows Job Objects / Unix
                 process groups) used by tasks and language servers
  app/           egui shell: state, orchestration, commands, chrome, panels,
                 palettes, dialogs, editor view, explorer, git/diff views,
                 task console, LSP integration (`app::lsp`)
  editor/        Text buffer, document model, editing, undo/redo, positions,
                 selections, line endings, in-file search
  workspace/     Workspace scanning/indexing, project search/replace,
                 filesystem operations, external-change detection
  tasks/         tasks.json config, task resolution, process spawning and
                 cancellation, output streaming
  lsp/           Language Server Protocol client: JSON-RPC transport, protocol
                 types, server registry, per-workspace service (document sync,
                 diagnostics, completion, hover, definition, formatting)
  syntax/        Language definitions, lexer/highlighter, symbol extraction
  git/           Git status/stage/commit backend and unified diff parser
  config/        Settings persistence, session/recent folders, recovery drafts
  ui/            Theme palette, SVG icon engine, app icon, native dialogs
```

Dependency direction:

- `app` may depend on every domain module and coordinates them. Nothing in a
  domain module depends on `app`.
- Domain modules (`workspace`, `editor`, `tasks`, `lsp`, `git`, `syntax`,
  `config`) must not import `egui` or render UI. `config` may use shared theme
  *types* from `ui::theme` and the persisted `lsp::LspServerConfig` type; those
  are type-only config dependencies, not a licence for other domain modules to
  import UI code.
- `workspace`, `editor`, `tasks`, `lsp`, `git` and `syntax` do not import each
  other except where a documented domain relationship requires it
  (`tasks::config` validates `cwd` through `workspace::safe_join`; `ui::theme`
  maps `syntax::TokenKind` to colours). `tasks` and `lsp` share process-tree
  ownership through the crate-internal `process` module.
- Platform-specific code is isolated behind small interfaces inside the owning
  module (`workspace::replace`, `process`, `tasks::process`, `lsp`, `ui::platform`).

---

## 3. Module ownership map

Use this table to find the owner of a new feature **before** writing code. If a
feature spans owners, split it along these boundaries and let `app` coordinate.

### `src/workspace/` — workspace state, indexing, search, file operations

| Module | Owns |
|---|---|
| `mod.rs` | Public workspace façade and re-exports; module declarations. |
| `types.rs` | Shared workspace types: `FileEntry`, `WorkspaceIndex`, `WorkspaceError`, scan limits, fuzzy-match result types. |
| `index.rs` | Directory traversal, ignore rules, scan limits, `scan_workspace`, background `spawn_scan`, fuzzy matching. |
| `search.rs` | Search options/results, literal/regex matching, excerpts, file limits, shared matcher/reader helpers. |
| `replace.rs` | Cross-file replacement, replacement safety (staged atomic writes + platform swap), replace reports. |
| `operations.rs` | `safe_join`, canonicalisation, create file/dir, rename, delete, path validation. |
| `watch.rs` | File stamps and external-change decisions; directory snapshot diffing. |
| `test_support.rs`, `*/tests.rs` | Test-only fixtures and per-area suites (not part of the runtime API). |

`workspace` never imports `egui` or `app`; it exposes data and operations and
the application decides how to present them.

### `src/editor/` — editor model (UI-independent)

| Module | Owns |
|---|---|
| `mod.rs` | Public model façade and re-exports (`Position`, `Utf16Position`, `Selection`, `Motion`, `LineEnding`, `Document`, …). |
| `document/mod.rs` | `Document` state, construction, metadata, queries, coordinate wrappers, internal helpers. |
| `document/editing.rs` | Insert/type-char pairing/newline auto-indent/backspace/delete/indent/outdent/replace-range. |
| `document/line_ops.rs` | Line comment toggle, move/duplicate lines, replace-all. |
| `document/multicursor.rs` + `multicursor/tests.rs` | Additional selections, display-column selection, clipboard distribution, cursor remapping and grouped editing regression tests. |
| `document/motion.rs` | Cursor/selection movement, grapheme/word helpers. |
| `document/undo.rs` | Edit changes, coalescing, undo/redo. |
| `document/file.rs` | `DocumentError`, size limit, load/save/BOM/CRLF, atomic save write. |
| `buffer.rs` | Text storage, line index, byte/position mapping primitives. |
| `position.rs` | `Position`, `Utf16Position` and all coordinate conversions: byte offset, Unicode scalar, UTF-16, monospace display cell and tab-expanded galley column. |
| `selection.rs` | `Selection`, cursor/anchor ordering, `Motion` vocabulary. |
| `line_ending.rs` | LF/CRLF detection, serialisation and newline normalisation. |
| `search.rs` | In-document literal search. |

All coordinate conversion lives here, not in UI widgets or panels. The editor
view geometry (`app::editor_view::geometry`) delegates to `editor::position`
and keeps the old helper names only as aliases.

### `src/app/` — egui shell, state and orchestration

| Module | Owns |
|---|---|
| `mod.rs` | `SnowApp` entry, `eframe::App` implementation, high-level orchestration, shared helpers. |
| `state.rs` | `SnowApp` fields, `Tab` model, transient state types/constants and state accessors (`push_toast`, `push_status`, `prune_transient`, …). |
| `tabs.rs` | Tab lifecycle and operations (open, switch, save/save-as, close prompts, revert, reload, line comment/move/duplicate, file dialogs, find/go-to-line entry). |
| `workspace_sync.rs` | Workspace open/scan/apply, file and tree watching, reveal, task reload. |
| `session.rs` | Session persistence/restore, auto-save, draft recovery. |
| `settings.rs` | Preferences state mutation/persistence (theme, font, tabs, indent, auto-save, sidebar) and opening the settings panel. |
| `commands/` | Command catalogue (`definitions.rs`) and keyboard shortcut parsing/formatting/conflict resolution (`shortcuts.rs`) plus `CommandId` (`mod.rs`). No `SnowApp` dependency. |
| `dispatch.rs` | Command execution coordination, shortcut handling, palette opening, and explorer file-operation commands (`rename`/`delete`/`new entry`). |
| `dialogs/` | Dialog types (`Dialog`, `PathPurpose`), lifecycle/dispatch and per-family dialog rendering: close flow, file ops, prompts, git commit, replace-all, shortcuts. |
| `palette/` | Palette state and entry building (`entries.rs`, `state.rs`), picker UI (`view.rs`) and tests. |
| `explorer/` | Sidebar/tree (`sidebar.rs`, `tree.rs`), context menu (`context_menu.rs`), project search/replace UI (`search.rs`), search/replace jobs (`search_jobs.rs`) and sidebar settings segment (`settings_panel.rs`). |
| `editor_view/` | Editor card/tab strip (`chrome.rs`), virtualized rendering (`render.rs`), find overlay + keyboard input (`input.rs`), display geometry/hit testing (`geometry.rs`), state and tests. |
| `chrome/` | Root layout, titlebar, window controls, status pill and resize handles (`mod.rs`); welcome/empty states (`welcome.rs`); toasts (`overlays.rs`); backdrop art and specimen card (`backdrop.rs`). |
| `git_view.rs` | Git sidebar panel, actions and commit dialog coordination (view). |
| `diff_view.rs` | Unified diff overlay. |
| `output.rs` | Task/output drawer and command console panel. |
| `widgets.rs` | Shared UI primitives (buttons, chips, inputs, cards, badges). |
| `fixture.rs` | Debug-only deterministic screenshot fixture. |

UI modules own rendering and input. They call into domain modules for logic and
must not implement filesystem/process logic themselves.

The sidebar's Settings *segment UI* lives in `explorer/settings_panel.rs`; the
preferences themselves and their persistence are owned by `app/settings.rs` and
`config`.

### `src/tasks/` — task configuration, execution and lifecycle

| Module | Owns |
|---|---|
| `mod.rs` | Public task API and re-exports. |
| `config.rs` | `TaskKind`/`TaskSpec`, `tasks.json`/`.snow/tasks.json` loading/validation, built-in task resolution, shell specs. |
| `runner.rs` | `RunningTask`, task execution coordination/lifecycle, waiter thread, event wiring and process-tree tests. |
| `process.rs` | Spawning, monitoring, exit status and task-specific process orchestration; process-tree ownership itself is the shared `src/process.rs`. |
| `output.rs` | `OutputStream`/`TaskEvent`, reader threads and bounded reader shutdown; line formatting. |

### `src/process.rs` — shared process-tree ownership

Crate-internal helper used by both `tasks` and `lsp`: `configure_background_command`
(Windows `CREATE_NO_WINDOW`, Unix process group) and `ProcessTree` (Windows Job
Object with `KILL_ON_JOB_CLOSE` + `TerminateJobObject` and `taskkill /T` fallback;
Unix `killpg`). No UI or domain types live here.

### `src/lsp/` — Language Server Protocol client

| Module | Owns |
|---|---|
| `mod.rs` | Public LSP facade and re-exports. |
| `jsonrpc.rs` | JSON-RPC 2.0 message types, `Content-Length` framing, reader/writer codec. |
| `protocol.rs` | LSP data types: positions/ranges, diagnostics, completion items, hover, definitions, text edits, formatting options, server capabilities. |
| `uri.rs` | `file://` URI ↔ path conversion (percent-encoding, Windows drive/UNC forms). |
| `server.rs` | Language-id detection from paths, built-in server candidate table, `LspSettings`/`LspServerConfig`, executable resolution and per-language overrides. |
| `client.rs` | `Client` handle: start/stop, `did*` notifications, typed request API with `ContentModified` retry, phase/request state and `Drop`; orchestrates the reader/process helpers. |
| `client/process.rs` | Server process spawn through `crate::process` (`ProcessControl`/`Connection`/`spawn_server`) and the injectable test launcher seam. |
| `client/reader.rs` | Initialize handshake, response routing, automatic replies to server→client requests, notification routing, failure detail and stderr tail. |
| `client/wire.rs` | `initialize` params and `didOpen`/`didChange`/`didSave`/`didClose` message builders. |
| `service.rs` | Per-workspace `LspService`: lazy server start per language, document sync, queued opens until ready, diagnostics store, typed completion/hover/definition/formatting requests, restart/shutdown and failure handling. |
| `service/status.rs` | Status rows, `status_for_path`, availability wording and capability gates. |

`lsp` never imports `egui` or `app`; it exposes typed data and `Receiver`-based
responses. The application side lives in `app/lsp/` (`mod.rs` coordination +
`edits.rs` coordinate conversion/edit application + `formatting.rs` manual and save-time formatting); `app/editor_view/lsp_overlays.rs`
only paints popups and consumes navigation keys. Process spawning/cleanup for
language servers goes through `crate::process`, never ad hoc in UI code.

### `src/syntax/` — language support

| Module | Owns |
|---|---|
| `mod.rs` | Public API: `Language`, `TokenKind`, `TokenSpan`, `LineState`, `Highlighter`; module docs. |
| `language.rs` | Language enum, all-language list and filename/extension detection. |
| `token.rs` | `TokenKind` and `TokenSpan`. |
| `keywords.rs` | Per-language keyword/type/literal/builtin predicate tables. |
| `lexer.rs` | Byte/UTF-8 scanners and lexing context helpers. |
| `highlight/mod.rs` | `Highlighter`, dispatch and general lexer contract tests. |
| `highlight/state.rs` | `LineState` / multi-line lexical state. |
| `highlight/code.rs` + `highlight/code/tests.rs` | Shared code lexer; Rust/JS/TS/Python/C-like tests. |
| `highlight/{html,css,json,toml,yaml,markdown,shell}.rs` | Per-language-family lexers. |
| `symbols.rs` | Heuristic Go-to-Symbol extraction. |
| `test_support.rs` | Shared test-only span assertion helpers. |

### `src/git/`

| Module | Owns |
|---|---|
| `mod.rs` | Status parsing, stage/unstage/commit, diff invocation. |
| `diff.rs` | Unified diff parsing and limits. |

### `src/config/`

| Module | Owns |
|---|---|
| `mod.rs` | `Settings`, recent folders, session files, load/save outcomes. |
| `drafts.rs` | Untitled-buffer recovery drafts. |

### `src/ui/`

| Module | Owns |
|---|---|
| `theme.rs` | Palettes, theme application, fonts, syntax colour mapping. |
| `icons/mod.rs` | `Icon`/`IconStyle` painting API and cached embedded icon set. |
| `icons/parser.rs` | Minimal SVG subset parser and flat geometry representation. |
| `icons/tests.rs` | Icon table, asset and parser coverage. |
| `app_icon.rs` | Window icon pixels. |
| `platform.rs` | Native file/folder/save dialogs (platform-specific). |

### Test layout convention

Unit tests live next to the code they exercise so private helpers remain
testable. When suites are large they move to a sibling `tests.rs` module
(`index/tests.rs`, `document/*` inline tests, `app::editor_view::tests`) or
`test_support.rs` for shared fixtures; this keeps implementation files small
without splitting test ownership from the module they cover.

---

## 4. Source-file size guideline

- **Under 300 lines:** comfortable.
- **300–500 lines:** acceptable when responsibilities remain cohesive.
- **500–800 lines:** review whether the module should be divided.
- **Over 800 lines:** strongly consider splitting it.

These are guidelines, not hard limits. A cohesive 700-line implementation is
preferable to ten fragmented 70-line files. When a cohesive module genuinely
must exceed ~800 lines (e.g. dense static tables or a large rendering routine),
document the reason in its module doc and record it in §10. Never use the
guideline as an excuse to append a new, unrelated feature to a large file.

When splitting:

- Move code along **responsibility** boundaries, not by line count.
- Move tests next to the code they exercise so private helpers stay testable.
- Keep public paths stable with re-exports from the parent module.
- Avoid one-function modules and wrapper types that exist only to reduce lines.

---

## 5. Shared types, visibility and documentation

- Put shared types in the module that logically owns them; do not use `mod.rs`
  as a dumping ground. Re-export only the façade other modules actually need.
- Visibility ladder: private → `pub(super)` → `pub(in crate::app)` → `pub`.
  Widen only when a real caller needs it. Domain-facing types are `pub` only
  when another domain or `app` consumes them.
- An `app` submodule's `impl SnowApp` methods used by sibling modules are
  `pub(super)`/`pub(in crate::app)`; state fields accessed by sibling UI
  modules are declared with matching visibility in `app::state`.
- Add a `//!` module doc describing the module's responsibility and any
  non-obvious architectural decision. Document *why*, not *what* the code
  already says. Public interfaces that are not self-explanatory get doc
  comments.
- Platform-specific branches carry a short comment explaining the platform
  behaviour or constraint.

---

## 6. Separation of concerns

| Concern | Owner | Must not |
|---|---|---|
| Application state & coordination | `app` (`state`, `mod`) | Put domain logic or raw filesystem/process code in UI widgets. |
| UI rendering & input | `app` UI modules, `ui` | Own persistence, scanning, process lifecycle or editor semantics. |
| Text editing model | `editor` | Import `egui`, `app` or workspace code. |
| Workspace scanning/search/replace/ops | `workspace` | Depend on rendering/UI state. |
| Process execution & cancellation | `tasks` (`process`/`runner`) | Be implemented ad hoc in `app`. |
| Shared process-tree ownership | `process.rs` | Depend on UI or domain types. |
| LSP transport, protocol & sessions | `lsp` (`client`, `service`, `protocol`) | Import `egui`/`app`, render popups, or spawn servers without `process`. |
| LSP app coordination & UI state | `app::lsp` (`mod.rs`, `edits.rs`) | Implement protocol/framing or duplicate coordinate math. |
| LSP overlays & inline diagnostics | `app::editor_view` (`lsp_overlays.rs`, `render.rs`, `chrome.rs`) | Send LSP requests or edit text beyond calling `app::lsp` helpers. |
| Configuration & persistence | `config` (`app::settings/session` coordinate writes) | Hide load/save failures. |
| Git operations | `git` | Render UI. |
| Syntax processing | `syntax` | Depend on `app`/`egui`. |

Command dispatch stays centralised in `app/commands` + `app/dispatch.rs`, but
the dispatch layer only coordinates; the implementation lives in the owning
module (tabs, session, workspace, tasks, editor, git).

---

## 7. Safety and cross-platform conventions

### Atomic file replacement

Any operation that rewrites a user file in place (project replace, save paths
where applicable) must:

1. Construct the complete replacement content first.
2. Write it to a temporary file **in the same directory** (same volume).
3. Flush and `sync_all` the temporary file.
4. Replace the original using an atomic platform operation (rename on Unix;
   replace-existing semantics on Windows), preserving permissions where
   feasible.
5. On any failure, remove the temporary file and leave the original untouched —
   never truncate or partially overwrite it.

Atomic replacement does not behave identically across Windows, Linux and macOS;
the platform handling is isolated in the owning module (see
`workspace::replace`) with tests for success, cleanup and original
preservation. Replacements preserve line endings, encoding/BOM and literal vs
regex capture semantics.

### Process lifecycle

Process-tree ownership lives in the shared `src/process.rs` (`ProcessTree`).
Task and language-server management build on it and must cover:

- process creation and streaming stdout/stderr,
- monitoring and exit-status reporting,
- cancellation of the **whole process tree**, not just the direct child
  (Windows: Job Object with `KILL_ON_JOB_CLOSE`; Unix: process groups),
- descendant cleanup on stop **and** on drop,
- reader-thread shutdown so cancelled or completed tasks do not leak threads or
  block indefinitely.

Platform-specific spawning/termination is isolated behind `cfg` with a shared
interface. Task configuration format and event semantics are unchanged by this
layer.

Language servers (`lsp::client`) use the same tree container at spawn time and
tear it down on shutdown/drop; stderr is drained so a chatty server cannot block
on a full pipe. `LspService` owns server lifetime and is shut down before the
app exits.

### Language Server Protocol rules

- LSP positions are negotiated-encoding code units (UTF-16 by default); **all**
  conversion between them and editor `Position`s lives in `app/lsp/edits.rs`.
  Never convert coordinates in UI painting code.
- Workspace roots are canonicalised in `LspService::new`/`update_settings`;
  `rootUri`, server cwd and document URIs derive from that canonical root, so a
  relative workspace path resolves the same way as an absolute one.
- Text edits from the server (formatting, completion, additional imports) are
  applied through `edits.rs` as one undoable document replacement; snippet
  syntax is flattened because the client advertises `snippetSupport: false`.
- `app::lsp` sends full-text `didChange` notifications, debounced; flush before
  any request or save. Untitled buffers have no file URI and are not sent.
- Requests retry transient `ContentModified` (`-32801`) errors up to twice
  (80 ms / 120 ms backoff) in `client::request`; other RPC errors and timeouts
  are returned unchanged. Intentional shutdown/close stops retries.
- Diagnostics are stored for open documents only, applied inside
  `poll_events`, and cleared when a document closes or its server crashes. A
  crash keeps the server's `Failed` slot and open-document tracking (no
  auto-restart); `restart()` or a settings/root change clears it. Intentional
  teardown clears slots and emits no `ServerExited`.
- Server failures are surfaced (status list/toast); there is no silent
  auto-restart. `Restart Language Servers` and settings changes are explicit
  restarts.
- The service is configured from `settings.json` (`lsp_enabled`,
  `lsp_format_on_save`, `lsp_servers`); per-language overrides use language ids
  from `lsp::server` (e.g. `rust`, `typescript`, `python`), and an empty
  `command` explicitly disables that language.

### Other rules

- External-change detection is polling-based; keep it independent of UI state
  (`workspace::watch` returns decisions; `app::workspace_sync` applies them).
- No silent error hiding. User-facing failures become status/toast/error
  returns; backend errors remain typed (`WorkspaceError`, `DocumentError`,
  `SearchError`, `ConfigError`, etc.).
- No new crate dependencies without a clear technical reason. Platform APIs
  already available through `windows-sys` are preferred over new crates.
- Keep the existing tests and add targeted tests for every safety fix.

---

## 8. Where to add things

| Change | Owner |
|---|---|
| New editor command/motion | `editor::document` (+ `position`/`selection` if generic); bind in `app::commands`, handle in `app::dispatch`/`editor_view`. |
| New coordinate conversion | `editor::position`; UI delegates instead of duplicating. |
| New syntax language | `syntax::language`, `keywords`, `lexer`/`highlight`, `symbols` rules. |
| New language feature / highlighter fix | Relevant `syntax` module; add tokenization tests. |
| New workspace search filter | `workspace::search` (+ `types` options); surface in `app::explorer::search`. |
| New file operation | `workspace::operations`; UI trigger in `app::explorer`; command handler in `app::dispatch`. |
| New external-change policy | `workspace::watch` decision + `app::workspace_sync` application. |
| New task capability | `tasks::config`/`runner`/`process`; UI in `app::output`, picker in `app::palette`. |
| New language server mapping / language id | `lsp::server` (candidate table + language-id detection); users override via `settings.json` `lsp_servers`. |
| New LSP capability | `lsp::protocol` types → `lsp::client`/`service` request → `app::lsp` command/state → `app::editor_view` UI. |
| LSP popup/overlay UI | `app::editor_view::lsp_overlays`; diagnostics painting in `render.rs`; header chip in `chrome.rs`. |
| New git operation | `git` backend; UI in `app::git_view`/`diff_view`; command in `app::commands`. |
| New setting | `config::Settings` (+ persistence in `app::settings`); render in `app::dialogs`/settings dialog. |
| New panel/palette/dialog | New cohesive submodule under `app::explorer`/`palette`/`dialogs`/`chrome`; do not extend an oversized file. |
| New icon | Add SVG in `assets/icons/`, register in `ui::icons`. |
| New OS integration | `ui::platform` or the relevant domain's platform submodule, behind `cfg`. |

---

## 9. Refactoring rules

**Do not:** add new user-facing features, change UI design, keyboard shortcuts
or behaviour intentionally, remove functionality, rewrite working systems
without a technical reason, introduce unnecessary dependencies, make broad
text-engine changes, replace working implementations with speculative
abstractions, hide errors, or sacrifice compatibility for cleaner-looking code.

**Do:** preserve behaviour, configuration formats and public interfaces where
practical; keep tests and add targeted ones; isolate platform code; improve
error handling where there is an identifiable weakness; update imports and
documentation; keep each change independently reviewable. Where an existing
implementation has a safety/correctness issue, fix it in the relevant module
and document the behavioural change (README + module doc).

---

## 10. Current justified size exceptions

Document any cohesive file that intentionally exceeds the ~800-line guideline
here, with its reason. After the architectural refactor **no file under `src/`
exceeds ~800 lines** (the largest are `app/git_view.rs` at 789, `editor/position.rs`
at 755 and `git/mod.rs` at 754); the dense keyword tables, SVG parser and test
suites are all within the guideline. Add a row when an exception is introduced.

---

## 11. Verification

After any refactor or non-trivial change:

1. `cargo fmt --all -- --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test` (all unit, integration and CLI tests)
4. `cargo build --release` when packaging/startup could be affected
5. Inspect module boundaries and visibility; check for accidental duplicate
   implementations and stale re-exports.

Pay particular attention to these behaviours (smoke-check the ones your change
touches):

- Opening and switching workspaces.
- Creating, renaming and deleting files.
- Searching and replacing across projects (including failure recovery).
- External file-change detection (clean auto-reload, dirty conflict).
- Saving and restoring sessions and recovery drafts.
- Running tasks and cancelling them (including child processes).
- Language servers: diagnostics, completion, hover, go-to-definition, format
  document / format on save, server restart and disable, missing-server
  fallback, and shutdown with no orphaned server processes.
- Git operations and diff viewing.
- Unicode text positions and selections (tabs, wide chars, combining marks).
- CRLF and LF line endings, BOM handling.

Compilation success alone does not prove a refactor is complete.

---

## 12. Relationship to the original review

The review's suggested layout was used as a starting point and adapted where
the actual code revealed better boundaries:

- `app::commands` was kept as a pure catalogue/shortcut-binding layer, with
  execution coordination in `app::dispatch.rs` (instead of one oversized
  `commands.rs`).
- Dialog rendering was split by dialog family under `app::dialogs/` rather than
  a single `dialogs.rs`, and palette state/entries/view were separated under
  `app::palette/`.
- Workspace suites, editor document sections, the syntax highlighter and the
  large UI panels (`palette`, `explorer`, `editor_view`, `chrome`, `ui::icons`)
  were split along responsibility boundaries because they are part of the same
  size standard (§4), even though the review's findings predated some of them
  (notably `syntax/mod.rs`).
- `tasks::config` owns task specs and resolution (not only `tasks.json`
  parsing); `app::explorer::settings_panel` owns the sidebar settings UI while
  `app::settings` owns preference state and persistence.
- Process-tree cleanup and atomic replacement are implemented as documented in
  §7. Process-tree ownership was extracted into the shared `src/process.rs` for
  both tasks and language servers; platform-specific replacement code lives in
  `workspace::replace`.
- The LSP client (`src/lsp/`, `app/lsp/`) was added after the original review;
  its boundary follows the same standards: domain protocol/transport/session
  code is UI-free, application coordination owns syncing and edit conversion,
  and UI modules only paint/consume input.

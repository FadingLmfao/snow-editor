# AGENTS.md — Working on Snow Editor

This file is the entry point for every contributor, human or AI-assisted. Read it
before changing code, then read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for
the full standards and the module ownership map.

Snow Editor is a native Rust/egui code editor. The architecture deliberately
favours **small, clearly owned modules** over fast feature accumulation. Keep it
that way.

## Before writing code

1. **Find the owner.** Look up your feature in the ownership map in
   `docs/ARCHITECTURE.md`. If no module owns it, decide which domain should and
   say so in the PR/commit message.
2. **Check the file size.** If the owning file is over ~500 lines, review whether
   it should be split first. **Never append a new feature to a file over ~800
   lines** — create or extend a focused submodule and wire it through the
   parent's `mod.rs`.
3. **Check the boundaries.** Domain modules (`workspace`, `editor`, `tasks`,
   `lsp`, `git`, `syntax`, `config`) must not import `egui` or `crate::app`. Only
   `app` renders UI, and only the owning domain performs filesystem/process work.
4. **Plan the interface.** Prefer the narrowest visibility that works:
   private → `pub(super)` → `pub(in crate::app)` → `pub` only for genuinely
   cross-domain APIs. Do not add a type or function to `mod.rs` just because it
   is convenient; put it in the module that owns it and re-export if needed.

## Hard rules

- **No behaviour changes by accident.** Do not change UI design, keyboard
  shortcuts, command IDs, session/settings/tasks.json formats or public
  interfaces unless the task explicitly asks for it. When a genuine safety or
  correctness fix changes behaviour, document it in the README and in the
  module docs.
- **No new dependencies** without a clear technical reason. Do not add a crate
  for something the standard library or an existing dependency handles.
- **Do not hide errors.** Report them to the user (status/toast/error return)
  rather than `unwrap()`ing, silently ignoring or logging-only paths.
- **Isolate platform code.** `#[cfg(windows)]`, `#[cfg(unix)]`, etc. live in the
  owning module behind a small, documented interface (see `workspace` replace,
  `tasks::process`, `ui::platform`).
- **Filesystem safety.** Any in-place rewrite of a user file must use the
  project's atomic-write strategy: temporary file in the same directory, flush,
  sync, then replace; clean up on failure and never leave the original
  truncated. See `docs/ARCHITECTURE.md` §7.
- **Process safety.** Process spawning, monitoring, cancellation and descendant
  cleanup belong in the process layer (`src/process.rs` for tree ownership,
  `src/tasks/process.rs` for tasks and `src/lsp/client/process.rs` for language
  servers), not in UI code. Stop/drop must not leave orphaned descendants or
  blocked reader threads.
- **LSP conventions.** LSP coordinate conversion and text-edit application stay
  in `src/app/lsp/edits.rs`; never convert LSP positions in UI painting code.
  `src/lsp/` is protocol/session only (no egui/app), `app::lsp` owns syncing and
  commands, and `editor_view::lsp_overlays` only renders/consumes keys.
- **Tests.** Keep existing tests passing and add targeted tests for every safety
  fix, coordinate conversion or new module boundary you introduce.
- **Docs.** Add a short module doc (`//!`) explaining a module's responsibility
  and any non-obvious decision. Do not add comments that merely restate code.
- **Update the map.** If you add, remove or rename a module, update
  `docs/ARCHITECTURE.md` and, when it is user-visible, `README.md`.

## Style and structure

- Prefer straightforward Rust with clear ownership and explicit interfaces.
  Avoid one-function modules, wrapper types that add nothing, duplicate state,
  deep generic frameworks and circular dependencies.
- Keep cohesive related code together. File size is a smell, not a target: a
  cohesive 500-line module is better than five fragments. Files over ~800 lines
  need a documented reason; split them when the responsibilities differ.
- Put shared types in the module that logically owns them. `mod.rs` is a public
  façade and module declaration point, not a dumping ground.
- Module layout inside a domain:
  ```text
  src/<domain>/
    mod.rs        # public façade, re-exports, submodule declarations
    <topic>.rs    # one cohesive responsibility per file
  ```

## Verification (run before handing back work)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release   # when the change could affect packaging/startup
```

Compilation alone is not proof: smoke-check the scenarios relevant to your
change (open/switch workspace, create/rename/delete files, search/replace,
external change detection, session restore, run/stop tasks, git/diff, Unicode
positions and selection, CRLF/LF, LSP diagnostics/completion/hover/definition/
format-on-save). The full checklist is in
`docs/ARCHITECTURE.md` §11.

## AI-assisted contributions

When an AI assistant is asked to implement a feature:

- Inspect the architecture first; do not assume the nearest file is the right
  home.
- Do not "helpfully" append new systems to an already oversized file.
- Keep the change reviewable: one concern per change, no drive-by rewrites of
  unrelated code.
- Report structural deviations and any behaviour/README changes explicitly.
- Follow the permanent conventions in `docs/ARCHITECTURE.md`; they outlive the
  refactor that introduced them.

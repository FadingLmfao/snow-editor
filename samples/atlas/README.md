# Atlas

A small, local-first workspace indexer. Atlas walks a project once, builds an
in-memory index, and answers fuzzy file queries and literal/regex searches in
milliseconds.

> This folder is the demo workspace for **SnowEditor**. Open it with
> `snow-editor samples/atlas` and try `Ctrl+P`, `Ctrl+F`, and `Ctrl+Shift+F`.

## What it does

- **Index** — walks the tree, skipping build folders and symlinks, and stores
  children in a sorted map for instant folder expansion.
- **Find** — matches paths fuzzily, preferring the file name, contiguous runs,
  and word boundaries. Typing `main` ranks `src/main.rs` first.
- **Search** — streams lines through a literal or regular expression, skipping
  binary files and reporting `line:column` hits with excerpts.

## Layout

| Path | Purpose |
| --- | --- |
| `src/main.rs` | Command-line entry point and demo runner |
| `src/workspace.rs` | Folder scan, fuzzy match, search |
| `src/query.rs` | Query parsing and result ranking |
| `docs/design.md` | Notes on the indexing pass |

## Getting started

```bash
cargo run --release -- src
```

Everything is local: no network, no accounts, no telemetry. See
[the design notes](docs/design.md) for the reasoning behind the single-pass
index.

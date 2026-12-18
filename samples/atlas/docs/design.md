# Design notes

## Why a single pass?

Atlas builds its index in one iterative walk. The alternative — scanning the
directory again for each query — is simpler to write, but it makes search feel
sluggish on large repositories and floods the OS with syscalls.

The index is intentionally small:

- `children` maps each folder to its sorted entries for tree rendering.
- `files` is a flat, sorted list for fuzzy quick-open.
- Paths are canonical, so tree selection and editor tabs agree on identity.

## Ranking

Fuzzy matching is a trade-off between recall and taste. We accept any
subsequence, then rank by:

1. Contiguous runs — `main` in `main.rs` should beat a scattered match.
2. Word and path boundaries — `m` in `src/main.rs` is worth more than in `domain`.
3. File-name matches — users think in file names, not full paths.

## Failure modes

| Situation | Behaviour |
| --- | --- |
| Root unreadable | Hard error, explained to the user |
| Subfolder unreadable | Skip silently; keep the rest of the index |
| Symlink loop | Never followed |
| Huge repository | Stop at the limit, mark the index truncated |

> Rule of thumb: never block the UI thread on the filesystem.

## Future work

- [ ] Incremental updates via a filesystem watcher
- [x] Case-insensitive literal search
- [x] Regular expression search
- [ ] Symbol outline from tree-sitter

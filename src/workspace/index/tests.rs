use std::fs;
use std::path::Path;

use super::super::types::{
    MAX_SCAN_DEPTH, MAX_SCAN_DIRS, MAX_SCAN_FILES, ScanLimits, WorkspaceIndex,
};
use super::*;
use crate::workspace::test_support::{test_dir, try_dir_link, try_symlink_file, write_file};

fn relative_files(index: &WorkspaceIndex) -> Vec<String> {
    index.files.iter().map(|p| index.relative(p)).collect()
}

fn child_names(index: &WorkspaceIndex, dir: &Path) -> Vec<String> {
    index.children(dir).iter().map(|e| e.name.clone()).collect()
}

// ----- scan_workspace ---------------------------------------------------

#[test]
fn scan_indexes_tree_sorts_dirs_first_and_skips_ignored() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "zeta.txt", "z");
    write_file(root, "alpha.txt", "a");
    write_file(root, "Beta.txt", "b");
    write_file(root, "sub/child.txt", "c");
    write_file(root, "sub/nested/deep.txt", "d");
    write_file(root, ".DS_Store", "junk");
    write_file(root, "Thumbs.db", "junk");
    write_file(root, "sub/.DS_Store", "junk");
    for ignored in [
        ".git",
        ".hg",
        ".svn",
        "node_modules",
        "target",
        "dist",
        "build",
        ".next",
        ".nuxt",
        ".idea",
        ".vscode",
        "__pycache__",
        ".venv",
        "venv",
        ".cache",
        ".pytest_cache",
        ".mypy_cache",
        ".gradle",
        "out",
        "coverage",
    ] {
        write_file(root, &format!("{ignored}/inside.txt"), "ignored");
    }
    fs::create_dir_all(root.join("empty_dir")).unwrap();

    let index = scan_workspace(root).unwrap();
    let canonical = fs::canonicalize(root).unwrap();

    assert_eq!(index.root, canonical);
    assert_eq!(
        index.root_name,
        canonical.file_name().unwrap().to_string_lossy()
    );
    assert!(!index.truncated);
    assert_eq!(index.file_count(), 5);
    assert_eq!(
        relative_files(&index),
        vec![
            "alpha.txt",
            "Beta.txt",
            "sub/child.txt",
            "sub/nested/deep.txt",
            "zeta.txt"
        ]
    );

    // Directories first, then files; each group sorted case-insensitively.
    assert_eq!(
        child_names(&index, &canonical),
        vec!["empty_dir", "sub", "alpha.txt", "Beta.txt", "zeta.txt"]
    );
    assert_eq!(
        child_names(&index, &canonical.join("sub")),
        vec!["nested", "child.txt"]
    );
    assert_eq!(
        relative_files(&index).len(),
        index
            .dirs
            .values()
            .flat_map(|entries| entries.iter())
            .filter(|entry| !entry.is_dir)
            .count()
    );

    // Entry metadata matches the directory it was listed under.
    let sub_entry = index
        .children(&canonical)
        .iter()
        .find(|entry| entry.name == "sub")
        .unwrap();
    assert!(sub_entry.is_dir);
    assert_eq!(sub_entry.path, canonical.join("sub"));

    // Ignored directories were not indexed at all.
    for ignored in [".git", "node_modules", "target", ".vscode", "coverage"] {
        assert!(!index.dirs.contains_key(&canonical.join(ignored)));
        assert!(
            index
                .children(&canonical)
                .iter()
                .all(|entry| entry.name != ignored)
        );
    }
    // Dirs map holds exactly the scanned directories.
    let mut keys: Vec<String> = index.dirs.keys().map(|path| index.relative(path)).collect();
    keys.sort();
    assert_eq!(keys, vec!["", "empty_dir", "sub", "sub/nested"]);
    assert!(index.children(&canonical.join("empty_dir")).is_empty());
    assert!(index.children(&canonical.join("does_not_exist")).is_empty());
}

#[test]
fn scan_empty_workspace_has_root_but_no_entries() {
    let dir = test_dir();
    let index = scan_workspace(dir.path()).unwrap();
    assert!(index.files.is_empty());
    assert_eq!(index.file_count(), 0);
    assert!(index.children(&index.root).is_empty());
    assert!(index.dirs.contains_key(&index.root));
    assert_eq!(index.dirs.len(), 1);
    assert!(!index.truncated);
    assert!(!index.root_name.is_empty());
}

#[test]
fn scan_root_errors() {
    let dir = test_dir();
    let missing = dir.path().join("missing");
    assert!(matches!(
        scan_workspace(&missing),
        Err(WorkspaceError::NotFound(_))
    ));

    let file = write_file(dir.path(), "plain.txt", "not a directory");
    assert!(matches!(
        scan_workspace(&file),
        Err(WorkspaceError::NotADirectory(_))
    ));
}

#[test]
fn scan_with_file_limit_stops_cleanly_and_consistently() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "a.txt", "a");
    write_file(root, "b.txt", "b");
    write_file(root, "c.txt", "c");
    write_file(root, "sub/d.txt", "d");

    let index = scan_workspace_with_limits(
        root,
        ScanLimits {
            max_files: 2,
            max_dirs: MAX_SCAN_DIRS,
            max_depth: MAX_SCAN_DEPTH,
        },
    )
    .unwrap();

    assert!(index.truncated);
    let canonical = fs::canonicalize(root).unwrap();
    assert_eq!(relative_files(&index), vec!["a.txt", "b.txt"]);
    // "sub" is listed but never scanned because the scan stopped.
    assert_eq!(
        child_names(&index, &canonical),
        vec!["sub", "a.txt", "b.txt"]
    );
    assert!(index.children(&canonical.join("sub")).is_empty());
    assert!(!index.dirs.contains_key(&canonical.join("sub")));
    // Every file listed in the tree is also in the search index.
    for entries in index.dirs.values() {
        for entry in entries.iter().filter(|entry| !entry.is_dir) {
            assert!(index.files.contains(&entry.path));
        }
    }
}

#[test]
fn scan_with_exact_file_limit_is_not_truncated() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "a.txt", "a");
    write_file(root, "b.txt", "b");

    let index = scan_workspace_with_limits(
        root,
        ScanLimits {
            max_files: 2,
            max_dirs: MAX_SCAN_DIRS,
            max_depth: MAX_SCAN_DEPTH,
        },
    )
    .unwrap();

    assert!(!index.truncated);
    assert_eq!(relative_files(&index), vec!["a.txt", "b.txt"]);
}

#[test]
fn scan_with_dir_limit_lists_but_does_not_scan_extra_dirs() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "sub1/f1.txt", "1");
    write_file(root, "sub2/f2.txt", "2");
    write_file(root, "sub3/f3.txt", "3");

    let index = scan_workspace_with_limits(
        root,
        ScanLimits {
            max_files: MAX_SCAN_FILES,
            max_dirs: 2,
            max_depth: MAX_SCAN_DEPTH,
        },
    )
    .unwrap();

    assert!(index.truncated);
    let canonical = fs::canonicalize(root).unwrap();
    // Root plus the first subdirectory in sorted order.
    assert_eq!(index.dirs.len(), 2);
    assert_eq!(relative_files(&index), vec!["sub1/f1.txt"]);
    assert_eq!(
        child_names(&index, &canonical),
        vec!["sub1", "sub2", "sub3"]
    );
    assert_eq!(child_names(&index, &canonical.join("sub1")), vec!["f1.txt"]);
    assert!(index.children(&canonical.join("sub2")).is_empty());
    assert!(index.children(&canonical.join("sub3")).is_empty());
}

#[test]
fn scan_with_depth_limit_lists_deep_dirs_without_descending() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "top.txt", "top");
    write_file(root, "sub/mid.txt", "mid");
    write_file(root, "sub/grand/great/deep.txt", "deep");

    let index = scan_workspace_with_limits(
        root,
        ScanLimits {
            max_files: MAX_SCAN_FILES,
            max_dirs: MAX_SCAN_DIRS,
            max_depth: 1,
        },
    )
    .unwrap();

    assert!(index.truncated);
    let canonical = fs::canonicalize(root).unwrap();
    assert_eq!(relative_files(&index), vec!["sub/mid.txt", "top.txt"]);
    assert_eq!(child_names(&index, &canonical), vec!["sub", "top.txt"]);
    assert_eq!(
        child_names(&index, &canonical.join("sub")),
        vec!["grand", "mid.txt"]
    );
    assert!(
        !index
            .dirs
            .contains_key(&canonical.join("sub").join("grand"))
    );
    assert!(
        index
            .children(&canonical.join("sub").join("grand"))
            .is_empty()
    );
}

#[test]
fn scan_skips_symlinks_and_never_follows_them() {
    let dir = test_dir();
    let root = dir.path();
    let outside = test_dir();
    write_file(root, "real.txt", "real");
    write_file(root, "sub/child.txt", "child");
    write_file(outside.path(), "outside.txt", "outside");

    // File symlinks need a privilege that is not always available; directory links
    // fall back to junctions, which never need one.
    let file_link_ok =
        try_symlink_file(&outside.path().join("outside.txt"), &root.join("link.txt"));
    let dir_link_ok = try_dir_link(outside.path(), &root.join("dirlink"));
    if !file_link_ok && !dir_link_ok {
        eprintln!("skipping symlink scan test: cannot create any links here");
        return;
    }

    let index = scan_workspace(root).unwrap();
    assert_eq!(relative_files(&index), vec!["real.txt", "sub/child.txt"]);
    assert_eq!(child_names(&index, &index.root), vec!["sub", "real.txt"]);
    assert!(!index.truncated);
    if file_link_ok {
        assert!(
            index
                .files
                .iter()
                .all(|path| path.file_name().unwrap() != "link.txt")
        );
    }
    if dir_link_ok {
        // The linked directory is neither listed nor descended into.
        assert!(!index.dirs.contains_key(&index.root.join("dirlink")));
        assert!(
            index
                .children(&index.root)
                .iter()
                .all(|entry| entry.name != "dirlink")
        );
        assert!(index.files.iter().all(|p| !p.ends_with("outside.txt")));
    }
}

#[test]
fn spawn_scan_delivers_the_same_index() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "a.txt", "a");
    write_file(root, "sub/b.txt", "b");

    let direct = scan_workspace(root).unwrap();
    let received = spawn_scan(root).recv().unwrap().unwrap();

    assert_eq!(received.root, direct.root);
    assert_eq!(received.root_name, direct.root_name);
    assert_eq!(received.files, direct.files);
    assert_eq!(received.truncated, direct.truncated);
    assert_eq!(received.dirs.len(), direct.dirs.len());
    for (path, entries) in &direct.dirs {
        assert_eq!(received.children(path), entries.as_slice());
    }
}

#[test]
fn spawn_scan_reports_errors_through_the_channel() {
    let dir = test_dir();
    let missing = dir.path().join("missing");
    let result = spawn_scan(&missing).recv().unwrap();
    assert!(matches!(result, Err(WorkspaceError::NotFound(_))));
}

// ----- fuzzy_match ------------------------------------------------------

#[test]
fn fuzzy_ranks_filename_matches_above_mid_word_matches() {
    let main = fuzzy_match("main", "src/main.rs").unwrap();
    let domain = fuzzy_match("main", "src/domain.rs").unwrap();

    assert!(
        main.score > domain.score,
        "main={} domain={}",
        main.score,
        domain.score
    );
    assert_eq!(main.indices, vec![4, 5, 6, 7]);
    assert_eq!(domain.indices, vec![6, 7, 8, 9]);
    // Both are contiguous, so the boundary + file-name bonuses decide.
    assert!(fuzzy_match("main", "main.rs").unwrap().score > main.score);
}

#[test]
fn fuzzy_is_case_insensitive() {
    let upper = fuzzy_match("MAIN", "src/Main.rs").unwrap();
    let lower = fuzzy_match("main", "src/Main.rs").unwrap();
    assert_eq!(upper.score, lower.score);
    assert_eq!(upper.indices, vec![4, 5, 6, 7]);
    assert_eq!(
        fuzzy_match("MaIn", "src/main.rs").unwrap().indices,
        vec![4, 5, 6, 7]
    );
    // ASCII case folding never shifts byte offsets.
    assert_eq!(
        fuzzy_match("SRC", "src/main.rs").unwrap().indices,
        vec![0, 1, 2]
    );
}

#[test]
fn fuzzy_handles_unicode_and_byte_offsets() {
    // 'é' is two bytes in UTF-8; the index must be a byte offset into `target`.
    let accented = fuzzy_match("café", "src/café.rs").unwrap();
    assert_eq!(accented.indices, vec![4, 5, 6, 7]);
    assert_eq!(&"src/café.rs"[7..9], "é");

    // Unicode case-insensitivity, including a match that starts after a multi-byte char.
    let upper = fuzzy_match("CAFÉ", "src/café.rs").unwrap();
    assert_eq!(upper.indices, vec![4, 5, 6, 7]);
    // "src/Дом.rs": each Cyrillic letter is two UTF-8 bytes (offsets 4, 6, 8).
    let cyrillic = fuzzy_match("ДОМ", "src/Дом.rs").unwrap();
    assert_eq!(cyrillic.indices, vec![4, 6, 8]);

    // A query that starts with a multi-byte char: offsets stay byte based.
    let starts_accented = fuzzy_match("é", "Éclair").unwrap();
    assert_eq!(starts_accented.indices, vec![0]);
}

#[test]
fn fuzzy_rejects_empty_or_unmatched_queries() {
    assert_eq!(fuzzy_match("", "src/main.rs"), None);
    assert_eq!(fuzzy_match("", ""), None);
    assert_eq!(fuzzy_match("main", ""), None);
    assert_eq!(fuzzy_match("xyz", "src/main.rs"), None);
    // Order matters: every query char must appear after the previous one.
    assert_eq!(fuzzy_match("niam", "main.rs"), None);
    assert_eq!(fuzzy_match("mainx", "main.rs"), None);
}

#[test]
fn fuzzy_matches_path_queries_and_gaps() {
    let path = fuzzy_match("src/main", "src/main.rs").unwrap();
    assert_eq!(path.indices, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(fuzzy_match("src/main", "domain.rs").is_none());

    // A query may skip the separator entirely.
    let gapped = fuzzy_match("srcmain", "src/main.rs").unwrap();
    assert_eq!(gapped.indices, vec![0, 1, 2, 4, 5, 6, 7]);
    assert!(
        gapped.score < path.score,
        "gapped={} path={}",
        gapped.score,
        path.score
    );

    // A '/' in the query consumes a '\' separator in the target, too.
    let backslash = fuzzy_match("src/main", "src\\main.rs").unwrap();
    assert_eq!(backslash.indices, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(fuzzy_match("src/main", "srcxmain.rs").is_none());

    // Contiguous runs beat scattered matches of the same query.
    let contiguous = fuzzy_match("abc", "abc_x").unwrap();
    let scattered = fuzzy_match("abc", "a_b_c_x").unwrap();
    assert!(contiguous.score > scattered.score);
    assert_eq!(contiguous.indices, vec![0, 1, 2]);
    assert_eq!(scattered.indices, vec![0, 2, 4]);

    // Every query char is highlighted exactly once, in ascending byte order.
    for (query, target) in [
        ("main", "src/main.rs"),
        ("srs", "src/main.rs"),
        ("ws", "workspace.rs"),
        ("mv", "MainView.ts"),
        ("srcmain", "src/main.rs"),
    ] {
        let matched = fuzzy_match(query, target).unwrap();
        assert_eq!(
            matched.indices.len(),
            query.chars().count(),
            "{query} in {target}"
        );
        assert!(
            matched.indices.windows(2).all(|w| w[0] < w[1]),
            "{query} in {target}"
        );
        for (query_char, &offset) in query.chars().zip(matched.indices.iter()) {
            let target_char = target[offset..].chars().next().unwrap();
            assert!(fuzzy_char_matches(query_char, target_char));
        }
    }
}

#[test]
fn fuzzy_backward_pass_prefers_later_contiguous_runs() {
    // The greedy match would pick m@0, a@2, i@4, n@6; the tightened match is the
    // trailing contiguous "main".
    let matched = fuzzy_match("main", "m_a_i_n_main").unwrap();
    assert_eq!(matched.indices, vec![8, 9, 10, 11]);

    // CamelCase humps count as boundaries: "mv" matches M and V.
    let camel = fuzzy_match("mv", "MainView.ts").unwrap();
    assert_eq!(camel.indices, vec![0, 4]);
}

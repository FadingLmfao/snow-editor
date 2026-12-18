use std::fs;
use std::path::{Path, PathBuf};

use super::super::types::WorkspaceError;
use super::*;
use crate::workspace::test_support::{test_dir, try_dir_link, try_symlink_file, write_file};

// ----- safe_join --------------------------------------------------------

#[test]
fn safe_join_accepts_nested_and_curdir_components() {
    let root = Path::new("C:\\proj");
    assert_eq!(
        safe_join(root, Path::new("a/b/c")).unwrap(),
        PathBuf::from("C:\\proj\\a\\b\\c")
    );
    assert_eq!(
        safe_join(root, Path::new("a")).unwrap(),
        PathBuf::from("C:\\proj\\a")
    );
    // `.` resolves to the root itself; `./a/./b` collapses to `a/b`.
    assert_eq!(
        safe_join(root, Path::new(".")).unwrap(),
        PathBuf::from("C:\\proj")
    );
    assert_eq!(
        safe_join(root, Path::new("./a/./b")).unwrap(),
        PathBuf::from("C:\\proj\\a\\b")
    );
    assert_eq!(
        safe_join(root, Path::new("src\\main.rs")).unwrap(),
        PathBuf::from("C:\\proj\\src\\main.rs")
    );
}

#[test]
fn safe_join_rejects_traversal_absolute_and_empty_paths() {
    let root = Path::new("C:\\proj");
    for bad in [
        "",
        "..",
        "../escape",
        "a/../../b",
        "a/../b",
        "a/..",
        "/absolute",
        "/",
        "//server/share/file",
    ] {
        let result = safe_join(root, Path::new(bad));
        assert!(
            matches!(result, Err(WorkspaceError::InvalidPath { .. })),
            "expected InvalidPath for {bad:?}, got {result:?}"
        );
    }

    #[cfg(windows)]
    {
        for bad in [
            "C:\\Windows\\System32",
            "C:/Windows",
            "C:relative",
            "\\\\?\\C:\\x",
            "\\rooted",
        ] {
            let result = safe_join(root, Path::new(bad));
            assert!(
                matches!(result, Err(WorkspaceError::InvalidPath { .. })),
                "expected InvalidPath for {bad:?}, got {result:?}"
            );
        }
    }

    // NUL characters cannot be smuggled through a normal component.
    assert!(matches!(
        safe_join(root, Path::new("bad\0name.txt")),
        Err(WorkspaceError::InvalidPath { .. })
    ));
}

// ----- create_file / create_dir ----------------------------------------

#[test]
fn create_file_succeeds_and_reports_rich_errors() {
    let dir = test_dir();
    let root = dir.path();
    let canonical = fs::canonicalize(root).unwrap();
    fs::create_dir(root.join("sub")).unwrap();

    let created = create_file(root, Path::new("hello.txt")).unwrap();
    assert_eq!(created, canonical.join("hello.txt"));
    assert!(created.is_file());
    assert_eq!(fs::read(&created).unwrap().len(), 0);

    let nested = create_file(root, Path::new("sub/nested.txt")).unwrap();
    assert_eq!(nested, canonical.join("sub").join("nested.txt"));
    assert!(nested.is_file());

    // CurDir components are allowed.
    let dotted = create_file(root, Path::new("./sub/./dotted.txt")).unwrap();
    assert_eq!(dotted, canonical.join("sub").join("dotted.txt"));
    assert!(dotted.is_file());

    // Already exists (file or directory).
    assert!(matches!(
        create_file(root, Path::new("hello.txt")),
        Err(WorkspaceError::AlreadyExists(path)) if path == canonical.join("hello.txt")
    ));
    assert!(matches!(
        create_file(root, Path::new("sub")),
        Err(WorkspaceError::AlreadyExists(_))
    ));

    // Missing parent.
    let err = create_file(root, Path::new("missing/child.txt")).unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::NotFound(path) if path.ends_with("missing")),
        "unexpected: {err:?}"
    );

    // Parent is a regular file.
    let err = create_file(root, Path::new("hello.txt/child.txt")).unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::NotADirectory(path) if path == &canonical.join("hello.txt")),
        "unexpected: {err:?}"
    );

    // Root protection and lexical rejections.
    assert!(matches!(
        create_file(root, Path::new(".")),
        Err(WorkspaceError::ProtectedRoot(_))
    ));
    assert!(matches!(
        create_file(root, Path::new("")),
        Err(WorkspaceError::InvalidPath { .. })
    ));
    assert!(matches!(
        create_file(root, Path::new("../escape.txt")),
        Err(WorkspaceError::InvalidPath { .. })
    ));

    // A missing workspace root is reported as NotFound.
    assert!(matches!(
        create_file(&root.join("no-such-root"), Path::new("a.txt")),
        Err(WorkspaceError::NotFound(_))
    ));
}

#[test]
fn create_dir_succeeds_and_reports_rich_errors() {
    let dir = test_dir();
    let root = dir.path();
    let canonical = fs::canonicalize(root).unwrap();

    let new_dir = create_dir(root, Path::new("newdir")).unwrap();
    assert_eq!(new_dir, canonical.join("newdir"));
    assert!(new_dir.is_dir());

    let child = create_dir(root, Path::new("newdir/child")).unwrap();
    assert_eq!(child, canonical.join("newdir").join("child"));
    assert!(child.is_dir());

    assert!(matches!(
        create_dir(root, Path::new("newdir")),
        Err(WorkspaceError::AlreadyExists(path)) if path == new_dir
    ));
    assert!(matches!(
        create_dir(root, Path::new("missing/child")),
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        create_dir(root, Path::new(".")),
        Err(WorkspaceError::ProtectedRoot(_))
    ));
    assert!(matches!(
        create_dir(root, Path::new("a/../b")),
        Err(WorkspaceError::InvalidPath { .. })
    ));

    // Creating over an existing file is an AlreadyExists, not an overwrite.
    fs::write(root.join("file.txt"), "x").unwrap();
    assert!(matches!(
        create_dir(root, Path::new("file.txt")),
        Err(WorkspaceError::AlreadyExists(_))
    ));
    assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), "x");

    // Parent is a file.
    assert!(matches!(
        create_dir(root, Path::new("file.txt/child")),
        Err(WorkspaceError::NotADirectory(_))
    ));
}

#[test]
fn create_refuses_symlinked_parent_outside_workspace() {
    let workspace = test_dir();
    let outside = test_dir();
    let root = workspace.path();
    if !try_dir_link(outside.path(), &root.join("escape")) {
        eprintln!("skipping linked-parent create test: cannot create directory links");
        return;
    }

    let err = create_file(root, Path::new("escape/evil.txt")).unwrap_err();
    assert!(
        matches!(err, WorkspaceError::OutsideWorkspace(_)),
        "unexpected: {err:?}"
    );
    assert!(!outside.path().join("evil.txt").exists());

    let err = create_dir(root, Path::new("escape/evil_dir")).unwrap_err();
    assert!(
        matches!(err, WorkspaceError::OutsideWorkspace(_)),
        "unexpected: {err:?}"
    );
    assert!(!outside.path().join("evil_dir").exists());
}

// ----- rename_path ------------------------------------------------------

#[test]
fn rename_path_succeeds_for_files_and_directories() {
    let dir = test_dir();
    let root = dir.path();
    let canonical = fs::canonicalize(root).unwrap();
    fs::write(root.join("old.txt"), "hello").unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub").join("child.txt"), "child").unwrap();
    fs::create_dir_all(root.join("dir1")).unwrap();

    let renamed = rename_path(root, Path::new("old.txt"), "new.txt").unwrap();
    assert_eq!(renamed, canonical.join("new.txt"));
    assert_eq!(fs::read_to_string(&renamed).unwrap(), "hello");
    assert!(fs::symlink_metadata(root.join("old.txt")).is_err());

    let nested = rename_path(root, Path::new("sub/child.txt"), "renamed.txt").unwrap();
    assert_eq!(nested, canonical.join("sub").join("renamed.txt"));
    assert!(nested.is_file());
    assert!(fs::symlink_metadata(root.join("sub").join("child.txt")).is_err());

    let renamed_dir = rename_path(root, Path::new("dir1"), "dir2").unwrap();
    assert_eq!(renamed_dir, canonical.join("dir2"));
    assert!(renamed_dir.is_dir());
    assert!(fs::symlink_metadata(root.join("dir1")).is_err());

    // Renaming to the identical name is a clean no-op.
    let same = rename_path(root, Path::new("new.txt"), "new.txt").unwrap();
    assert_eq!(same, renamed);
    assert!(root.join("new.txt").exists());
}

#[test]
fn rename_path_reports_errors_and_rejects_bad_names() {
    let dir = test_dir();
    let root = dir.path();
    fs::write(root.join("source.txt"), "source").unwrap();
    fs::write(root.join("taken.txt"), "taken").unwrap();

    // Destination exists (file or directory).
    assert!(matches!(
        rename_path(root, Path::new("source.txt"), "taken.txt"),
        Err(WorkspaceError::AlreadyExists(_))
    ));
    fs::create_dir(root.join("filled")).unwrap();
    assert!(matches!(
        rename_path(root, Path::new("source.txt"), "filled"),
        Err(WorkspaceError::AlreadyExists(_))
    ));

    // Source missing, or its parent missing.
    assert!(matches!(
        rename_path(root, Path::new("missing.txt"), "other.txt"),
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        rename_path(root, Path::new("missing/child.txt"), "other.txt"),
        Err(WorkspaceError::NotFound(_))
    ));

    // Root protection and lexical rejections for the source.
    assert!(matches!(
        rename_path(root, Path::new("."), "x.txt"),
        Err(WorkspaceError::ProtectedRoot(_))
    ));
    assert!(matches!(
        rename_path(root, Path::new("../source.txt"), "x.txt"),
        Err(WorkspaceError::InvalidPath { .. })
    ));

    // The replacement name must be a single normal file name.
    for bad in [
        "",
        ".",
        "..",
        "sub/other.txt",
        "sub\\other.txt",
        "a/../b",
        "nested/name",
        "C:\\evil.txt",
        "nul\0name",
        "../escape.txt",
    ] {
        let result = rename_path(root, Path::new("source.txt"), bad);
        assert!(
            matches!(result, Err(WorkspaceError::InvalidPath { .. })),
            "new name {bad:?} should be rejected, got {result:?}"
        );
    }
    #[cfg(windows)]
    assert!(matches!(
        rename_path(root, Path::new("source.txt"), "C:evil.txt"),
        Err(WorkspaceError::InvalidPath { .. })
    ));

    // Nothing was renamed or lost along the way.
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "source"
    );
    assert_eq!(fs::read_to_string(root.join("taken.txt")).unwrap(), "taken");
    assert!(!root.join("other.txt").exists());
}

// ----- delete_path ------------------------------------------------------

#[test]
fn delete_path_removes_files_and_directory_trees() {
    let dir = test_dir();
    let root = dir.path();
    fs::write(root.join("file.txt"), "x").unwrap();
    write_file(root, "tree/a.txt", "a");
    write_file(root, "tree/nested/b.txt", "b");
    write_file(root, "tree/nested/deeper/c.txt", "c");

    delete_path(root, Path::new("file.txt")).unwrap();
    assert!(fs::symlink_metadata(root.join("file.txt")).is_err());

    delete_path(root, Path::new("tree")).unwrap();
    assert!(fs::symlink_metadata(root.join("tree")).is_err());

    // Deleting again reports NotFound.
    assert!(matches!(
        delete_path(root, Path::new("file.txt")),
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        delete_path(root, Path::new("tree")),
        Err(WorkspaceError::NotFound(_))
    ));
}

#[test]
fn delete_path_protects_root_and_rejects_traversal() {
    let dir = test_dir();
    let root = dir.path();
    write_file(root, "keep/file.txt", "keep");
    fs::write(root.join("plain.txt"), "plain").unwrap();

    assert!(matches!(
        delete_path(root, Path::new(".")),
        Err(WorkspaceError::ProtectedRoot(_))
    ));
    for bad in [
        "",
        "..",
        "../outside.txt",
        "keep/../../outside.txt",
        "/absolute",
    ] {
        assert!(
            matches!(
                delete_path(root, Path::new(bad)),
                Err(WorkspaceError::InvalidPath { .. })
            ),
            "expected InvalidPath for {bad:?}"
        );
    }

    // A missing target (including one whose parent is missing) is NotFound.
    assert!(matches!(
        delete_path(root, Path::new("missing.txt")),
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        delete_path(root, Path::new("missing/child.txt")),
        Err(WorkspaceError::NotFound(_))
    ));

    // A regular file in the middle of the path means the target cannot exist.
    assert!(matches!(
        delete_path(root, Path::new("plain.txt/child.txt")),
        Err(WorkspaceError::NotFound(_))
    ));

    // Nothing was removed.
    assert!(root.join("plain.txt").is_file());
    assert!(root.join("keep").join("file.txt").is_file());
    assert!(root.is_dir());
}

#[test]
fn delete_path_unlinks_symlinks_without_touching_targets() {
    let workspace = test_dir();
    let outside = test_dir();
    let root = workspace.path();
    fs::write(outside.path().join("target.txt"), "target").unwrap();
    write_file(outside.path(), "dir/deep.txt", "deep");

    // File symlinks need a privilege that is not always available; directory links
    // fall back to junctions, which never need one.
    let file_link_ok = try_symlink_file(
        &outside.path().join("target.txt"),
        &root.join("file_link.txt"),
    );
    let dir_link_ok = try_dir_link(&outside.path().join("dir"), &root.join("dir_link"));
    if !file_link_ok && !dir_link_ok {
        eprintln!("skipping link delete test: cannot create any links here");
        return;
    }

    if file_link_ok {
        delete_path(root, Path::new("file_link.txt")).unwrap();
        assert!(fs::symlink_metadata(root.join("file_link.txt")).is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("target.txt")).unwrap(),
            "target"
        );
    }
    if !dir_link_ok {
        eprintln!("skipping directory link assertions: cannot create directory links");
        return;
    }

    // Deleting through a symlinked parent must not escape the workspace.
    let err = delete_path(root, Path::new("dir_link/deep.txt")).unwrap_err();
    assert!(
        matches!(err, WorkspaceError::OutsideWorkspace(_)),
        "unexpected: {err:?}"
    );
    assert!(outside.path().join("dir").join("deep.txt").is_file());

    // Deleting the link itself removes only the link.
    delete_path(root, Path::new("dir_link")).unwrap();
    assert!(fs::symlink_metadata(root.join("dir_link")).is_err());
    assert!(outside.path().join("dir").join("deep.txt").is_file());
}

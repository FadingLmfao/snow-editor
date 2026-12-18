use std::fs;
use std::path::Path;

use super::super::index::scan_workspace;
use super::*;
use crate::workspace::test_support::{dir_names, test_dir, try_symlink_file, write_file};

/// Assert that no staged replacement temporary file is left in `dir`.
fn assert_no_temp_files(dir: &Path) {
    let leftovers: Vec<String> = dir_names(dir)
        .into_iter()
        .filter(|name| name.starts_with(TEMP_FILE_PREFIX))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary replacement files left behind in {}: {leftovers:?}",
        dir.display()
    );
}

// ----- replace_workspace ------------------------------------------------

#[test]
fn replace_literal_preserves_endings_and_skips_unsaved_files() {
    let dir = test_dir();
    let first = write_file(
        dir.path(),
        "a.txt",
        "Hello world\r\nhello again\r\nnothing here\r\n",
    );
    let second = write_file(dir.path(), "b.txt", "HELLO\n");
    let index = scan_workspace(dir.path()).unwrap();

    let report = replace_workspace(
        &index,
        "hello",
        "$1 world",
        &SearchOptions::default(),
        std::slice::from_ref(&second),
    )
    .unwrap();
    assert_eq!(report.files_scanned, 2);
    assert_eq!(
        report.files_changed,
        vec![fs::canonicalize(&first).unwrap()]
    );
    assert_eq!(report.replacements, 2);
    assert_eq!(report.skipped_unsaved, 1);
    assert!(report.failed.is_empty());
    // Literal mode treats `$1` literally and preserves CRLF endings.
    assert_eq!(
        fs::read_to_string(&first).unwrap(),
        "$1 world world\r\n$1 world again\r\nnothing here\r\n"
    );
    // The unsaved file was left untouched.
    assert_eq!(fs::read_to_string(&second).unwrap(), "HELLO\n");

    // Case-sensitive replacement only touches the exact match.
    let report = replace_workspace(
        &index,
        "HELLO",
        "hi",
        &SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(
        report.files_changed,
        vec![fs::canonicalize(&second).unwrap()]
    );
    assert_eq!(fs::read_to_string(&second).unwrap(), "hi\n");
}

#[test]
fn replace_regex_expands_captures_per_line() {
    let dir = test_dir();
    let file = write_file(dir.path(), "code.rs", "let width = 10;\nlet height = 20;\n");
    let index = scan_workspace(dir.path()).unwrap();
    let report = replace_workspace(
        &index,
        r"let (\w+) = (\d+);",
        "$1: $2",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(report.replacements, 2);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "width: 10\nheight: 20\n"
    );

    // Anchors apply to lines, matching search semantics.
    let anchored = replace_workspace(
        &index,
        "^width",
        "WIDTH",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
        &[],
    )
    .unwrap();
    assert_eq!(anchored.replacements, 1);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "WIDTH: 10\nheight: 20\n"
    );
}

#[test]
fn replace_handles_binary_files_and_invalid_patterns() {
    let dir = test_dir();
    let binary = dir.path().join("blob.bin");
    fs::write(&binary, b"hello\0hello").unwrap();
    let text = write_file(dir.path(), "notes.txt", "hello\n");
    let index = scan_workspace(dir.path()).unwrap();
    let report = replace_workspace(&index, "hello", "bye", &SearchOptions::default(), &[]).unwrap();
    assert_eq!(report.files_changed, vec![fs::canonicalize(&text).unwrap()]);
    assert_eq!(fs::read_to_string(&text).unwrap(), "bye\n");
    assert_eq!(fs::read(binary).unwrap(), b"hello\0hello");

    let error = replace_workspace(
        &index,
        "(",
        "x",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
        &[],
    )
    .unwrap_err();
    assert!(matches!(error, SearchError::InvalidPattern(_)));
    let empty = replace_workspace(&index, "", "x", &SearchOptions::default(), &[]).unwrap();
    assert!(empty.files_changed.is_empty());
    assert_eq!(empty.replacements, 0);
}

#[test]
fn replace_skips_invalid_utf8_and_oversized_files_like_search() {
    let dir = test_dir();
    let root = dir.path();
    let text = write_file(root, "text.txt", "hello world\n");
    // Not valid UTF-8, even though the bytes contain "hello".
    fs::write(root.join("invalid.txt"), b"hello\xff\xfe").unwrap();
    // Larger than 8 MiB, even though the match is at the very beginning.
    let mut big = vec![b'a'; 8 * 1024 * 1024 + 1];
    big[..5].copy_from_slice(b"hello");
    fs::write(root.join("big.txt"), &big).unwrap();
    let index = scan_workspace(root).unwrap();
    assert_eq!(index.file_count(), 3);

    let report = replace_workspace(&index, "hello", "bye", &SearchOptions::default(), &[]).unwrap();
    // Only the valid UTF-8 text file counts as scanned and changed.
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_changed, vec![fs::canonicalize(&text).unwrap()]);
    assert_eq!(report.replacements, 1);
    assert!(report.failed.is_empty());
    assert_eq!(fs::read_to_string(&text).unwrap(), "bye world\n");
    assert_eq!(
        fs::read(root.join("invalid.txt")).unwrap(),
        b"hello\xff\xfe"
    );
    assert_eq!(fs::read(root.join("big.txt")).unwrap(), big);
    assert_no_temp_files(root);
}

// ----- atomic replacement: success and preservation ---------------------

#[test]
fn replace_preserves_bom_crlf_and_missing_final_newline_without_temp_leftovers() {
    let dir = test_dir();
    let file = write_file(dir.path(), "bom.txt", "\u{FEFF}hello\r\nhello");
    let index = scan_workspace(dir.path()).unwrap();

    let report = replace_workspace(&index, "hello", "bye", &SearchOptions::default(), &[]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_changed, vec![fs::canonicalize(&file).unwrap()]);
    assert_eq!(report.replacements, 2);
    assert_eq!(report.skipped_unsaved, 0);
    assert!(report.failed.is_empty());

    // The UTF-8 BOM, CRLF terminators and the missing final newline all survive.
    let bytes = fs::read(&file).unwrap();
    assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
    assert_eq!(bytes, "\u{FEFF}bye\r\nbye".as_bytes());

    // The atomic swap consumed the temporary file and left nothing else behind.
    assert_eq!(dir_names(dir.path()), vec!["bom.txt"]);
    assert_no_temp_files(dir.path());
}

#[cfg(unix)]
#[test]
fn replace_preserves_unix_file_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = test_dir();
    let private = write_file(dir.path(), "private.txt", "old secret\n");
    let script = write_file(dir.path(), "run.sh", "echo old\n");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let index = scan_workspace(dir.path()).unwrap();

    let report = replace_workspace(&index, "old", "new", &SearchOptions::default(), &[]).unwrap();
    assert_eq!(report.files_scanned, 2);
    assert_eq!(report.replacements, 2);
    assert!(report.failed.is_empty());

    // Replacing through a new inode would otherwise lose both the private mode and
    // the executable bit.
    assert_eq!(fs::read_to_string(&private).unwrap(), "new secret\n");
    assert_eq!(fs::read_to_string(&script).unwrap(), "echo new\n");
    assert_eq!(
        fs::metadata(&private).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&script).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_no_temp_files(dir.path());
}

#[test]
fn replace_that_leaves_text_unchanged_is_not_reported_as_changed() {
    let dir = test_dir();
    let file = write_file(dir.path(), "same.txt", "same\n");
    let index = scan_workspace(dir.path()).unwrap();

    let report = replace_workspace(&index, "same", "same", &SearchOptions::default(), &[]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert!(report.files_changed.is_empty());
    assert_eq!(report.replacements, 0);
    assert!(report.failed.is_empty());
    assert_eq!(fs::read_to_string(&file).unwrap(), "same\n");
    assert_no_temp_files(dir.path());
}

// ----- atomic replacement: failure safety -------------------------------

/// Open `path` with read and write sharing but without delete sharing.
///
/// The atomic replace step is a rename; on Windows `MoveFileExW` needs delete access
/// to the target, so this handle makes the swap fail with a sharing violation while
/// reading the file (the search/replace scan and the write-access probe) still
/// succeeds. Unix allows renaming over open files, so the Unix test makes the
/// parent directory read-only instead.
#[cfg(windows)]
fn block_delete_sharing(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .expect("open blocking handle")
}

/// Make `dir` read-only for the current user; returns the original permissions when
/// the lock is effective, or `None` when the user bypasses permission bits (root),
/// in which case the failure cannot be induced this way.
#[cfg(unix)]
fn deny_directory_writes(dir: &Path) -> Option<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;

    let original = fs::metadata(dir).unwrap().permissions();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = dir.join(".write-probe");
    match fs::write(&probe, b"x") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            fs::set_permissions(dir, original).unwrap();
            None
        }
        Err(_) => Some(original),
    }
}

#[test]
fn replace_refuses_read_only_file_and_leaves_it_untouched() {
    let dir = test_dir();
    let file = write_file(dir.path(), "locked.txt", "old value\n");
    let index = scan_workspace(dir.path()).unwrap();

    let original_permissions = fs::metadata(&file).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();

    // A user that bypasses permissions (e.g. root on Unix) would not exercise the
    // failure path; skip rather than assert a platform-dependent outcome.
    if fs::OpenOptions::new().write(true).open(&file).is_ok() {
        fs::set_permissions(&file, original_permissions).unwrap();
        eprintln!("skipping read-only replace test: current user can write read-only files");
        return;
    }

    let report = replace_workspace(&index, "old", "new", &SearchOptions::default(), &[]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert!(report.files_changed.is_empty());
    assert_eq!(report.replacements, 0);
    assert_eq!(report.failed.len(), 1, "failed: {:?}", report.failed);
    assert_eq!(report.failed[0].0, fs::canonicalize(&file).unwrap());
    assert!(!report.failed[0].1.is_empty());

    // The original content and its read-only protection are intact, and the
    // write-access check refused the target before staging any temporary file.
    assert_eq!(fs::read_to_string(&file).unwrap(), "old value\n");
    assert!(fs::metadata(&file).unwrap().permissions().readonly());
    assert_eq!(dir_names(dir.path()), vec!["locked.txt"]);
    assert_no_temp_files(dir.path());

    // Restore write access so the scratch directory can be cleaned up.
    fs::set_permissions(&file, original_permissions).unwrap();
}

#[test]
fn replace_failure_keeps_original_and_removes_temp_while_other_files_still_change() {
    let dir = test_dir();
    let root = dir.path();
    let good = write_file(root, "good.txt", "old good\n");
    let locked = write_file(root, "locked/bad.txt", "old bad\n");
    let index = scan_workspace(root).unwrap();

    // Induce a real write failure for `locked/bad.txt` only.
    #[cfg(windows)]
    let blocker = block_delete_sharing(&locked);
    #[cfg(unix)]
    let directory_lock = {
        let Some(permissions) = deny_directory_writes(&root.join("locked")) else {
            eprintln!("skipping replace-failure test: cannot deny writes to a directory here");
            return;
        };
        permissions
    };

    let report = replace_workspace(&index, "old", "new", &SearchOptions::default(), &[]).unwrap();

    // Release the induced failure before asserting on disk state.
    #[cfg(windows)]
    drop(blocker);
    #[cfg(unix)]
    fs::set_permissions(&root.join("locked"), directory_lock).unwrap();

    // The report is still per-file: the writable file changed, the blocked one is
    // listed as failed with an error message, and nothing was silently dropped.
    assert_eq!(report.files_scanned, 2);
    assert_eq!(report.replacements, 1);
    assert_eq!(report.skipped_unsaved, 0);
    assert_eq!(report.files_changed, vec![fs::canonicalize(&good).unwrap()]);
    assert_eq!(report.failed.len(), 1, "failed: {:?}", report.failed);
    assert_eq!(report.failed[0].0, fs::canonicalize(&locked).unwrap());
    assert!(!report.failed[0].1.is_empty());

    // The failed target kept its old contents; the other file was fully replaced.
    assert_eq!(fs::read_to_string(&good).unwrap(), "new good\n");
    assert_eq!(fs::read_to_string(&locked).unwrap(), "old bad\n");
    // No staged temporary file is left behind in either directory.
    assert_eq!(dir_names(root), vec!["good.txt", "locked"]);
    assert_eq!(dir_names(&root.join("locked")), vec!["bad.txt"]);
    assert_no_temp_files(root);
    assert_no_temp_files(&root.join("locked"));
}

// ----- atomic replacement: target guards --------------------------------

#[test]
fn atomic_replace_refuses_a_directory_target_without_creating_temp_files() {
    let dir = test_dir();
    let target = dir.path().join("folder");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("inside.txt"), "keep").unwrap();

    let error = atomic_replace(&target, b"replacement").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(target.is_dir());
    assert_eq!(
        fs::read_to_string(target.join("inside.txt")).unwrap(),
        "keep"
    );
    assert_eq!(dir_names(dir.path()), vec!["folder"]);
    assert_no_temp_files(dir.path());
}

#[test]
fn atomic_replace_refuses_a_symlink_without_touching_link_or_target() {
    let dir = test_dir();
    let root = dir.path();
    let target = write_file(root, "real.txt", "real\n");
    let link = root.join("link.txt");
    if !try_symlink_file(&target, &link) {
        eprintln!("skipping symlink replace test: cannot create file symlinks here");
        return;
    }

    let error = atomic_replace(&link, b"replacement").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    // The target is untouched and the path is still a link to it.
    assert_eq!(fs::read_to_string(&target).unwrap(), "real\n");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(dir_names(root), vec!["link.txt", "real.txt"]);
    assert_no_temp_files(root);
}

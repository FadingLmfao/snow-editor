use super::*;

#[test]
fn non_file_uris_are_rejected() {
    assert_eq!(uri_to_path("untitled:Untitled-1"), None);
    assert_eq!(uri_to_path("https://example.com/a.rs"), None);
    assert_eq!(uri_to_path("https://example.com/file:///C:/a.rs"), None);
    assert_eq!(
        uri_to_path("file:/tmp/a.rs"),
        None,
        "authority marker required"
    );
    assert_eq!(uri_to_path("file://"), None);
    assert_eq!(uri_to_path(""), None);
    assert_eq!(uri_to_path("not a uri"), None);
}

#[test]
fn malformed_percent_escapes_are_rejected() {
    assert_eq!(uri_to_path("file:///tmp/a%2"), None);
    assert_eq!(uri_to_path("file:///tmp/a%zz"), None);
    assert_eq!(uri_to_path("file:///tmp/a%"), None);
}

#[test]
fn round_trips_names_with_spaces_and_unicode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a b").join("naïve ü.rs");
    let uri = path_to_uri(&path);
    assert!(uri.starts_with("file:///"), "{uri}");
    assert!(uri.contains("a%20b"), "{uri}");
    assert!(!uri.contains(' '), "{uri}");
    assert!(!uri.contains('ü'), "{uri}");
    assert_eq!(uri_to_path(&uri), Some(path));
}

#[test]
fn round_trips_tempdir_and_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    let uri = path_to_uri(dir.path());
    assert_eq!(uri_to_path(&uri), Some(dir.path().to_path_buf()));

    // A relative path is resolved against the current directory first.
    let relative = Path::new("snow lsp relative.rs");
    let uri = path_to_uri(relative);
    let expected = std::path::absolute(relative).unwrap();
    assert_eq!(uri_to_path(&uri), Some(expected));
}

#[test]
fn encodes_characters_that_would_break_the_uri() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a#b?c%d.rs");
    let uri = path_to_uri(&path);
    assert!(uri.contains("a%23b%3Fc%25d.rs"), "{uri}");
    assert!(!uri.contains('#') && !uri.contains('?'), "{uri}");
    assert_eq!(uri_to_path(&uri), Some(path));
}

#[test]
fn localhost_authority_is_treated_as_empty() {
    #[cfg(not(windows))]
    assert_eq!(
        uri_to_path("file://localhost/tmp/a%20b.rs"),
        Some(PathBuf::from("/tmp/a b.rs"))
    );
    #[cfg(windows)]
    assert_eq!(
        uri_to_path("file://localhost/C:/a%20b.rs"),
        Some(PathBuf::from(r"C:\a b.rs"))
    );
}

#[test]
fn query_and_fragment_are_ignored() {
    #[cfg(not(windows))]
    assert_eq!(
        uri_to_path("file:///tmp/a.rs?x=1#L2"),
        Some(PathBuf::from("/tmp/a.rs"))
    );
    #[cfg(windows)]
    assert_eq!(
        uri_to_path("file:///C:/a.rs?x=1#L2"),
        Some(PathBuf::from(r"C:\a.rs"))
    );
}

#[cfg(windows)]
#[test]
fn windows_drive_paths_round_trip() {
    assert_eq!(
        path_to_uri(Path::new(r"C:\Users\A B\main.rs")),
        "file:///C:/Users/A%20B/main.rs"
    );
    assert_eq!(
        uri_to_path("file:///C:/Users/A%20B/main.rs"),
        Some(PathBuf::from(r"C:\Users\A B\main.rs"))
    );
    // A lower-case drive letter is preserved as given.
    assert_eq!(
        uri_to_path("file:///c:/x/y.rs"),
        Some(PathBuf::from(r"c:\x\y.rs"))
    );
    assert_eq!(
        uri_to_path("file:///C%3A/x/y.rs"),
        Some(PathBuf::from(r"C:\x\y.rs"))
    );
    // Verbatim prefixes are stripped when producing URIs.
    assert_eq!(
        path_to_uri(Path::new(r"\\?\C:\Users\A B\main.rs")),
        "file:///C:/Users/A%20B/main.rs"
    );
    assert_eq!(
        path_to_uri(Path::new(r"\\?\UNC\server\share\dir\f.rs")),
        "file://server/share/dir/f.rs"
    );
}

#[cfg(windows)]
#[test]
fn windows_unc_paths_round_trip() {
    assert_eq!(
        path_to_uri(Path::new(r"\\server\share\dir\f.rs")),
        "file://server/share/dir/f.rs"
    );
    assert_eq!(
        uri_to_path("file://server/share/dir/f.rs"),
        Some(PathBuf::from(r"\\server\share\dir\f.rs"))
    );
    assert_eq!(
        uri_to_path("file://server/share/a%20b/f.rs"),
        Some(PathBuf::from(r"\\server\share\a b\f.rs"))
    );
}

#[cfg(unix)]
#[test]
fn unix_absolute_paths_are_not_mistaken_for_drive_paths() {
    assert_eq!(path_to_uri(Path::new("/tmp/x.rs")), "file:///tmp/x.rs");
    assert_eq!(
        uri_to_path("file:///tmp/x.rs"),
        Some(PathBuf::from("/tmp/x.rs"))
    );
    // A colon in a Unix file name stays a path character, not a drive.
    assert_eq!(
        uri_to_path("file:///tmp/a:b.rs"),
        Some(PathBuf::from("/tmp/a:b.rs"))
    );
}

#[cfg(unix)]
#[test]
fn unix_round_trip_keeps_non_utf8_bytes_escaped() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let path = PathBuf::from(OsStr::from_bytes(b"/tmp/snow-\xff.rs"));
    let uri = path_to_uri(&path);
    assert_eq!(uri, "file:///tmp/snow-%FF.rs");
    assert_eq!(uri_to_path(&uri), Some(path));
}

#[test]
fn canonical_path_matches_canonicalize_for_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a b.rs");
    fs::write(&file, "fn main() {}").unwrap();
    let expected = fs::canonicalize(&file).unwrap();
    assert_eq!(canonical_path(&file), expected);
    // A different spelling of the same file normalises to the same key.
    let indirect = dir.path().join(".").join("a b.rs");
    assert_eq!(canonical_path(&indirect), expected);
}

#[test]
fn canonical_path_handles_not_yet_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("new file.rs");
    let key = canonical_path(&missing);
    let expected_parent = fs::canonicalize(dir.path()).unwrap();
    assert_eq!(key, expected_parent.join("new file.rs"));
    // Repeated calls are stable, so open/change/diagnostic lookups agree.
    assert_eq!(canonical_path(&missing), key);
}

#[test]
fn strip_verbatim_only_changes_windows_verbatim_prefixes() {
    let plain = Path::new("/tmp/x.rs");
    assert_eq!(strip_verbatim_path(plain), plain);
    #[cfg(windows)]
    {
        assert_eq!(
            strip_verbatim_path(Path::new(r"\\?\C:\Users\x.rs")),
            PathBuf::from(r"C:\Users\x.rs")
        );
        assert_eq!(
            strip_verbatim_path(Path::new(r"\\?\UNC\server\share\x.rs")),
            PathBuf::from(r"\\server\share\x.rs")
        );
        assert_eq!(
            strip_verbatim_path(Path::new(r"C:\Users\x.rs")),
            PathBuf::from(r"C:\Users\x.rs")
        );
    }
}

#[test]
fn verbatim_text_stripping_is_scoped_to_windows_prefixes() {
    assert_eq!(strip_verbatim_text("//?/C:/x"), "C:/x");
    assert_eq!(
        strip_verbatim_text("//?/UNC/server/share/x"),
        "//server/share/x"
    );
    assert_eq!(strip_verbatim_text("//server/share/x"), "//server/share/x");
    assert_eq!(strip_verbatim_text("/home/u/x"), "/home/u/x");
}

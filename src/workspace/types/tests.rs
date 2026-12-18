use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use super::super::search::SearchError;
use super::*;

#[test]
fn relative_uses_forward_slashes_and_lossy_decoding() {
    let root = PathBuf::from("C:\\proj");
    let index = WorkspaceIndex {
        root: root.clone(),
        root_name: "proj".to_string(),
        dirs: BTreeMap::new(),
        files: Vec::new(),
        truncated: false,
    };

    assert_eq!(index.relative(&root), "");
    assert_eq!(
        index.relative(&root.join("src").join("main.rs")),
        "src/main.rs"
    );
    assert_eq!(
        index.relative(&root.join("sub").join("nested")),
        "sub/nested"
    );
    // Paths outside the root are returned lossily with forward slashes.
    assert_eq!(
        index.relative(Path::new("C:\\elsewhere\\file.txt")),
        "C:/elsewhere/file.txt"
    );

    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        // Unpaired surrogate: valid in an NTFS name, not valid Unicode.
        let weird = OsString::from_wide(&[0x0061, 0xD800, 0x0062]);
        assert_eq!(index.relative(&root.join(&weird)), "a\u{FFFD}b");
    }
}

#[test]
fn error_messages_are_descriptive() {
    let io_error = WorkspaceError::Io {
        action: "read directory",
        path: PathBuf::from("C:\\x"),
        source: io::Error::new(io::ErrorKind::PermissionDenied, "access denied"),
    };
    assert_eq!(
        io_error.to_string(),
        "failed to read directory `C:\\x`: access denied"
    );
    assert!(std::error::Error::source(&io_error).is_some());

    assert_eq!(
        WorkspaceError::NotADirectory(PathBuf::from("C:\\a")).to_string(),
        "`C:\\a` is not a directory"
    );
    assert_eq!(
        WorkspaceError::InvalidPath {
            path: PathBuf::from("../x"),
            reason: "`..` components are not allowed".to_string(),
        }
        .to_string(),
        "invalid path `../x`: `..` components are not allowed"
    );
    assert_eq!(
        WorkspaceError::OutsideWorkspace(PathBuf::from("C:\\out")).to_string(),
        "`C:\\out` resolves outside the workspace"
    );
    assert_eq!(
        WorkspaceError::AlreadyExists(PathBuf::from("C:\\a")).to_string(),
        "`C:\\a` already exists"
    );
    assert_eq!(
        WorkspaceError::NotFound(PathBuf::from("C:\\a")).to_string(),
        "`C:\\a` does not exist"
    );
    assert_eq!(
        WorkspaceError::ProtectedRoot(PathBuf::from("C:\\a")).to_string(),
        "refusing to modify the workspace root `C:\\a`"
    );

    let search_invalid = SearchError::InvalidPattern("bad".to_string());
    assert_eq!(search_invalid.to_string(), "invalid search pattern: bad");
    assert!(std::error::Error::source(&search_invalid).is_none());

    let search_io = SearchError::Io {
        path: PathBuf::from("C:\\f"),
        source: io::Error::other("boom"),
    };
    assert_eq!(search_io.to_string(), "failed to read `C:\\f`: boom");
    assert!(std::error::Error::source(&search_io).is_some());
}

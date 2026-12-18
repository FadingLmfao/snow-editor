//! Shared fixtures for workspace unit tests (compiled only under `cfg(test)`).
//!
//! The workspace submodules' test modules all need the same scratch directory,
//! file writer and symlink-availability helpers; keeping them here avoids five
//! copies without exposing anything in non-test builds.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

/// Create a scratch directory under `target/test-tmp`.
///
/// The compiled test binaries are only allowed to write beneath the project's
/// `target` directory in this environment, so the system temp directory cannot
/// be used for `tempfile::tempdir()`.
pub(super) fn test_dir() -> TempDir {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

/// Write `content` to `root/relative`, creating parent directories as needed.
pub(super) fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
    path
}

/// Names of the immediate entries in `dir`, sorted for deterministic assertions.
pub(super) fn dir_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Try to create a file symlink; returns false when the platform refuses (for
/// example Windows without Developer Mode or administrator rights).
pub(super) fn try_symlink_file(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

/// Try to create a directory symlink; returns false when the platform refuses.
pub(super) fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

/// Try to create a directory junction (Windows, no privilege required).
#[cfg(windows)]
fn try_junction(target: &Path, link: &Path) -> bool {
    matches!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status(),
        Ok(status) if status.success()
    )
}

/// Try to create a directory link: a real symlink when the platform allows it,
/// otherwise (on Windows without the symlink privilege) a junction. Both are
/// reparse points that Rust reports through `FileType::is_symlink`, so the same
/// safety rules apply to either.
pub(super) fn try_dir_link(target: &Path, link: &Path) -> bool {
    if try_symlink_dir(target, link) {
        return true;
    }
    #[cfg(windows)]
    {
        try_junction(target, link)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

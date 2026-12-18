//! Lightweight polling-based watcher for files open in the editor.
//!
//! A full filesystem watcher is deliberately out of scope: we compare the
//! modification time and length of each open document on a short timer, which
//! is cheap, dependency-free and catches external edits to the files the user
//! actually has open.

use std::fs::Metadata;
use std::path::Path;
use std::time::SystemTime;

/// Metadata fingerprint recorded when a tab is loaded, saved or reloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

impl FileStamp {
    pub fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        }
    }

    pub fn read(path: &Path) -> Option<Self> {
        std::fs::metadata(path)
            .ok()
            .map(|meta| Self::from_metadata(&meta))
    }

    pub fn changed(&self, other: &Self) -> bool {
        self.modified != other.modified || self.len != other.len
    }
}

/// Decision for one open file on each watcher tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchAction {
    /// Nothing on disk differs from the last known stamp.
    Unchanged,
    /// The file changed on disk and the editor buffer is clean: reload it.
    Reload,
    /// The file changed on disk while the editor buffer is dirty: warn the user.
    Conflict,
    /// A previously present file no longer exists.
    Missing,
}

/// Compare the previous stamp with the current one and the tab's dirty state.
pub fn decide(previous: Option<FileStamp>, current: Option<FileStamp>, dirty: bool) -> WatchAction {
    match (previous, current) {
        (Some(previous), Some(current)) if !previous.changed(&current) => WatchAction::Unchanged,
        (_, Some(_)) => {
            if dirty {
                WatchAction::Conflict
            } else {
                WatchAction::Reload
            }
        }
        (Some(_), None) => WatchAction::Missing,
        (None, None) => WatchAction::Unchanged,
    }
}

/// Snapshot metadata for every indexed workspace directory. Directory
/// modification times change when entries are created, deleted or renamed
/// inside them, which is enough to detect tree changes cheaply.
pub fn snapshot_dirs(dirs: &[std::path::PathBuf]) -> Vec<(std::path::PathBuf, FileStamp)> {
    dirs.iter()
        .filter_map(|dir| FileStamp::read(dir).map(|stamp| (dir.clone(), stamp)))
        .collect()
}

/// True when any snapshotted directory disappeared or changed metadata.
pub fn dirs_changed(snapshot: &[(std::path::PathBuf, FileStamp)]) -> bool {
    snapshot
        .iter()
        .any(|(dir, stamp)| match FileStamp::read(dir) {
            Some(current) => stamp.changed(&current),
            None => true,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    fn scratch_dir(name: &str) -> PathBuf {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!("watch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stamps_are_none_for_missing_files_and_change_with_content() {
        let dir = scratch_dir("stamp");
        let path = dir.join("note.txt");
        assert_eq!(FileStamp::read(&path), None);

        fs::write(&path, "one").unwrap();
        let first = FileStamp::read(&path).expect("file exists");
        assert_eq!(first.len, 3);
        assert_eq!(FileStamp::read(&path), Some(first));

        fs::write(&path, "one plus more").unwrap();
        let second = FileStamp::read(&path).expect("file exists");
        assert!(first.changed(&second));
        assert!(!second.changed(&second));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decide_covers_reload_conflict_missing_and_unchanged() {
        let old = FileStamp {
            modified: Some(SystemTime::UNIX_EPOCH),
            len: 10,
        };
        let new = FileStamp {
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5)),
            len: 12,
        };
        assert_eq!(decide(Some(old), Some(old), false), WatchAction::Unchanged);
        assert_eq!(decide(Some(old), Some(old), true), WatchAction::Unchanged);
        assert_eq!(decide(Some(old), Some(new), false), WatchAction::Reload);
        assert_eq!(decide(Some(old), Some(new), true), WatchAction::Conflict);
        assert_eq!(decide(Some(old), None, false), WatchAction::Missing);
        assert_eq!(decide(Some(old), None, true), WatchAction::Missing);
        assert_eq!(decide(None, None, false), WatchAction::Unchanged);
        assert_eq!(decide(None, Some(new), false), WatchAction::Reload);
        assert_eq!(decide(None, Some(new), true), WatchAction::Conflict);
    }

    #[test]
    fn directory_snapshots_detect_created_deleted_and_missing_dirs() {
        let dir = scratch_dir("tree");
        let sub = dir.join("src");
        fs::create_dir_all(&sub).unwrap();
        let dirs = vec![dir.clone(), sub.clone()];
        let mut snapshot = snapshot_dirs(&dirs);
        assert_eq!(snapshot.len(), 2);
        assert!(!dirs_changed(&snapshot));

        std::thread::sleep(Duration::from_millis(30));
        fs::write(sub.join("new.txt"), "new").unwrap();
        assert!(
            dirs_changed(&snapshot),
            "creating a file should change src/ mtime"
        );
        snapshot = snapshot_dirs(&dirs);
        assert!(!dirs_changed(&snapshot));

        std::thread::sleep(Duration::from_millis(30));
        fs::remove_file(sub.join("new.txt")).unwrap();
        assert!(
            dirs_changed(&snapshot),
            "deleting a file should change src/ mtime"
        );
        snapshot = snapshot_dirs(&dirs);
        assert!(!dirs_changed(&snapshot));

        let missing = vec![(dir.join("gone"), snapshot[0].1)];
        assert!(dirs_changed(&missing));
        let _ = fs::remove_dir_all(&dir);
    }
}

//! Document persistence: loading, saving, BOM/line-ending serialization and
//! the [`DocumentError`] type.
//!
//! Loading refuses binary, non-UTF-8 and oversized files with an explanatory
//! error instead of mangling them. Saving writes through a sibling temporary
//! file and renames, so an interrupted write cannot truncate the user's
//! existing file. The text buffer itself always uses LF; this module converts
//! to the document's [`LineEnding`] and optional BOM only when serializing and
//! strips/normalizes them when loading.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::Document;
use crate::editor::line_ending::{self, LineEnding};

/// Opening a file larger than this is refused with an explanatory error rather
/// than allocating an unbounded buffer (or duplicating it during normalization).
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const BOM: char = '\u{feff}';

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum DocumentError {
    /// `save()` was called on a buffer that has never been associated with a path.
    NoPath,
    InvalidPath(PathBuf),
    NotUtf8 {
        path: PathBuf,
    },
    Binary {
        path: PathBuf,
    },
    TooLarge {
        path: PathBuf,
        size: u64,
    },
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPath => write!(formatter, "the document has no file path yet"),
            Self::InvalidPath(path) => {
                write!(formatter, "`{}` is not a valid file path", path.display())
            }
            Self::NotUtf8 { path } => write!(
                formatter,
                "`{}` is not valid UTF-8 text, so SnowEditor cannot edit it",
                path.display()
            ),
            Self::Binary { path } => write!(
                formatter,
                "`{}` looks like a binary file (it contains NUL bytes)",
                path.display()
            ),
            Self::TooLarge { path, size } => write!(
                formatter,
                "`{}` is {:.1} MiB, larger than SnowEditor's {} MiB editing limit",
                path.display(),
                *size as f64 / (1024.0 * 1024.0),
                MAX_FILE_BYTES / (1024 * 1024)
            ),
            Self::Io {
                action,
                path,
                source,
            } => write!(
                formatter,
                "failed to {action} `{}`: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DocumentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Document {
    /// Load a UTF-8 text file from disk. Binary and non-UTF-8 files are refused
    /// with an explanatory error rather than silently mangled.
    ///
    /// A leading BOM is stripped from the buffer and remembered for saving; the
    /// dominant line ending is detected and remembered; the buffer is
    /// normalized to LF.
    pub fn from_path(path: &Path) -> Result<Self, DocumentError> {
        let metadata = fs::metadata(path).map_err(|source| DocumentError::Io {
            action: "read file",
            path: path.to_owned(),
            source,
        })?;
        if metadata.len() > MAX_FILE_BYTES {
            return Err(DocumentError::TooLarge {
                path: path.to_owned(),
                size: metadata.len(),
            });
        }
        let bytes = fs::read(path).map_err(|source| DocumentError::Io {
            action: "read file",
            path: path.to_owned(),
            source,
        })?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(DocumentError::TooLarge {
                path: path.to_owned(),
                size: bytes.len() as u64,
            });
        }
        let text = String::from_utf8(bytes).map_err(|_| DocumentError::NotUtf8 {
            path: path.to_owned(),
        })?;
        if text.contains('\0') {
            return Err(DocumentError::Binary {
                path: path.to_owned(),
            });
        }

        let has_bom = text.starts_with(BOM);
        let text = text.strip_prefix(BOM).unwrap_or(&text);
        let line_ending = LineEnding::detect(text);
        let normalized = line_ending::normalize_newlines(text);
        let mut document = Self::from_text(&normalized);
        document.path = Some(path.to_owned());
        document.line_ending = line_ending;
        document.has_bom = has_bom;
        Ok(document)
    }

    /// The exact bytes that saving would write, including the BOM and the
    /// configured line ending.
    pub fn to_file_text(&self) -> String {
        let mut out = String::with_capacity(self.buffer.len() + 16);
        if self.has_bom {
            out.push(BOM);
        }
        match self.line_ending {
            LineEnding::Lf => out.push_str(self.buffer.as_str()),
            LineEnding::Crlf => {
                // Reserve room for the extra '\r' bytes on every line.
                out.reserve(self.buffer.len());
                for (index, part) in self.buffer.as_str().split('\n').enumerate() {
                    if index > 0 {
                        out.push_str("\r\n");
                    }
                    out.push_str(part);
                }
            }
        }
        out
    }

    /// Save to the current path. Fails with [`DocumentError::NoPath`] for
    /// untitled buffers.
    pub fn save(&mut self) -> Result<(), DocumentError> {
        let path = self.path.clone().ok_or(DocumentError::NoPath)?;
        let content = self.to_file_text();
        write_atomic(&path, &content)?;
        self.dirty = false;
        self.coalesce = false;
        Ok(())
    }

    /// Save to a new path and adopt it on success. The previous path and dirty
    /// state are untouched if the write fails.
    pub fn save_as(&mut self, path: &Path) -> Result<(), DocumentError> {
        let content = self.to_file_text();
        write_atomic(path, &content)?;
        self.path = Some(path.to_owned());
        self.dirty = false;
        self.coalesce = false;
        Ok(())
    }
}

/// Write via a sibling temporary file and rename, so an interrupted write
/// cannot truncate the user's existing file.
fn write_atomic(path: &Path, content: &str) -> Result<(), DocumentError> {
    // Saving through a symlink updates the target and keeps the link; renaming
    // over the link path would silently replace it with a regular file.
    let write_path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    };
    if write_path.file_name().is_none() {
        return Err(DocumentError::InvalidPath(path.to_owned()));
    }
    let parent = write_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = write_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let existing_permissions = fs::metadata(&write_path)
        .ok()
        .map(|metadata| metadata.permissions());
    let pid = std::process::id();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);

    let result = (|| -> io::Result<()> {
        // A crashed process can leave a temp file with the same PID behind, so
        // retry with fresh names on AlreadyExists instead of failing the save.
        let mut created = None;
        for attempt in 0..16u32 {
            let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(
                ".{file_name}.snow-{pid}-{stamp}-{sequence}-{attempt}.tmp"
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    created = Some((candidate, file));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        let Some((temp_path, mut file)) = created else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a temporary save file",
            ));
        };
        let write_result = (|| -> io::Result<()> {
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        if let Some(permissions) = existing_permissions
            && let Err(error) = fs::set_permissions(&temp_path, permissions)
        {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        if let Err(error) = fs::rename(&temp_path, &write_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        Ok(())
    })();

    result.map_err(|source| DocumentError::Io {
        action: "write file",
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Motion, Position};
    use std::io::ErrorKind;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    /// The DSH sandbox denies directory creation in the user temp folder, so
    /// test scratch space lives inside the workspace's `target` directory.
    fn test_dir() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        tempfile::tempdir_in(base).unwrap()
    }

    #[test]
    fn save_and_reload_round_trip_crlf_and_bom() {
        let dir = test_dir();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "\u{feff}one\r\ntwo\r\n").unwrap();

        let mut doc = Document::from_path(&path).unwrap();
        assert_eq!(doc.text(), "one\ntwo\n");
        assert_eq!(doc.line_ending(), LineEnding::Crlf);
        assert_eq!(doc.line_count(), 3);
        assert!(!doc.is_dirty());

        doc.set_cursor(Position::new(1, 3), false);
        doc.insert_text("!");
        assert!(doc.is_dirty());
        doc.save().unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}one\r\ntwo!\r\n"
        );

        let reloaded = Document::from_path(&path).unwrap();
        assert_eq!(reloaded.text(), "one\ntwo!\n");
        assert_eq!(reloaded.line_ending(), LineEnding::Crlf);
    }

    #[test]
    fn save_as_adopts_path_and_failure_keeps_old_state() {
        let dir = test_dir();
        let path = dir.path().join("new.txt");
        let mut doc = document("hello");
        doc.insert_text("!");
        doc.save_as(&path).unwrap();
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(!doc.is_dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "!hello");
        assert!(doc.save().is_ok());

        let missing_parent = dir.path().join("missing").join("file.txt");
        doc.insert_text("?");
        let error = doc.save_as(&missing_parent).unwrap_err();
        assert!(matches!(error, DocumentError::Io { .. }));
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(doc.is_dirty());
    }

    #[test]
    fn save_untitled_without_path_is_an_error() {
        let mut doc = document("hello");
        assert!(matches!(doc.save(), Err(DocumentError::NoPath)));
    }

    #[test]
    fn loading_rejects_binary_and_invalid_utf8() {
        let dir = test_dir();
        let binary = dir.path().join("binary.dat");
        fs::write(&binary, b"abc\0def").unwrap();
        assert!(matches!(
            Document::from_path(&binary),
            Err(DocumentError::Binary { .. })
        ));

        let invalid = dir.path().join("invalid.txt");
        fs::write(&invalid, [0xff, 0xfe, 0xfd]).unwrap();
        let error = Document::from_path(&invalid).unwrap_err();
        assert!(matches!(error, DocumentError::NotUtf8 { .. }));
        assert!(error.to_string().contains("valid UTF-8"));

        let missing = dir.path().join("nope.txt");
        let error = Document::from_path(&missing).unwrap_err();
        assert!(matches!(error, DocumentError::Io { .. }));
        if let DocumentError::Io { source, .. } = error {
            assert_eq!(source.kind(), ErrorKind::NotFound);
        }
    }

    #[test]
    fn loading_refuses_files_above_the_size_limit() {
        let dir = test_dir();
        let huge = dir.path().join("huge.log");
        let file = fs::File::create(&huge).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        let error = Document::from_path(&huge).unwrap_err();
        assert!(matches!(error, DocumentError::TooLarge { .. }));
        assert!(error.to_string().contains("editing limit"));
    }

    #[test]
    fn line_ending_switch_marks_dirty_and_changes_saved_bytes() {
        let dir = test_dir();
        let path = dir.path().join("lf.txt");
        fs::write(&path, "a\nb\n").unwrap();
        let mut doc = Document::from_path(&path).unwrap();
        assert_eq!(doc.line_ending(), LineEnding::Lf);
        doc.set_line_ending(LineEnding::Crlf);
        assert!(doc.is_dirty());
        assert_eq!(doc.to_file_text(), "a\r\nb\r\n");
        doc.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\r\nb\r\n");
    }

    #[test]
    fn version_increments_on_edits_undo_and_redo_but_not_motion_or_save() {
        let dir = test_dir();
        let mut doc = document("abc");
        let initial = doc.version();
        doc.set_cursor(Position::new(0, 1), false);
        doc.move_cursor(Motion::Right, false);
        assert_eq!(doc.version(), initial);
        doc.insert_text("x");
        assert_eq!(doc.version(), initial + 1);
        doc.undo();
        assert_eq!(doc.version(), initial + 2);
        doc.redo();
        assert_eq!(doc.version(), initial + 3);
        doc.save_as(&dir.path().join("v.txt")).unwrap();
        assert_eq!(doc.version(), initial + 3);
    }
}

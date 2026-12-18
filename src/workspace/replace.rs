//! Project-wide replacement and the atomic-write strategy that protects user files.
//!
//! [`replace_workspace`] matches and rebuilds each file's complete new contents in
//! memory first (preserving per-line endings, literal/regex capture semantics and a
//! UTF-8 BOM, exactly like search), then hands the bytes to `atomic_replace`.
//!
//! # Why not write in place
//!
//! `fs::write` truncates the original before the new bytes reach disk; a crash, a
//! full disk or a failed write would leave the user's file partially written. The
//! replacement is therefore staged and swapped:
//!
//! 1. The new bytes go to a freshly created temporary file in the target's own
//!    directory (same filesystem, so the swap is a rename, not a copy).
//! 2. The temporary file is flushed and `sync_all`ed, so its contents are on disk
//!    before the original path is touched.
//! 3. The original is replaced by a platform-specific atomic operation:
//!    - Unix: `rename(2)` over the existing path; the original's mode (and, best
//!      effort, ownership) is first copied to the temporary file so the replacement
//!      keeps its permissions.
//!    - Windows: `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`
//!      (see the `windows` submodule for why it is called directly and why
//!      `ReplaceFileW` is not used).
//! 4. Any failure removes the temporary file; the original is never truncated,
//!    partially overwritten or removed by a failed attempt. The failure is reported
//!    per file in [`ReplaceReport::failed`].
//!
//! Before staging, the target must still be a regular file (not a symlink) and must
//! be writable; read-only files are refused just as the previous direct write
//! refused them.
//!
//! # Known trade-offs
//!
//! - Replacing through a new file changes the file's identity (inode on Unix), so
//!   other hard links to the old file keep the old contents.
//! - The target's directory must be writable (to create the temporary file and swap
//!   it in), so a writable file inside a read-only directory — which the old in-place
//!   write could update — is now reported as a failed replacement and left untouched.
//!   Read-only files themselves are still refused before staging.
//! - On Windows the replacement inherits the directory's ACLs/attributes (the
//!   temporary file is created in the same directory); custom per-file DACLs,
//!   hidden/system attributes and creation time are not carried over. `ReplaceFileW`
//!   would preserve them, but its documented failure modes can leave the original
//!   path missing or renamed, whereas a single `MoveFileExW` leaves the original
//!   intact whenever it fails. A target held open by another program without delete
//!   sharing also makes the swap fail safely with a sharing violation.
//! - If both the replacement and the cleanup of the temporary file fail, the
//!   reported error mentions both and a `.snow-replace-*.tmp` file may remain in
//!   the directory; the original is still intact.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use regex::{NoExpand, Regex};

use super::search::{SearchError, SearchOptions, build_matcher, read_searchable_text};
use super::types::WorkspaceIndex;

/// Prefix of the temporary files staged next to a file being replaced.
const TEMP_FILE_PREFIX: &str = ".snow-replace-";
/// Number of distinct temporary names tried before giving up on creating one.
const TEMP_CREATE_ATTEMPTS: u32 = 32;

/// Process-wide sequence number that keeps concurrent replacements within one
/// process from choosing the same temporary file name.
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Summary of a project-wide replacement run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplaceReport {
    /// Files whose content was read and searched.
    pub files_scanned: usize,
    /// Files that were rewritten on disk.
    pub files_changed: Vec<PathBuf>,
    /// Total match occurrences replaced in rewritten files.
    pub replacements: usize,
    /// Files skipped because they have unsaved editor changes.
    pub skipped_unsaved: usize,
    /// Files that could not be written, with their error messages.
    pub failed: Vec<(PathBuf, String)>,
}

/// Replace every match of `query` in `index.files` with `replacement`.
///
/// Matching uses the same per-line, case and regex rules as
/// [`super::search::search_workspace`]. Files listed in `unsaved_paths` are not
/// modified and reported in `skipped_unsaved` when they contain a match. Literal mode
/// treats `replacement` literally (including `$`); regex mode expands `$1`/`${name}`
/// capture references. Line endings are preserved. Files that are unreadable,
/// binary, oversized or not valid UTF-8 are skipped just like in search.
///
/// Each changed file is written through the atomic replacement strategy described in
/// the module docs, so a failed or interrupted write cannot truncate or partially
/// overwrite the original. Failures are collected per file in `failed`.
pub fn replace_workspace(
    index: &WorkspaceIndex,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    unsaved_paths: &[PathBuf],
) -> Result<ReplaceReport, SearchError> {
    let mut report = ReplaceReport::default();
    if query.is_empty() {
        return Ok(report);
    }
    let matcher = build_matcher(query, options)?;
    let unsaved_paths: Vec<PathBuf> = unsaved_paths
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect();
    for path in &index.files {
        // Per-file read problems are skipped, exactly like search.
        let Some(text) = read_searchable_text(path) else {
            continue;
        };
        report.files_scanned += 1;
        let (updated, replacements) =
            replace_in_text(&text, &matcher, replacement, !options.use_regex);
        if replacements == 0 || updated == text {
            continue;
        }
        if unsaved_paths.iter().any(|unsaved| unsaved == path) {
            report.skipped_unsaved += 1;
            continue;
        }
        match atomic_replace(path, updated.as_bytes()) {
            Ok(()) => {
                report.files_changed.push(path.clone());
                report.replacements += replacements;
            }
            Err(error) => report.failed.push((path.clone(), error.to_string())),
        }
    }
    Ok(report)
}

/// Apply replacements line by line, preserving each line's original terminator.
///
/// A trailing line without a newline is handled like any other line, and a file with
/// a UTF-8 BOM keeps it because the BOM is part of the first line.
fn replace_in_text(
    text: &str,
    matcher: &Regex,
    replacement: &str,
    literal: bool,
) -> (String, usize) {
    let mut output = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut rest = text;
    while let Some(newline) = rest.find('\n') {
        let segment = &rest[..=newline];
        let (line, ending) = if let Some(stripped) = segment.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else {
            (&segment[..segment.len() - 1], "\n")
        };
        let (replaced, replaced_count) = replace_line(line, matcher, replacement, literal);
        output.push_str(&replaced);
        output.push_str(ending);
        count += replaced_count;
        rest = &rest[newline + 1..];
    }
    if !rest.is_empty() {
        let (replaced, replaced_count) = replace_line(rest, matcher, replacement, literal);
        output.push_str(&replaced);
        count += replaced_count;
    }
    (output, count)
}

fn replace_line(line: &str, matcher: &Regex, replacement: &str, literal: bool) -> (String, usize) {
    let count = matcher.find_iter(line).count();
    if count == 0 {
        return (line.to_owned(), 0);
    }
    let replaced = if literal {
        matcher
            .replace_all(line, NoExpand(replacement))
            .into_owned()
    } else {
        matcher.replace_all(line, replacement).into_owned()
    };
    (replaced, count)
}

// ---------------------------------------------------------------------------
// Atomic replacement
// ---------------------------------------------------------------------------

/// Atomically replace the contents of the regular file at `path` with `contents`.
///
/// The new bytes are staged in a temporary file next to `path`, flushed and synced,
/// and then swapped in with a platform-atomic replace. On any error the temporary
/// file is removed and `path` keeps its original contents. Returns an `io::Error`
/// describing the failed step; callers report it per file.
fn atomic_replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = parent_directory(path)?;
    let original = inspect_target(path)?;

    let (temp_path, mut temp_file) = create_temp_file(parent)?;

    // Stage the content, then close our handle before swapping: Windows'
    // replace-existing rename needs exclusive access to the temporary file, and
    // closing first keeps the cleanup path uniform on both platforms.
    let staged = write_staged_contents(&mut temp_file, &temp_path, &original, contents);
    drop(temp_file);

    let result = staged.and_then(|()| replace_file(&temp_path, path));
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            // The original is untouched; only the staged temporary file can be
            // removed. If cleanup also fails, report both problems rather than
            // hiding either one.
            match fs::remove_file(&temp_path) {
                Ok(()) => Err(error),
                Err(cleanup) => Err(io::Error::new(
                    error.kind(),
                    format!(
                        "{error}; additionally failed to remove temporary file `{}`: {cleanup}",
                        temp_path.display()
                    ),
                )),
            }
        }
    }
}

/// Parent directory that will hold the temporary file; the path must not be a bare
/// file name, because a temporary file created in the current directory could land
/// on a different filesystem than the target.
fn parent_directory(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{}` has no parent directory", path.display()),
            )
        })
}

/// Check that `path` can be replaced and return its metadata.
///
/// The target must still be a regular file: index entries are never symlinks, but a
/// file could have been swapped for one between the scan and the write, and replacing
/// a symlink would replace the link itself rather than write through it. The
/// write-access probe opens the original without truncating, so read-only files (and
/// ACL-denied files) are refused and left untouched before any temporary file is
/// created, matching the permissions that the previous direct write required.
fn inspect_target(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "`{}` is a symbolic link; refusing to replace it",
                path.display()
            ),
        ));
    }
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    // Opening for write without `.truncate(true)` performs the access check only.
    drop(fs::OpenOptions::new().write(true).open(path)?);
    Ok(metadata)
}

/// Create a new uniquely named temporary file in `parent`.
///
/// `create_new` guarantees we never clobber an existing file; the process id and a
/// process-wide counter make collisions with concurrent replacements (or a stale file
/// left by an earlier crash) unlikely, and collisions are retried with a fresh name.
fn create_temp_file(parent: &Path) -> io::Result<(PathBuf, fs::File)> {
    for _ in 0..TEMP_CREATE_ATTEMPTS {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{TEMP_FILE_PREFIX}{}-{id}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // On Unix, start the temporary file owner-only so new contents are not
        // briefly readable by others when the original was private; the original's
        // mode is copied over after the write succeeds.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary replacement file",
    ))
}

/// Write, flush and sync the staged contents, copying the original's permissions
/// before the final sync so the mode change is covered by the sync too.
fn write_staged_contents(
    temp_file: &mut fs::File,
    temp_path: &Path,
    original: &fs::Metadata,
    contents: &[u8],
) -> io::Result<()> {
    temp_file.write_all(contents)?;
    temp_file.flush()?;
    copy_original_metadata(temp_path, original)?;
    temp_file.sync_all()
}

/// Copy the metadata that the platform's replace operation does not carry over.
#[cfg(unix)]
fn copy_original_metadata(temp_path: &Path, original: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, chown};

    // Ownership is best effort: `rename` keeps the temporary file's inode, so a file
    // owned by another user would otherwise change owner. A normal user cannot give
    // the file away, and the common case (the file is already ours) is a no-op; a
    // failed `chown` must not abort an otherwise safe replacement.
    let _ = chown(temp_path, Some(original.uid()), Some(original.gid()));

    // `rename` replaces the directory entry, not the inode, so the original mode
    // must be copied explicitly; otherwise the replacement would silently take the
    // temporary file's creation mode.
    fs::set_permissions(temp_path, original.permissions())
}

#[cfg(not(unix))]
fn copy_original_metadata(_temp_path: &Path, _original: &fs::Metadata) -> io::Result<()> {
    // Windows: `MoveFileExW` swaps the directory entry, and the temporary file was
    // created in the target's directory so it inherited that directory's DACL. Custom
    // per-file ACLs and attributes are not copied (documented in the module docs).
    Ok(())
}

/// Swap the staged temporary file into place over the existing target.
#[cfg(not(windows))]
fn replace_file(temp_path: &Path, target: &Path) -> io::Result<()> {
    // POSIX `rename(2)` atomically replaces an existing destination; the temporary
    // file lives in the target's directory, so both paths are on the same filesystem.
    fs::rename(temp_path, target)?;

    // Durability hint: ask the filesystem to persist the rename so a crash right
    // after we report success cannot lose the swap. A directory sync is not supported
    // by every filesystem; failure here does not undo the successful replacement, so
    // it is not reported as a failed replace.
    if let Some(parent) = target.parent()
        && let Ok(directory) = fs::File::open(parent)
    {
        let _ = directory.sync_all();
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file(temp_path: &Path, target: &Path) -> io::Result<()> {
    windows::replace_existing(temp_path, target)
}

/// Windows-specific atomic replace-over-existing support.
///
/// `windows-sys` does not enable `Win32_Storage_FileSystem` in this crate and
/// `Cargo.toml` is fixed, so the single kernel32 entry point needed is declared here.
/// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` is the Win32 replace-existing rename
/// that `std::fs::rename` also maps to on Windows; it is called directly here so the
/// replace-over-existing contract, the `MOVEFILE_WRITE_THROUGH` durability flag and
/// the failure handling are explicit and covered by this module's tests.
/// `ReplaceFileW` was considered because it preserves custom DACLs/attributes, but
/// its documented failure modes can leave the replaced file renamed or missing; a
/// single move leaves the original intact whenever it fails.
#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    /// Replace an existing destination file instead of failing when it exists.
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    /// Do not return until the move is committed to disk.
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(
            existing_file_name: *const u16,
            new_file_name: *const u16,
            flags: u32,
        ) -> i32;
    }

    /// Move `temp_path` over the existing `target`, replacing it atomically.
    pub(super) fn replace_existing(temp_path: &Path, target: &Path) -> io::Result<()> {
        let source = wide_path(temp_path)?;
        let destination = wide_path(target)?;
        // SAFETY: both pointers reference live, NUL-terminated UTF-16 buffers for the
        // duration of the call; `MoveFileExW` only reads them.
        let moved = unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Encode `path` as a NUL-terminated UTF-16 string for the Win32 API.
    fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{}` contains a NUL character", path.display()),
            ));
        }
        wide.push(0);
        Ok(wide)
    }
}

#[cfg(test)]
mod tests;

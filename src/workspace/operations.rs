//! Safe workspace filesystem operations: path validation, create, rename and delete.
//!
//! Every mutating operation resolves the workspace root to its canonical form and
//! re-resolves the target's parent directory before touching disk, so neither `..`
//! components nor symlinks/junctions can move an operation outside the workspace.
//! Symlinks and junctions are handled as links: they are removed or renamed as links
//! and never followed when that would escape the workspace.
//!
//! File-content rewrites are deliberately not done here; they go through the
//! atomic-write strategy in `replace.rs`. The root canonicalization and lexical join
//! helpers are `pub(super)` so `index.rs` validates the workspace root in exactly the
//! same way.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::types::WorkspaceError;

// ---------------------------------------------------------------------------
// Safe path handling
// ---------------------------------------------------------------------------

/// Validate and join a workspace-relative path.
///
/// Rejects empty paths, absolute paths, any `ParentDir`/`RootDir`/`Prefix`
/// component (including Windows drive and UNC prefixes), and NUL characters.
/// `CurDir` components are accepted and dropped, so `./a/./b` becomes `<root>/a/b`
/// and `.` resolves to `root` itself. The result is purely lexical: no filesystem
/// access happens here, and because only normal components can be appended to `root`
/// the joined path is always lexically inside it.
pub fn safe_join(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    if relative.as_os_str().is_empty() {
        return Err(WorkspaceError::InvalidPath {
            path: relative.to_path_buf(),
            reason: "path is empty".to_string(),
        });
    }
    let mut cleaned = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                if contains_nul(part) {
                    return Err(WorkspaceError::InvalidPath {
                        path: relative.to_path_buf(),
                        reason: "path contains a NUL character".to_string(),
                    });
                }
                cleaned.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: "`..` components are not allowed".to_string(),
                });
            }
            Component::RootDir => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: "absolute paths are not allowed".to_string(),
                });
            }
            Component::Prefix(prefix) => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: format!(
                        "paths with a drive or prefix (`{}`) are not allowed",
                        prefix.as_os_str().to_string_lossy()
                    ),
                });
            }
        }
    }
    let joined = if cleaned.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(&cleaned)
    };
    if !joined.starts_with(root) {
        return Err(WorkspaceError::OutsideWorkspace(joined));
    }
    Ok(joined)
}

/// Does this OS string contain a NUL character?
fn contains_nul(text: &OsStr) -> bool {
    text.as_encoded_bytes().contains(&0)
}

/// Resolve `root` to its canonical absolute form.
///
/// Shared by scanning and by every mutating operation so both agree on the workspace
/// root (and therefore on what "inside the workspace" means).
pub(super) fn canonicalize_root(root: &Path) -> Result<PathBuf, WorkspaceError> {
    match fs::canonicalize(root) {
        Ok(path) => Ok(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Err(WorkspaceError::NotFound(root.to_path_buf()))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "canonicalize",
            path: root.to_path_buf(),
            source,
        }),
    }
}

/// Canonicalize the root and join `relative` onto it, refusing the root itself.
///
/// Returns `(canonical_root, joined)` where `joined` is lexically inside the root and
/// strictly below it. Rejects traversal and the root with [`WorkspaceError::ProtectedRoot`].
fn resolve_workspace_target(
    root: &Path,
    relative: &Path,
) -> Result<(PathBuf, PathBuf), WorkspaceError> {
    let canonical_root = canonicalize_root(root)?;
    let joined = safe_join(&canonical_root, relative)?;
    if joined == canonical_root {
        return Err(WorkspaceError::ProtectedRoot(root.to_path_buf()));
    }
    Ok((canonical_root, joined))
}

/// Validate the parent directory of `joined` and resolve symlinks in it.
///
/// The parent must exist and be a directory; its canonical form must still lie
/// inside `canonical_root` (this is what stops `create_file(root, "link/out.txt")`
/// from writing through a directory symlink or junction that points elsewhere).
/// Returns the canonical parent and the final entry name.
fn resolve_parent(
    canonical_root: &Path,
    joined: &Path,
) -> Result<(PathBuf, OsString), WorkspaceError> {
    let (Some(parent), Some(name)) = (joined.parent(), joined.file_name()) else {
        return Err(WorkspaceError::InvalidPath {
            path: joined.to_path_buf(),
            reason: "path has no parent directory".to_string(),
        });
    };
    match fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(WorkspaceError::NotADirectory(parent.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(WorkspaceError::NotFound(parent.to_path_buf()));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect parent directory",
                path: parent.to_path_buf(),
                source,
            });
        }
    }
    let canonical_parent = fs::canonicalize(parent).map_err(|source| WorkspaceError::Io {
        action: "canonicalize parent directory",
        path: parent.to_path_buf(),
        source,
    })?;
    if !canonical_parent.starts_with(canonical_root) {
        return Err(WorkspaceError::OutsideWorkspace(joined.to_path_buf()));
    }
    Ok((canonical_parent, name.to_os_string()))
}

/// Fail with [`WorkspaceError::AlreadyExists`] when anything (including a dangling
/// symlink) is present at `target`.
fn ensure_absent(target: &Path) -> Result<(), WorkspaceError> {
    match fs::symlink_metadata(target) {
        Ok(_) => Err(WorkspaceError::AlreadyExists(target.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::Io {
            action: "inspect",
            path: target.to_path_buf(),
            source,
        }),
    }
}

/// Validate a replacement name for [`rename_path`]: a single normal path component.
fn validate_new_name(new_name: &str) -> Result<&OsStr, WorkspaceError> {
    let invalid = |reason: &str| WorkspaceError::InvalidPath {
        path: PathBuf::from(new_name),
        reason: reason.to_string(),
    };
    if new_name.is_empty() {
        return Err(invalid("new name is empty"));
    }
    if new_name.contains(['/', '\\']) {
        return Err(invalid("new name must not contain path separators"));
    }
    if new_name.contains('\0') {
        return Err(invalid("new name must not contain a NUL character"));
    }
    let candidate = Path::new(new_name);
    let mut components = candidate.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == candidate.as_os_str() => Ok(part),
        (Some(Component::Prefix(_)), _) => {
            Err(invalid("new name must not contain a drive or root prefix"))
        }
        (Some(Component::RootDir), _) => Err(invalid("new name must not be an absolute path")),
        (Some(Component::ParentDir), _) => Err(invalid("new name must not be `..`")),
        (Some(Component::CurDir), _) => Err(invalid("new name must not be `.`")),
        _ => Err(invalid("new name must be a single normal file name")),
    }
}

// ---------------------------------------------------------------------------
// Create, rename and delete
// ---------------------------------------------------------------------------

/// Create a new empty file inside the workspace.
///
/// `relative` must name a new entry (its parent directory must already exist);
/// `.`-style paths that resolve to the workspace root are refused with
/// [`WorkspaceError::ProtectedRoot`]. The destination must not exist
/// ([`WorkspaceError::AlreadyExists`]), including dangling symlinks. Returns the
/// absolute path of the new file.
pub fn create_file(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, name) = resolve_parent(&canonical_root, &joined)?;
    let target = parent.join(name);
    ensure_absent(&target)?;
    match fs::File::create_new(&target) {
        Ok(_file) => Ok(target),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            Err(WorkspaceError::AlreadyExists(target))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "create file",
            path: target,
            source,
        }),
    }
}

/// Create a single new directory inside the workspace.
///
/// The parent directory must already exist; missing intermediate directories are not
/// created. Errors with [`WorkspaceError::AlreadyExists`] when anything already
/// exists at the destination and with [`WorkspaceError::ProtectedRoot`] when the
/// path resolves to the workspace root. Returns the absolute path of the new directory.
pub fn create_dir(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, name) = resolve_parent(&canonical_root, &joined)?;
    let target = parent.join(name);
    ensure_absent(&target)?;
    match fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            Err(WorkspaceError::AlreadyExists(target))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "create directory",
            path: target,
            source,
        }),
    }
}

/// Rename an existing workspace entry to `new_name` in the same directory.
///
/// `new_name` must be a single normal file name: path separators, `.`, `..`, drive
/// prefixes and NUL characters are rejected with [`WorkspaceError::InvalidPath`].
/// Renaming to the identical current name is a no-op that returns the current path;
/// any other name that already exists at the destination fails with
/// [`WorkspaceError::AlreadyExists`] (this includes case-only renames on
/// case-insensitive filesystems). Symlinks are renamed as links, leaving their
/// targets untouched. Returns the new absolute path.
pub fn rename_path(
    root: &Path,
    relative: &Path,
    new_name: &str,
) -> Result<PathBuf, WorkspaceError> {
    let new_component = validate_new_name(new_name)?;
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, current_name) = resolve_parent(&canonical_root, &joined)?;
    let current = parent.join(&current_name);
    match fs::symlink_metadata(&current) {
        Ok(_) => {}
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect",
                path: current,
                source,
            });
        }
    }
    if current_name.as_os_str() == new_component {
        return Ok(current);
    }
    let destination = parent.join(new_component);
    ensure_absent(&destination)?;
    match fs::rename(&current, &destination) {
        Ok(()) => Ok(destination),
        Err(source) => Err(WorkspaceError::Io {
            action: "rename",
            path: current,
            source,
        }),
    }
}

/// Delete a workspace file, symlink or directory tree.
///
/// Refuses the workspace root itself ([`WorkspaceError::ProtectedRoot`]), rejects
/// lexical traversal ([`WorkspaceError::InvalidPath`]) and refuses anything whose
/// parent directory resolves outside the workspace, including through symlinks or
/// junctions ([`WorkspaceError::OutsideWorkspace`]). Deleting a symlink or junction
/// removes only the link, never its target. Missing targets are reported as
/// [`WorkspaceError::NotFound`]. Real directory trees are removed recursively;
/// links encountered inside such a tree are unlinked without following them.
pub fn delete_path(root: &Path, relative: &Path) -> Result<(), WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (Some(parent), Some(name)) = (joined.parent(), joined.file_name()) else {
        return Err(WorkspaceError::InvalidPath {
            path: joined,
            reason: "path has no parent directory".to_string(),
        });
    };
    // Resolve the parent through symlinks first; this is what keeps a deletion from
    // escaping the workspace via a linked directory.
    let canonical_parent = match fs::canonicalize(parent) {
        Ok(path) => path,
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "canonicalize parent directory",
                path: parent.to_path_buf(),
                source,
            });
        }
    };
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(WorkspaceError::OutsideWorkspace(joined));
    }
    // A file in the middle of the relative path means the target cannot exist.
    match fs::metadata(&canonical_parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(WorkspaceError::NotFound(joined)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect parent directory",
                path: canonical_parent,
                source,
            });
        }
    }
    let target = canonical_parent.join(name);
    // `symlink_metadata` does not follow links, so a symlink is detected as a link.
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect",
                path: target,
                source,
            });
        }
    };
    let file_type = metadata.file_type();
    let result = if file_type.is_symlink() {
        // Symlinks and junctions (which Rust also reports as symlinks) are removed
        // as links; their targets are never touched.
        remove_symlink(&target)
    } else if file_type.is_dir() {
        fs::remove_dir_all(&target)
    } else {
        fs::remove_file(&target)
    };
    result.map_err(|source| WorkspaceError::Io {
        action: "delete",
        path: target,
        source,
    })
}

/// Remove a symlink or junction itself, leaving the target alone.
///
/// File symlinks are removed with `remove_file`. Directory symlinks and junctions
/// are removed with `remove_dir`, which deletes the reparse point without touching
/// the directory it points at.
fn remove_symlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(file_error) => match fs::remove_dir(path) {
            Ok(()) => Ok(()),
            Err(_) => Err(file_error),
        },
    }
}

#[cfg(test)]
mod tests;

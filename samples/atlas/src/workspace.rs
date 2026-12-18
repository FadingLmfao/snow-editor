//! One-pass workspace index.
//!
//! The index deliberately keeps only what the UI needs: sorted children for
//! the tree, a flat list for quick open, and canonical paths for every entry.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Directory names that never make sense to index.
const IGNORED: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
];

const MAX_FILES: usize = 50_000;
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
pub enum Error {
    Read { path: PathBuf, source: std::io::Error },
    NotADirectory(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Default)]
pub struct Index {
    pub root: PathBuf,
    pub children: BTreeMap<PathBuf, Vec<Entry>>,
    pub files: Vec<PathBuf>,
    pub truncated: bool,
}

impl Index {
    /// Walk the tree iteratively so deeply nested folders cannot overflow the
    /// stack. Unreadable subdirectories are skipped; the root must be readable.
    pub fn build(root: &Path) -> Result<Self, Error> {
        let root = fs::canonicalize(root).map_err(|source| Error::Read {
            path: root.to_path_buf(),
            source,
        })?;
        if !root.is_dir() {
            return Err(Error::NotADirectory(root));
        }

        let mut index = Index {
            root: root.clone(),
            ..Index::default()
        };
        let mut stack = vec![(root, 0usize)];

        while let Some((directory, depth)) = stack.pop() {
            let mut entries = Vec::new();
            let reader = match fs::read_dir(&directory) {
                Ok(reader) => reader,
                Err(_) if depth == 0 => {
                    let source = fs::read_dir(&directory).unwrap_err();
                    return Err(Error::Read {
                        path: directory,
                        source,
                    });
                }
                Err(_) => continue,
            };

            for entry in reader.flatten() {
                let file_type = match entry.file_type() {
                    Ok(file_type) if !file_type.is_symlink() => file_type,
                    _ => continue,
                };
                if file_type.is_dir() && IGNORED.contains(&entry.file_name().to_string_lossy().as_ref()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                entries.push(Entry {
                    path: entry.path(),
                    name,
                    is_dir: file_type.is_dir(),
                });
            }

            entries.sort_by(|left, right| {
                right
                    .is_dir
                    .cmp(&left.is_dir)
                    .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            });

            for entry in &entries {
                if entry.is_dir {
                    if depth + 1 < MAX_DEPTH {
                        stack.push((entry.path.clone(), depth + 1));
                    } else {
                        index.truncated = true;
                    }
                } else if index.files.len() < MAX_FILES {
                    index.files.push(entry.path.clone());
                } else {
                    index.truncated = true;
                }
            }
            index.children.insert(directory, entries);
        }

        index.files.sort();
        Ok(index)
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn children(&self, directory: &Path) -> &[Entry] {
        self.children
            .get(directory)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Forward-slash path relative to the index root.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

/// Number of leading path components shared by both paths.
pub fn shared_prefix(left: &Path, right: &Path) -> usize {
    left.components()
        .zip(right.components())
        .take_while(|(a, b)| a == b)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_uses_forward_slashes() {
        let index = Index {
            root: PathBuf::from("C:\\work\\atlas"),
            ..Index::default()
        };
        let path = PathBuf::from("C:\\work\\atlas\\src\\main.rs");
        assert_eq!(index.relative(&path), "src/main.rs");
    }

    #[test]
    fn shared_prefix_counts_common_ancestors() {
        let left = Path::new("/work/atlas/src/main.rs");
        let right = Path::new("/work/atlas/docs/design.md");
        assert_eq!(shared_prefix(left, right), 4);
    }
}

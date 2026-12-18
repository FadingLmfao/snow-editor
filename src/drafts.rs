//! Crash-recovery snapshots for unsaved Untitled buffers.
//!
//! Drafts are stored as one small JSON document in the per-user config
//! directory (`drafts.json`). The file is rewritten atomically and removed when
//! no drafts remain, so recovered Untitled tabs disappear once saved or
//! discarded.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_DRAFTS: usize = 16;
pub const MAX_DRAFT_CONTENT_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub title: String,
    pub content: String,
    pub cursor_line: usize,
    pub cursor_column: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct DraftFile {
    drafts: Vec<Draft>,
}

/// Path of `drafts.json` next to `settings.json`.
pub fn drafts_path() -> Option<PathBuf> {
    crate::config::config_path()
        .and_then(|path| path.parent().map(|parent| parent.join("drafts.json")))
}

/// Load drafts, returning an empty list for missing, corrupt or oversized
/// files so a bad recovery file never blocks startup.
pub fn load() -> Vec<Draft> {
    drafts_path()
        .map(|path| load_from(&path))
        .unwrap_or_default()
}

pub fn save(drafts: &[Draft]) -> Result<(), String> {
    let Some(path) = drafts_path() else {
        return Ok(());
    };
    save_to(&path, drafts)
}

pub fn clear() -> Result<(), String> {
    match drafts_path() {
        Some(path) => clear_at(&path),
        None => Ok(()),
    }
}

pub fn load_from(path: &Path) -> Vec<Draft> {
    let Ok(metadata) = fs::metadata(path) else {
        return Vec::new();
    };
    if metadata.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(file) = serde_json::from_slice::<DraftFile>(&bytes) else {
        return Vec::new();
    };
    sanitize_drafts(file.drafts)
}

pub fn save_to(path: &Path, drafts: &[Draft]) -> Result<(), String> {
    let sanitized = sanitize_drafts(drafts.to_vec());
    if sanitized.is_empty() {
        return clear_at(path);
    }
    let file = DraftFile { drafts: sanitized };
    let json = serde_json::to_vec_pretty(&file)
        .map_err(|error| format!("could not encode drafts: {error}"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create drafts folder: {error}"))?;
    }
    let temp = path.with_file_name(format!(".drafts-{}.tmp", std::process::id()));
    fs::write(&temp, &json).map_err(|error| format!("could not write drafts: {error}"))?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(format!("could not save drafts: {error}"))
        }
    }
}

pub fn clear_at(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("could not remove drafts: {error}")),
    }
}

fn sanitize_drafts(drafts: Vec<Draft>) -> Vec<Draft> {
    let mut result = Vec::new();
    for mut draft in drafts {
        let title = draft.title.trim();
        draft.title = if title.is_empty() {
            "Untitled".to_owned()
        } else {
            title.chars().take(80).collect()
        };
        if draft.content.is_empty() || draft.content.len() > MAX_DRAFT_CONTENT_BYTES {
            continue;
        }
        result.push(draft);
        if result.len() >= MAX_DRAFTS {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!(
            "drafts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn draft(title: &str, content: &str) -> Draft {
        Draft {
            title: title.to_owned(),
            content: content.to_owned(),
            cursor_line: 1,
            cursor_column: 4,
        }
    }

    #[test]
    fn round_trip_preserves_titles_content_and_cursor() {
        let dir = scratch_dir();
        let path = dir.join("nested").join("drafts.json");
        let drafts = vec![
            draft("Untitled-1", "hello\nwörld\n"),
            draft("  My notes  ", "second"),
        ];
        save_to(&path, &drafts).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].title, "Untitled-1");
        assert_eq!(loaded[0].content, "hello\nwörld\n");
        assert_eq!((loaded[0].cursor_line, loaded[0].cursor_column), (1, 4));
        assert_eq!(loaded[1].title, "My notes");

        // Replacing an existing file works and clearing removes it.
        save_to(&path, &[draft("Only", "one")]).unwrap();
        assert_eq!(load_from(&path).len(), 1);
        clear_at(&path).unwrap();
        assert!(load_from(&path).is_empty());
        assert!(!path.exists());
        clear_at(&path).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_missing_and_oversized_drafts_are_ignored() {
        let dir = scratch_dir();
        let path = dir.join("drafts.json");
        assert!(load_from(&path).is_empty());
        fs::write(&path, "{ not json").unwrap();
        assert!(load_from(&path).is_empty());
        fs::write(
            &path,
            r#"{"drafts":[{"title":"","content":"keep me"},{"title":"empty","content":""}]}"#,
        )
        .unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].title, "Untitled");
        assert_eq!(loaded[0].content, "keep me");
        fs::write(&path, vec![b'x'; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert!(load_from(&path).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_caps_count_and_skips_oversized_content() {
        let mut drafts: Vec<Draft> = (0..20).map(|i| draft(&format!("d{i}"), "x")).collect();
        drafts.push(draft("big", &"x".repeat(MAX_DRAFT_CONTENT_BYTES + 1)));
        let result = sanitize_drafts(drafts);
        assert_eq!(result.len(), MAX_DRAFTS);
        assert!(result.iter().all(|draft| draft.title != "big"));
    }

    #[test]
    fn recovered_document_is_dirty_untitled_and_can_be_saved() {
        use crate::editor::Document;
        let dir = scratch_dir();
        let target = dir.join("saved.txt");
        let mut doc = Document::from_recovered_text("recovered text\n");
        assert!(doc.is_dirty());
        assert!(doc.path().is_none());
        assert_eq!(doc.text(), "recovered text\n");
        doc.save_as(&target).unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(fs::read_to_string(&target).unwrap(), "recovered text\n");
        let _ = fs::remove_dir_all(&dir);
    }
}

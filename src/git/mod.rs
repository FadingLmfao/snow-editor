//! Lightweight Git status integration.
//!
//! SnowEditor reads `git status --porcelain=v1 -b` in a background worker; no
//! libgit2 or network access is involved. The parser is pure and unit-tested,
//! and a real `git init` integration test is skipped automatically when Git is
//! not installed.

pub mod diff;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitEntry {
    /// Absolute path when the file exists (canonicalized), otherwise the
    /// repository-relative join. Used to match entries against the file tree.
    pub path: PathBuf,
    /// Path shown in the Git panel: relative to the open workspace when inside
    /// it, otherwise relative to the repository root.
    pub display: String,
    /// Repository-relative path, used for tooltips.
    pub relative: String,
    /// One-letter badge: `M` modified, `A` added, `D` deleted, `R` renamed,
    /// `C` copied, `U` untracked, `!` conflict.
    pub status: char,
    /// Whether the index has changes for this path.
    pub staged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStatus {
    pub repo_root: PathBuf,
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub entries: Vec<GitEntry>,
}

impl GitStatus {
    /// Look up the badge for an absolute path (already canonicalized paths
    /// from the workspace index match directly).
    pub fn badge_for(&self, path: &Path) -> Option<char> {
        self.entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.status)
    }
}

pub fn status_label(status: char) -> &'static str {
    match status {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'U' => "untracked",
        '!' => "conflicted",
        _ => "changed",
    }
}

/// Query Git for the repository containing `workspace_root`.
pub fn read_status(workspace_root: &Path) -> Result<GitStatus, String> {
    let workspace_root =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let top = git_output(&["rev-parse", "--show-toplevel"], &workspace_root)?;
    let top = top.trim();
    if top.is_empty() {
        return Err("Not a Git repository.".to_owned());
    }
    let top_path = PathBuf::from(top);
    let repo_root = std::fs::canonicalize(&top_path).unwrap_or(top_path);
    let output = git_output(
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-b",
            "--untracked-files=all",
        ],
        &repo_root,
    )?;
    Ok(parse_status(&output, &repo_root, &workspace_root))
}

fn git_output(args: &[&str], cwd: &Path) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "Git is not installed or not on PATH.".to_owned()
        } else {
            format!("Could not run git: {error}")
        }
    })?;
    if !output.status.success() {
        if args.first() == Some(&"rev-parse") {
            return Err("Not a Git repository.".to_owned());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("git exited with {}", output.status)
        };
        return Err(format!("git status failed: {detail}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_git_owned(args: &[String], cwd: &Path, context: &str) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "Git is not installed or not on PATH.".to_owned()
        } else {
            format!("Could not run git: {error}")
        }
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("git exited with {}", output.status)
    };
    Err(format!("{context}: {detail}"))
}

fn has_head_commit(repo_root: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .current_dir(repo_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Stage the given repository-relative paths, including deletions and new
/// files (`git add -A -- <paths>`).
pub fn stage_paths(repo_root: &Path, relative_paths: &[String]) -> Result<(), String> {
    if relative_paths.is_empty() {
        return Ok(());
    }
    let mut args: Vec<String> = vec!["add".to_owned(), "-A".to_owned(), "--".to_owned()];
    args.extend(relative_paths.iter().cloned());
    run_git_owned(&args, repo_root, "Could not stage files").map(|_| ())
}

/// Unstage the given repository-relative paths. Uses `git restore --staged`
/// when a HEAD exists and falls back to `git rm --cached` in an unborn repo.
pub fn unstage_paths(repo_root: &Path, relative_paths: &[String]) -> Result<(), String> {
    if relative_paths.is_empty() {
        return Ok(());
    }
    let mut args: Vec<String> = if has_head_commit(repo_root) {
        vec!["restore".to_owned(), "--staged".to_owned(), "--".to_owned()]
    } else {
        vec![
            "rm".to_owned(),
            "--cached".to_owned(),
            "-q".to_owned(),
            "--ignore-unmatch".to_owned(),
            "--".to_owned(),
        ]
    };
    args.extend(relative_paths.iter().cloned());
    run_git_owned(&args, repo_root, "Could not unstage files").map(|_| ())
}

/// Create a commit from the currently staged changes and return git's output.
pub fn commit(repo_root: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Commit message cannot be empty.".to_owned());
    }
    let args = vec!["commit".to_owned(), "-m".to_owned(), message.to_owned()];
    let output = run_git_owned(&args, repo_root, "Commit failed")?;
    Ok(output.trim().to_owned())
}

/// Read a unified diff for a repository-relative path.
///
/// Unstaged changes are shown first, falling back to staged changes. An
/// untracked text file is rendered as a synthetic new-file diff; an empty file
/// or a file with no changes returns an empty string.
pub fn diff_for_path(repo_root: &Path, relative: &str) -> Result<String, String> {
    let worktree_args = vec![
        "diff".to_owned(),
        "--no-color".to_owned(),
        "--unified=3".to_owned(),
        "--".to_owned(),
        relative.to_owned(),
    ];
    let output = run_git_owned(&worktree_args, repo_root, "Could not get diff")?;
    if !output.trim().is_empty() {
        return Ok(output);
    }
    let cached_args = vec![
        "diff".to_owned(),
        "--cached".to_owned(),
        "--no-color".to_owned(),
        "--unified=3".to_owned(),
        "--".to_owned(),
        relative.to_owned(),
    ];
    let output = run_git_owned(&cached_args, repo_root, "Could not get diff")?;
    if !output.trim().is_empty() {
        return Ok(output);
    }
    // A tracked file with no worktree or staged changes has no diff; only
    // untracked files get a synthetic new-file diff below.
    let tracked_check = vec![
        "ls-files".to_owned(),
        "--error-unmatch".to_owned(),
        "--".to_owned(),
        relative.to_owned(),
    ];
    if run_git_owned(&tracked_check, repo_root, "Could not check index").is_ok() {
        return Ok(String::new());
    }
    let path = repo_root.join(relative);
    let Ok(metadata) = fs::metadata(&path) else {
        return Ok(String::new());
    };
    if !metadata.is_file() {
        return Ok(String::new());
    }
    let bytes = fs::read(&path).map_err(|error| format!("Could not read `{relative}`: {error}"))?;
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let sniff = bytes.len().min(8192);
    if bytes[..sniff].contains(&0) {
        return Ok(format!(
            "diff --git a/{relative} b/{relative}\nnew file mode 100644\nBinary files /dev/null and b/{relative} differ\n"
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let mut diff = format!(
        "diff --git a/{relative} b/{relative}\nnew file mode 100644\n--- /dev/null\n+++ b/{relative}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for line in lines {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    Ok(diff)
}

fn parse_status(output: &str, repo_root: &Path, workspace_root: &Path) -> GitStatus {
    let mut branch = String::from("unknown");
    let mut upstream = None;
    let mut ahead = 0;
    let mut behind = 0;
    let mut entries = Vec::new();
    for line in output.lines() {
        if let Some(header) = line.strip_prefix("## ") {
            let parsed = parse_branch_header(header);
            branch = parsed.0;
            upstream = parsed.1;
            ahead = parsed.2;
            behind = parsed.3;
        } else if let Some(entry) = parse_entry(line, repo_root, workspace_root) {
            entries.push(entry);
        }
    }
    entries.sort_by(|left, right| {
        left.display
            .to_lowercase()
            .cmp(&right.display.to_lowercase())
            .then_with(|| left.display.cmp(&right.display))
    });
    GitStatus {
        repo_root: repo_root.to_path_buf(),
        branch,
        upstream,
        ahead,
        behind,
        entries,
    }
}

fn parse_branch_header(header: &str) -> (String, Option<String>, usize, usize) {
    let header = header.trim();
    let (main, tracking) = if let Some(index) = header.rfind(" [") {
        let tracking = header[index + 2..].trim_end_matches(']').trim();
        (header[..index].trim(), Some(tracking))
    } else {
        (header, None)
    };
    let mut branch = main.to_owned();
    let mut upstream = None;
    if let Some((name, remote)) = main.split_once("...") {
        branch = name.trim().to_owned();
        let remote = remote.trim();
        if !remote.is_empty() && remote != "gone" {
            upstream = Some(remote.to_owned());
        }
    } else if let Some(name) = main.strip_prefix("No commits yet on ") {
        branch = name.trim().to_owned();
    } else if main.starts_with("HEAD (no branch)") {
        branch = "HEAD (detached)".to_owned();
    }
    let mut ahead = 0;
    let mut behind = 0;
    if let Some(tracking) = tracking {
        for part in tracking.split(',') {
            let part = part.trim();
            if let Some(value) = part.strip_prefix("ahead ") {
                ahead = value.trim().parse().unwrap_or(0);
            } else if let Some(value) = part.strip_prefix("behind ") {
                behind = value.trim().parse().unwrap_or(0);
            }
        }
    }
    if branch.is_empty() {
        branch = "unknown".to_owned();
    }
    if tracking == Some("gone") {
        upstream = None;
    }
    (branch, upstream, ahead, behind)
}

fn classify(index: char, worktree: char) -> char {
    if index == '?' && worktree == '?' {
        return 'U';
    }
    if index == 'U' || worktree == 'U' || (index == worktree && matches!(index, 'A' | 'D')) {
        return '!';
    }
    if index == 'D' || worktree == 'D' {
        return 'D';
    }
    if index == 'R' || worktree == 'R' {
        return 'R';
    }
    if index == 'C' || worktree == 'C' {
        return 'C';
    }
    if index == 'A' || worktree == 'A' {
        return 'A';
    }
    'M'
}

fn parse_entry(line: &str, repo_root: &Path, workspace_root: &Path) -> Option<GitEntry> {
    let bytes = line.as_bytes();
    if bytes.len() < 4 || bytes[2] != b' ' {
        return None;
    }
    let index = bytes[0] as char;
    let worktree = bytes[1] as char;
    if index == '!' && worktree == '!' {
        return None;
    }
    let raw = &line[3..];
    let raw_path = if matches!(index, 'R' | 'C') {
        raw.split_once(" -> ").map_or(raw, |(_, new)| new)
    } else {
        raw
    };
    let relative_text = unquote_path(raw_path.trim());
    if relative_text.is_empty() {
        return None;
    }
    let relative = PathBuf::from(&relative_text);
    let joined = repo_root.join(&relative);
    let path = std::fs::canonicalize(&joined).unwrap_or(joined);
    let display = path
        .strip_prefix(workspace_root)
        .ok()
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .filter(|display| !display.is_empty())
        .unwrap_or_else(|| relative_text.replace('\\', "/"));
    let status = classify(index, worktree);
    Some(GitEntry {
        path,
        display,
        relative: relative_text.replace('\\', "/"),
        status,
        staged: !matches!(status, 'U' | '!') && index != ' ' && index != '?',
    })
}

/// Decode Git's C-style path quoting (double quotes, backslash escapes and
/// octal byte escapes) used for unusual file names.
fn unquote_path(raw: &str) -> String {
    if raw.len() < 2 || !raw.starts_with('"') || !raw.ends_with('"') {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let inner = &bytes[1..bytes.len() - 1];
    let mut output: Vec<u8> = Vec::with_capacity(inner.len());
    let mut index = 0;
    while index < inner.len() {
        if inner[index] != b'\\' || index + 1 >= inner.len() {
            output.push(inner[index]);
            index += 1;
            continue;
        }
        let escaped = inner[index + 1];
        match escaped {
            b'n' => {
                output.push(b'\n');
                index += 2;
            }
            b't' => {
                output.push(b'\t');
                index += 2;
            }
            b'r' => {
                output.push(b'\r');
                index += 2;
            }
            b'"' => {
                output.push(b'"');
                index += 2;
            }
            b'\\' => {
                output.push(b'\\');
                index += 2;
            }
            b'0'..=b'7' => {
                let mut value = 0u8;
                let mut consumed = 0;
                while consumed < 3
                    && index + 1 + consumed < inner.len()
                    && (b'0'..=b'7').contains(&inner[index + 1 + consumed])
                {
                    value = value
                        .wrapping_mul(8)
                        .wrapping_add(inner[index + 1 + consumed] - b'0');
                    consumed += 1;
                }
                output.push(value);
                index += 1 + consumed;
            }
            other => {
                output.push(other);
                index += 2;
            }
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch_dir(name: &str) -> PathBuf {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!("git-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn branch_headers_parse_branch_tracking_and_ahead_behind() {
        assert_eq!(
            parse_branch_header("main...origin/main [ahead 1, behind 2]"),
            ("main".to_owned(), Some("origin/main".to_owned()), 1, 2)
        );
        assert_eq!(
            parse_branch_header("feature/snow...origin/feature/snow"),
            (
                "feature/snow".to_owned(),
                Some("origin/feature/snow".to_owned()),
                0,
                0
            )
        );
        assert_eq!(
            parse_branch_header("local-only"),
            ("local-only".to_owned(), None, 0, 0)
        );
        assert_eq!(
            parse_branch_header("No commits yet on trunk"),
            ("trunk".to_owned(), None, 0, 0)
        );
        assert_eq!(
            parse_branch_header("HEAD (no branch)"),
            ("HEAD (detached)".to_owned(), None, 0, 0)
        );
        assert_eq!(
            parse_branch_header("main...origin/main [gone]"),
            ("main".to_owned(), None, 0, 0)
        );
    }

    #[test]
    fn porcelain_status_parses_all_common_change_kinds() {
        let repo = Path::new("C:/repo");
        let workspace = Path::new("C:/repo/workspace");
        let output = "\
## main...origin/main [ahead 2, behind 1]
 M src/app/mod.rs
M  src/main.rs
MM both.txt
A  added.rs
 D deleted.rs
R  old.rs -> new.rs
?? workspace/notes/todo.md
UU conflict.rs
!! ignored.log
";
        let status = parse_status(output, repo, workspace);
        assert_eq!(status.branch, "main");
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        let find = |display: &str| {
            status
                .entries
                .iter()
                .find(|entry| entry.display == display)
                .unwrap_or_else(|| panic!("missing {display}"))
        };
        assert_eq!(find("src/app/mod.rs").status, 'M');
        assert!(!find("src/app/mod.rs").staged);
        assert_eq!(find("src/main.rs").status, 'M');
        assert!(find("src/main.rs").staged);
        assert_eq!(find("both.txt").status, 'M');
        assert_eq!(find("added.rs").status, 'A');
        assert_eq!(find("deleted.rs").status, 'D');
        assert_eq!(find("new.rs").status, 'R');
        assert_eq!(find("notes/todo.md").status, 'U');
        assert_eq!(find("conflict.rs").status, '!');
        assert!(!find("conflict.rs").staged);
        // Ignored entries are not requested and would be skipped anyway.
        assert!(
            !status
                .entries
                .iter()
                .any(|entry| entry.relative == "ignored.log")
        );
        // Workspace-relative display only applies inside the workspace.
        assert_eq!(find("new.rs").relative, "new.rs");
        assert!(
            status
                .entries
                .windows(2)
                .all(|pair| { pair[0].display.to_lowercase() <= pair[1].display.to_lowercase() })
        );
    }

    #[test]
    fn quoted_paths_and_spaces_are_decoded() {
        assert_eq!(unquote_path("\"a b/c.txt\""), "a b/c.txt");
        assert_eq!(unquote_path("\"caf\\303\\251.txt\""), "café.txt");
        assert_eq!(unquote_path("\"tab\\there\""), "tab\there");
        let repo = Path::new("C:/repo");
        let status = parse_status("## main\n?? \"snow files/a b.txt\"\n", repo, repo);
        assert_eq!(status.entries.len(), 1);
        assert_eq!(status.entries[0].display, "snow files/a b.txt");
        assert_eq!(status.entries[0].status, 'U');
    }

    #[test]
    fn read_status_on_a_temporary_git_repository() {
        // Skip when Git is unavailable so the suite still runs on machines
        // without it.
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = scratch_dir("repo");
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .output();
        if init.is_err() || !init.as_ref().is_ok_and(|output| output.status.success()) {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        fs::write(dir.join("untracked.txt"), "hello").unwrap();
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("nested/file.txt"), "nested").unwrap();
        let status = read_status(&dir).expect("temporary repo should have status");
        assert!(!status.branch.is_empty());
        assert!(
            status
                .entries
                .iter()
                .any(|entry| entry.display == "untracked.txt" && entry.status == 'U'),
            "entries: {:?}",
            status.entries
        );
        assert!(
            status
                .entries
                .iter()
                .any(|entry| entry.display == "nested/file.txt" && entry.status == 'U')
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_unstage_and_commit_in_a_temporary_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = scratch_dir("actions");
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .expect("git runs")
        };
        if !run(&["init", "-q"]).status.success() {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        assert!(
            run(&["config", "user.email", "snow@example.com"])
                .status
                .success()
        );
        assert!(run(&["config", "user.name", "Snow Tests"]).status.success());
        fs::write(dir.join("a.txt"), "first\n").unwrap();
        let repo = read_status(&dir).unwrap().repo_root;

        stage_paths(&repo, &["a.txt".to_owned()]).unwrap();
        let staged = read_status(&dir).unwrap();
        let entry = staged
            .entries
            .iter()
            .find(|entry| entry.relative == "a.txt")
            .expect("a.txt is tracked");
        assert!(entry.staged);
        assert_eq!(entry.status, 'A');

        let empty = commit(&repo, "   ").unwrap_err();
        assert!(empty.contains("empty"), "{empty}");
        let message = commit(&repo, "Add first file").unwrap();
        assert!(message.contains("Add first file"), "{message}");
        assert!(read_status(&dir).unwrap().entries.is_empty());

        fs::write(dir.join("b.txt"), "second\n").unwrap();
        stage_paths(&repo, &["b.txt".to_owned()]).unwrap();
        let staged = read_status(&dir).unwrap();
        assert!(
            staged
                .entries
                .iter()
                .any(|entry| entry.relative == "b.txt" && entry.staged && entry.status == 'A')
        );
        unstage_paths(&repo, &["b.txt".to_owned()]).unwrap();
        let unstaged = read_status(&dir).unwrap();
        assert!(
            unstaged
                .entries
                .iter()
                .any(|entry| entry.relative == "b.txt" && !entry.staged && entry.status == 'U')
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_for_path_covers_worktree_staged_and_untracked_files() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let dir = scratch_dir("diff");
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .expect("git runs")
        };
        if !run(&["init", "-q"]).status.success() {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        assert!(
            run(&["config", "user.email", "snow@example.com"])
                .status
                .success()
        );
        assert!(run(&["config", "user.name", "Snow Tests"]).status.success());
        fs::write(dir.join("file.txt"), "old line\n").unwrap();
        assert!(run(&["add", "file.txt"]).status.success());
        assert!(run(&["commit", "-q", "-m", "initial"]).status.success());
        let repo = read_status(&dir).unwrap().repo_root;

        assert!(diff_for_path(&repo, "file.txt").unwrap().trim().is_empty());
        fs::write(dir.join("file.txt"), "new line\n").unwrap();
        let worktree = diff_for_path(&repo, "file.txt").unwrap();
        assert!(worktree.contains("-old line"), "{worktree}");
        assert!(worktree.contains("+new line"), "{worktree}");

        assert!(run(&["add", "file.txt"]).status.success());
        let staged = diff_for_path(&repo, "file.txt").unwrap();
        assert!(staged.contains("+new line"), "{staged}");

        fs::write(dir.join("fresh.txt"), "hello\nworld\n").unwrap();
        let synthetic = diff_for_path(&repo, "fresh.txt").unwrap();
        assert!(synthetic.contains("new file mode 100644"), "{synthetic}");
        assert!(synthetic.contains("+hello"), "{synthetic}");
        assert!(synthetic.contains("+world"), "{synthetic}");
        fs::write(dir.join("blob.bin"), b"bin\0ary").unwrap();
        assert!(
            diff_for_path(&repo, "blob.bin")
                .unwrap()
                .contains("Binary files")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

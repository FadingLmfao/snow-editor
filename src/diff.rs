//! Unified diff parsing for the Git diff viewer.
//!
//! Git's `--no-color --unified=3` output is parsed into display lines with
//! old/new line numbers and added/removed counts. The parser is pure and
//! unit-tested; synthetic diffs for untracked files use the same format.

pub const MAX_DIFF_LINES: usize = 12_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    FileHeader,
    Meta,
    Hunk,
    Added,
    Removed,
    Context,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
    /// True when the input exceeded [`MAX_DIFF_LINES`] and was cut off.
    pub truncated: bool,
}

/// Parse a unified diff (as produced by `git diff --no-color --unified=3`).
pub fn parse_unified_diff(input: &str) -> FileDiff {
    let mut diff = FileDiff::default();
    let mut old_line: Option<usize> = None;
    let mut new_line: Option<usize> = None;
    let mut in_hunk = false;
    for (index, raw) in input.lines().enumerate() {
        if index >= MAX_DIFF_LINES {
            diff.truncated = true;
            break;
        }
        if raw.starts_with("diff --git ") {
            diff.lines.push(header_line(raw, "diff --git "));
            in_hunk = false;
            old_line = None;
            new_line = None;
            continue;
        }
        if raw.starts_with("@@") {
            if let Some((old_start, new_start)) = parse_hunk_header(raw) {
                old_line = Some(old_start);
                new_line = Some(new_start);
                in_hunk = true;
            }
            diff.lines.push(DiffLine {
                kind: DiffLineKind::Hunk,
                old_line: None,
                new_line: None,
                text: raw.to_owned(),
            });
            continue;
        }
        if raw.starts_with("--- ") || raw.starts_with("+++ ") {
            diff.lines.push(header_line(raw, ""));
            continue;
        }
        if !in_hunk {
            let kind = if raw.starts_with("index ")
                || raw.starts_with("new file ")
                || raw.starts_with("deleted file ")
                || raw.starts_with("old mode ")
                || raw.starts_with("new mode ")
                || raw.starts_with("similarity index ")
                || raw.starts_with("rename ")
                || raw.starts_with("copy ")
                || raw.starts_with("Binary files ")
                || raw.starts_with("GIT binary patch")
            {
                DiffLineKind::Meta
            } else {
                DiffLineKind::FileHeader
            };
            diff.lines.push(DiffLine {
                kind,
                old_line: None,
                new_line: None,
                text: raw.to_owned(),
            });
            continue;
        }
        if raw.starts_with('\\') {
            diff.lines.push(DiffLine {
                kind: DiffLineKind::Meta,
                old_line: None,
                new_line: None,
                text: raw.to_owned(),
            });
            continue;
        }
        let (kind, text) = if let Some(text) = raw.strip_prefix('+') {
            diff.added += 1;
            (DiffLineKind::Added, text.to_owned())
        } else if let Some(text) = raw.strip_prefix('-') {
            diff.removed += 1;
            (DiffLineKind::Removed, text.to_owned())
        } else if let Some(text) = raw.strip_prefix(' ') {
            (DiffLineKind::Context, text.to_owned())
        } else {
            (DiffLineKind::Context, raw.to_owned())
        };
        let (old_number, new_number) = match kind {
            DiffLineKind::Added => {
                let number = new_line;
                new_line = new_line.map(|value| value + 1);
                (None, number)
            }
            DiffLineKind::Removed => {
                let number = old_line;
                old_line = old_line.map(|value| value + 1);
                (number, None)
            }
            _ => {
                let numbers = (old_line, new_line);
                old_line = old_line.map(|value| value + 1);
                new_line = new_line.map(|value| value + 1);
                numbers
            }
        };
        diff.lines.push(DiffLine {
            kind,
            old_line: old_number,
            new_line: new_number,
            text,
        });
    }
    diff
}

fn header_line(raw: &str, strip: &str) -> DiffLine {
    DiffLine {
        kind: DiffLineKind::FileHeader,
        old_line: None,
        new_line: None,
        text: raw.strip_prefix(strip).unwrap_or(raw).to_owned(),
    }
}

/// Parse `@@ -old,count +new,count @@` and return `(old_start, new_start)`.
fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let inside = line.strip_prefix("@@")?.trim_start();
    let mut tokens = inside.split_whitespace();
    let old = tokens.next()?.strip_prefix('-')?;
    let new = tokens.next()?.strip_prefix('+')?;
    let old_start = old.split(',').next()?.parse().ok()?;
    let new_start = new.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,4 +1,5 @@
 fn main() {
-    old();
+    new();
+    extra();
     done();
 }
@@ -10,3 +11,2 @@ fn other() {
     let a = 1;
-    let b = 2;
     let c = 3;
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+hello
+world
";

    #[test]
    fn parses_headers_hunks_and_line_numbers() {
        let diff = parse_unified_diff(SAMPLE);
        assert!(!diff.truncated);
        assert_eq!(diff.added, 4);
        assert_eq!(diff.removed, 2);
        // First hunk starts at old 1 / new 1.
        let added: Vec<&DiffLine> = diff
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Added)
            .collect();
        assert_eq!(added[0].text, "    new();");
        assert_eq!(added[0].old_line, None);
        assert_eq!(added[0].new_line, Some(2));
        let removed: Vec<&DiffLine> = diff
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Removed)
            .collect();
        assert_eq!(removed[0].text, "    old();");
        assert_eq!(removed[0].old_line, Some(2));
        assert_eq!(removed[0].new_line, None);
        // Second hunk uses its own starting lines.
        let hunk = diff
            .lines
            .iter()
            .find(|line| line.kind == DiffLineKind::Hunk && line.text.starts_with("@@ -10"))
            .expect("second hunk");
        assert!(hunk.text.contains("+11,2"));
        let second_removed = diff
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Removed)
            .nth(1)
            .unwrap();
        assert_eq!(second_removed.old_line, Some(11));
        assert_eq!(second_removed.text, "    let b = 2;");
        // Context lines advance both counters.
        let context = diff
            .lines
            .iter()
            .find(|line| line.kind == DiffLineKind::Context && line.text == "    done();")
            .unwrap();
        assert_eq!(context.old_line, Some(3));
        assert_eq!(context.new_line, Some(4));
        // New file header lines are retained.
        assert!(
            diff.lines
                .iter()
                .any(|line| line.text == "new file mode 100644")
        );
        assert!(diff.lines.iter().any(|line| line.text == "--- /dev/null"));
    }

    #[test]
    fn supports_binary_meta_and_truncation() {
        let binary = "\
diff --git a/a.bin b/a.bin
index 111..222 100644
Binary files a/a.bin and b/a.bin differ
";
        let parsed = parse_unified_diff(binary);
        assert!(parsed.lines.iter().any(|line| {
            line.kind == DiffLineKind::Meta && line.text.starts_with("Binary files")
        }));
        assert_eq!(parsed.added, 0);
        assert_eq!(parsed.removed, 0);

        let big = format!(
            "@@ -1,1 +1,{} @@\n{}",
            MAX_DIFF_LINES + 5,
            "+x\n".repeat(MAX_DIFF_LINES + 5)
        );
        let parsed = parse_unified_diff(&big);
        assert!(parsed.truncated);
        assert_eq!(parsed.lines.len(), MAX_DIFF_LINES);
    }
}

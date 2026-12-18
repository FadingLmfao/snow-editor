use std::collections::BTreeMap;
use std::fs;

use super::super::index::scan_workspace;
use super::super::types::WorkspaceIndex;
use super::*;
use crate::workspace::test_support::{test_dir, write_file};

// ----- search_workspace -------------------------------------------------

#[test]
fn search_literal_is_case_insensitive_by_default() {
    let dir = test_dir();
    write_file(dir.path(), "Case.txt", "Hello\nhello\nHELLO\n");
    let index = scan_workspace(dir.path()).unwrap();

    let insensitive = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
    assert_eq!(insensitive.files_searched, 1);
    assert!(!insensitive.truncated);
    assert_eq!(
        insensitive
            .hits
            .iter()
            .map(|hit| hit.line)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    for hit in &insensitive.hits {
        assert_eq!(hit.column, 0);
        assert_eq!(hit.start, 0);
        assert_eq!(hit.end, 5);
        assert_eq!(hit.line_text.chars().count(), 5);
        assert_eq!(hit.path, index.files[0]);
    }

    let sensitive = search_workspace(
        &index,
        "hello",
        &SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(sensitive.hits.len(), 1);
    assert_eq!(sensitive.hits[0].line, 1);
    assert_eq!(sensitive.hits[0].line_text, "hello");

    let upper = search_workspace(
        &index,
        "HELLO",
        &SearchOptions {
            case_sensitive: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(upper.hits.len(), 1);
    assert_eq!(upper.hits[0].line, 2);
    assert_eq!(upper.hits[0].line_text, "HELLO");
}

#[test]
fn search_literal_escapes_regex_metacharacters() {
    let dir = test_dir();
    write_file(
        dir.path(),
        "literal.txt",
        "abc\na.c\nabc123\ncall (foo) now\n",
    );
    let index = scan_workspace(dir.path()).unwrap();

    // Literal: "a.c" only matches the line that really contains "a.c".
    let literal = search_workspace(&index, "a.c", &SearchOptions::default()).unwrap();
    assert_eq!(literal.hits.len(), 1);
    assert_eq!(literal.hits[0].line, 1);
    assert_eq!(literal.hits[0].line_text, "a.c");
    assert_eq!(literal.hits[0].start, 0);
    assert_eq!(literal.hits[0].end, 3);

    // Literal parentheses are not a regex group and never an InvalidPattern.
    let parens = search_workspace(&index, "(foo)", &SearchOptions::default()).unwrap();
    assert_eq!(parens.hits.len(), 1);
    assert_eq!(parens.hits[0].line, 3);
    assert_eq!(parens.hits[0].column, 5);
    assert_eq!(parens.hits[0].start, 5);
    assert_eq!(parens.hits[0].end, 10);
    assert_eq!(parens.hits[0].line_text, "call (foo) now");

    // The same query as a regex matches every line with a single char between a and c.
    let regex = search_workspace(
        &index,
        "a.c",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        regex.hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
}

#[test]
fn search_regex_mode_and_invalid_patterns() {
    let dir = test_dir();
    write_file(dir.path(), "regex.txt", "alpha\nbeta\nGAMMA\n");
    let index = scan_workspace(dir.path()).unwrap();

    // Anchors apply per line; case_sensitive keeps GAMMA out.
    let anchored = search_workspace(
        &index,
        "^[a-z]+a$",
        &SearchOptions {
            case_sensitive: true,
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        anchored.hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert_eq!(anchored.hits[0].line_text, "alpha");
    assert_eq!(anchored.hits[0].start, 0);
    assert_eq!(anchored.hits[0].end, 5);
    assert_eq!(anchored.hits[1].line_text, "beta");
    assert_eq!(anchored.hits[1].end, 4);

    // Regex mode is case-insensitive unless asked otherwise.
    let insensitive = search_workspace(
        &index,
        "gamma",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(insensitive.hits.len(), 1);
    assert_eq!(insensitive.hits[0].line, 2);
    assert_eq!(insensitive.hits[0].end, 5);

    // An invalid pattern is reported clearly and does not touch the filesystem.
    let err = search_workspace(
        &index,
        "(",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap_err();
    match &err {
        SearchError::InvalidPattern(message) => {
            assert!(message.contains("`(`"), "message: {message}");
            assert!(
                message.contains("not a valid regular expression"),
                "message: {message}"
            );
        }
        other => panic!("expected InvalidPattern, got {other:?}"),
    }
    assert!(err.to_string().starts_with("invalid search pattern: "));

    // The same query in literal mode is fine.
    assert!(
        search_workspace(&index, "(", &SearchOptions::default())
            .unwrap()
            .hits
            .is_empty()
    );
}

#[test]
fn search_reports_every_non_overlapping_match_on_a_line() {
    let dir = test_dir();
    write_file(dir.path(), "multi.txt", "hello hello hello\n");
    let index = scan_workspace(dir.path()).unwrap();

    let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
    assert_eq!(result.hits.len(), 3);
    assert!(!result.truncated);
    assert_eq!(result.files_searched, 1);

    let columns: Vec<usize> = result.hits.iter().map(|hit| hit.column).collect();
    let starts: Vec<usize> = result.hits.iter().map(|hit| hit.start).collect();
    let ends: Vec<usize> = result.hits.iter().map(|hit| hit.end).collect();
    assert_eq!(columns, vec![0, 6, 12]);
    assert_eq!(starts, vec![0, 6, 12]);
    assert_eq!(ends, vec![5, 11, 17]);
    for hit in &result.hits {
        assert_eq!(hit.line, 0);
        assert_eq!(hit.line_text, "hello hello hello");
        assert_eq!(hit.path, index.files[0]);
    }

    // Regex find_iter is non-overlapping: "aa" in "aaaa" yields two matches.
    write_file(dir.path(), "repeat.txt", "aaaa\n");
    let index = scan_workspace(dir.path()).unwrap();
    let repeated = search_workspace(
        &index,
        "aa",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    let columns: Vec<usize> = repeated
        .hits
        .iter()
        .filter(|hit| hit.path.ends_with("repeat.txt"))
        .map(|hit| hit.column)
        .collect();
    assert_eq!(columns, vec![0, 2]);
}

#[test]
fn search_strips_line_terminators() {
    let dir = test_dir();
    write_file(
        dir.path(),
        "crlf.txt",
        "first hello\r\nsecond hello\r\nthird\r\n",
    );
    let index = scan_workspace(dir.path()).unwrap();

    let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
    assert_eq!(result.hits.len(), 2);
    assert_eq!(result.hits[0].line, 0);
    assert_eq!(result.hits[0].line_text, "first hello");
    assert_eq!(result.hits[0].column, 6);
    assert_eq!(result.hits[0].start, 6);
    assert_eq!(result.hits[0].end, 11);
    assert_eq!(result.hits[1].line, 1);
    assert_eq!(result.hits[1].line_text, "second hello");
    for hit in &result.hits {
        assert!(!hit.line_text.contains('\r'));
        assert!(!hit.line_text.contains('\n'));
    }
}

#[test]
fn search_excerpt_window_keeps_context_and_clamps_to_the_line() {
    let dir = test_dir();
    let line0 = format!("{}NEEDLE{}", "a".repeat(300), "b".repeat(200));
    let line1 = String::from("short NEEDLE line");
    let line2 = format!("{}NEEDLE", "c".repeat(400));
    write_file(
        dir.path(),
        "long.txt",
        &format!("{line0}\n{line1}\n{line2}\n"),
    );
    let index = scan_workspace(dir.path()).unwrap();

    let result = search_workspace(&index, "NEEDLE", &SearchOptions::default()).unwrap();
    assert_eq!(result.hits.len(), 3);

    // Match in the middle of a long line: 60 chars of lead, 240-char window.
    let mid = &result.hits[0];
    assert_eq!(mid.line, 0);
    assert_eq!(mid.column, 300);
    assert_eq!(mid.line_text.chars().count(), 240);
    let expected_start = 300 - 60;
    let expected_window: String = line0
        .chars()
        .skip(expected_start)
        .take(240)
        .collect::<String>();
    assert_eq!(mid.line_text, expected_window);
    assert_eq!(mid.start, 60);
    assert_eq!(mid.end, 66);
    assert!(mid.line_text[mid.start..mid.end].eq("NEEDLE"));
    assert_eq!(mid.column, expected_start + mid.start);

    // Short line: the excerpt is the whole line, offsets equal full-line offsets.
    let short = &result.hits[1];
    assert_eq!(short.line, 1);
    assert_eq!(short.column, 6);
    assert_eq!(short.line_text, "short NEEDLE line");
    assert_eq!(short.start, 6);
    assert_eq!(short.end, 12);
    assert_eq!(short.end, short.start + 6);

    // Match near the end of a long line: the window shrinks so it never runs past it.
    let tail = &result.hits[2];
    assert_eq!(tail.line, 2);
    assert_eq!(tail.column, 400);
    let expected_tail: String = format!("{}NEEDLE", "c".repeat(60));
    assert_eq!(tail.line_text, expected_tail);
    assert_eq!(tail.line_text.chars().count(), 66);
    assert!(tail.line_text.chars().count() <= 240);
    assert_eq!(tail.start, 60);
    assert_eq!(tail.end, 66);
    assert_eq!(tail.column, 400);

    // The raw excerpt rule: starts 60 chars before the match, max 240 chars, clamped to the line.
    let chars: Vec<char> = line0.chars().collect();
    assert_eq!(make_excerpt(&chars, 300, 306).1, 60);
    assert_eq!(make_excerpt(&chars, 300, 306).2, 66);
    let chars: Vec<char> = line2.chars().collect();
    let (excerpt, start, end) = make_excerpt(&chars, 400, 406);
    assert_eq!((excerpt.chars().count(), start, end), (66, 60, 66));
}

#[test]
fn search_respects_max_results_and_sets_truncated() {
    let dir = test_dir();
    write_file(dir.path(), "many.txt", "he he he he he\n");
    let index = scan_workspace(dir.path()).unwrap();

    let two = search_workspace(
        &index,
        "he",
        &SearchOptions {
            max_results: 2,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(two.hits.len(), 2);
    assert!(two.truncated);
    assert_eq!(two.files_searched, 1);
    assert_eq!(
        two.hits.iter().map(|hit| hit.column).collect::<Vec<_>>(),
        vec![0, 3]
    );

    // Exactly as many matches as allowed: everything was found, not truncated.
    let five = search_workspace(
        &index,
        "he",
        &SearchOptions {
            max_results: 5,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(five.hits.len(), 5);
    assert!(!five.truncated);
    assert_eq!(five.files_searched, 1);

    // max_results is clamped to at least 1.
    let zero = search_workspace(
        &index,
        "he",
        &SearchOptions {
            max_results: 0,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(zero.hits.len(), 1);
    assert!(zero.truncated);
    assert_eq!(zero.hits[0].column, 0);

    // The default limit is 500.
    assert_eq!(SearchOptions::default().max_results, 500);
    assert!(!SearchOptions::default().case_sensitive);
    assert!(!SearchOptions::default().use_regex);
}

#[test]
fn search_truncation_stops_across_files_in_index_order() {
    let dir = test_dir();
    write_file(dir.path(), "a.txt", "needle\n");
    write_file(dir.path(), "b.txt", "needle\n");
    write_file(dir.path(), "c.txt", "needle\n");
    let index = scan_workspace(dir.path()).unwrap();

    let result = search_workspace(
        &index,
        "needle",
        &SearchOptions {
            max_results: 2,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(result.hits.len(), 2);
    assert!(result.truncated);
    // The third file had to be read to discover that more matches existed.
    assert_eq!(result.files_searched, 3);
    let names: Vec<String> = result
        .hits
        .iter()
        .map(|hit| hit.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["a.txt", "b.txt"]);

    // With room for all three matches nothing is truncated.
    let all = search_workspace(
        &index,
        "needle",
        &SearchOptions {
            max_results: 3,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert_eq!(all.hits.len(), 3);
    assert!(!all.truncated);
    assert_eq!(all.files_searched, 3);
}

#[test]
fn search_skips_binary_large_and_invalid_utf8_files() {
    let dir = test_dir();
    let root = dir.path();
    write_file(
        root,
        "src/main.rs",
        "fn main() {\n    println!(\"hello world\");\n}\n",
    );
    write_file(root, "src/lib.rs", "pub fn hello() {}\n");
    // NUL byte in the first 8 KiB: binary.
    fs::write(root.join("binary.bin"), b"hello\0world").unwrap();
    // Not valid UTF-8.
    fs::write(
        root.join("invalid.txt"),
        [0x66u8, 0x6f, 0xff, 0xfe, b'h', b'e', b'l', b'l', b'o'],
    )
    .unwrap();
    // Larger than 8 MiB, even though the match is at the very beginning.
    let mut big = vec![b'a'; 8 * 1024 * 1024 + 1];
    big[..5].copy_from_slice(b"hello");
    fs::write(root.join("big.txt"), &big).unwrap();
    let index = scan_workspace(root).unwrap();
    assert_eq!(index.file_count(), 5);

    let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
    assert_eq!(result.files_searched, 2);
    assert!(!result.truncated);
    let paths: Vec<String> = result
        .hits
        .iter()
        .map(|hit| index.relative(&hit.path))
        .collect();
    assert_eq!(paths, vec!["src/lib.rs", "src/main.rs"]);

    let lib_hit = &result.hits[0];
    assert_eq!(lib_hit.line, 0);
    assert_eq!(lib_hit.column, 7);
    assert_eq!(lib_hit.line_text, "pub fn hello() {}");
    assert_eq!(lib_hit.start, 7);
    assert_eq!(lib_hit.end, 12);

    let main_hit = &result.hits[1];
    assert_eq!(main_hit.line, 1);
    assert_eq!(main_hit.column, 14);
    assert_eq!(main_hit.line_text, "    println!(\"hello world\");");
    assert_eq!(main_hit.start, 14);
    assert_eq!(main_hit.end, 19);
}

#[test]
fn search_binary_sniff_covers_exactly_the_first_8_kib() {
    let dir = test_dir();
    let root = dir.path();
    // NUL at byte index 8191: inside the first 8 KiB -> binary.
    let mut inside = String::from("hello");
    inside.push_str(&"a".repeat(8186));
    inside.push('\0');
    assert_eq!(inside.find('\0'), Some(8191));
    fs::write(root.join("inside.txt"), &inside).unwrap();
    // NUL at byte index 8192: just past the sniff window -> searched.
    let mut outside = String::from("hello");
    outside.push_str(&"a".repeat(8187));
    outside.push('\0');
    assert_eq!(outside.find('\0'), Some(8192));
    fs::write(root.join("outside.txt"), &outside).unwrap();

    let index = scan_workspace(root).unwrap();
    let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
    assert_eq!(result.files_searched, 1);
    assert_eq!(result.hits.len(), 1);
    assert_eq!(
        result.hits[0].path.file_name().unwrap().to_string_lossy(),
        "outside.txt"
    );
    assert_eq!(result.hits[0].column, 0);
}

#[test]
fn search_counts_files_read_and_handles_empty_query_and_missing_files() {
    let dir = test_dir();
    write_file(dir.path(), "one.txt", "alpha\n");
    write_file(dir.path(), "two.txt", "beta\n");
    let index = scan_workspace(dir.path()).unwrap();

    // No matches, but both text files were read and searched.
    let none = search_workspace(&index, "zzz", &SearchOptions::default()).unwrap();
    assert!(none.hits.is_empty());
    assert_eq!(none.files_searched, 2);
    assert!(!none.truncated);

    // Empty query: empty result, nothing read, even with an invalid-regex-looking mode.
    let empty = search_workspace(
        &index,
        "",
        &SearchOptions {
            use_regex: true,
            ..SearchOptions::default()
        },
    )
    .unwrap();
    assert!(empty.hits.is_empty());
    assert_eq!(empty.files_searched, 0);
    assert!(!empty.truncated);

    // Per-file read errors (here: a vanished file) are skipped, not fatal.
    let stale = WorkspaceIndex {
        root: dir.path().to_path_buf(),
        root_name: "stale".to_string(),
        dirs: BTreeMap::new(),
        files: vec![
            dir.path().join("gone.txt"),
            dir.path().join("one.txt"),
            dir.path().join("two.txt"),
        ],
        truncated: false,
    };
    let recovered = search_workspace(&stale, "alpha", &SearchOptions::default()).unwrap();
    assert_eq!(recovered.files_searched, 2);
    assert_eq!(recovered.hits.len(), 1);
    assert_eq!(recovered.hits[0].line_text, "alpha");
}

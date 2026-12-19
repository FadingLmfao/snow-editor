//! Unit tests for the small client helpers (exit detail and stderr tail).

use crate::lsp::client::reader::{STDERR_TAIL_LINES, StderrTail, build_exit_detail};

#[test]
fn exit_detail_formats_code_protocol_issue_and_stderr() {
    assert_eq!(
        build_exit_detail(Some(2), "", None, true),
        "language server exited with code 2"
    );
    assert_eq!(
        build_exit_detail(None, "", None, true),
        "language server closed its output"
    );
    assert_eq!(
        build_exit_detail(None, "", None, false),
        "language server exited unexpectedly"
    );
    assert_eq!(
        build_exit_detail(
            Some(1),
            "boom",
            Some("protocol error from server: bad header"),
            false
        ),
        "language server exited with code 1; protocol error from server: bad header: boom"
    );
}

#[test]
fn stderr_tail_keeps_only_a_bounded_suffix() {
    let mut tail = StderrTail::default();
    for index in 0..20 {
        tail.push(format!("line-{index}"));
    }
    let summary = tail.summary();
    assert!(!summary.contains("line-7"), "{summary}");
    assert!(summary.contains("line-8"), "{summary}");
    assert!(summary.ends_with("line-19"), "{summary}");
    assert_eq!(summary.matches(" | ").count(), STDERR_TAIL_LINES - 1);
    // Empty lines never enter the tail.
    tail.push(String::new());
    assert!(tail.summary().ends_with("line-19"));
}

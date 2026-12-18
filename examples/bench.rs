//! SnowEditor micro-benchmarks.
//!
//! Run with: `cargo run --release --example bench`
//!
//! These measure the engine paths that dominate editing a large file:
//! loading, per-keystroke buffer updates, find, fuzzy quick-open scoring and
//! syntax highlighting. They use plain `Instant` timing (no external bench
//! framework) so results are directly comparable on the same machine.

use std::fmt::Write as _;
use std::hint::black_box;
use std::time::{Duration, Instant};

use snow_editor::editor::{Document, Position, search};
use snow_editor::syntax::{Highlighter, Language, LineState};
use snow_editor::workspace::fuzzy_match;

const LINES: usize = 50_000;

fn fmt_duration(duration: Duration) -> String {
    let nanos = duration.as_nanos();
    if nanos < 1_000 {
        format!("{nanos} ns")
    } else if nanos < 1_000_000 {
        format!("{:.2} µs", nanos as f64 / 1_000.0)
    } else if nanos < 1_000_000_000 {
        format!("{:.2} ms", nanos as f64 / 1_000_000.0)
    } else {
        format!("{:.2} s", nanos as f64 / 1_000_000_000.0)
    }
}

fn bench<T>(label: &str, iterations: u32, mut run: impl FnMut() -> T) -> Duration {
    // Warm up caches and branch predictors once.
    let _ = black_box(run());
    let start = Instant::now();
    for _ in 0..iterations {
        black_box(run());
    }
    let elapsed = start.elapsed();
    println!(
        "{label:<44} {:>12} total   {:>12} / iteration",
        fmt_duration(elapsed),
        fmt_duration(elapsed / iterations)
    );
    elapsed
}

fn main() {
    let mut source = String::with_capacity(LINES * 64);
    for index in 0..LINES {
        writeln!(
            source,
            "    let value_{index} = compute({index}) + \"item\"; // comment {index}"
        )
        .unwrap();
    }
    println!(
        "Fixture: {} lines, {:.2} MiB of Rust-like source\n",
        LINES,
        source.len() as f64 / (1024.0 * 1024.0)
    );

    let loaded = {
        let start = Instant::now();
        let document = Document::from_text(&source);
        let elapsed = start.elapsed();
        println!(
            "Load into document engine                    {:>12}",
            fmt_duration(elapsed)
        );
        document
    };

    // One keystroke in the middle of the file (typing 'a' 200 times). This is
    // the worst case for the flat buffer: each edit refreshes the line index.
    let mut typing_doc = Document::from_text(&source);
    typing_doc.set_cursor(Position::new(LINES / 2, 4), false);
    let typing_start = Instant::now();
    for _ in 0..200 {
        typing_doc.type_char('a');
    }
    let typing = typing_start.elapsed();
    println!(
        "Type 200 characters at line 25,000             {:>12}   {:>12} / keystroke",
        fmt_duration(typing),
        fmt_duration(typing / 200)
    );

    let undo_start = Instant::now();
    let undone = typing_doc.undo();
    let undo = undo_start.elapsed();
    assert!(undone);
    println!(
        "Undo the typed burst as one change             {:>12}",
        fmt_duration(undo)
    );

    let needle = "value_4242 = compute(4242)";
    let find_matches = search::find_matches(black_box(loaded.text()), needle, false);
    assert_eq!(find_matches.len(), 1);
    bench("Find a literal across 50,000 lines", 20, || {
        search::find_matches(loaded.text(), needle, false).len()
    });

    let highlighter = Highlighter::new(Language::Rust);
    let all_lines: Vec<&str> = loaded.text().lines().collect();
    let highlight_start = Instant::now();
    let mut state = LineState::default();
    for line in &all_lines {
        let (_, next_state) = highlighter.highlight_line(line, state);
        state = next_state;
        black_box(next_state);
    }
    let highlight_all = highlight_start.elapsed();
    let seconds = highlight_all.as_secs_f64();
    println!(
        "Highlight all 50,000 lines (single pass)       {:>12}   {:>12} / line",
        fmt_duration(highlight_all),
        fmt_duration(Duration::from_secs_f64(seconds / LINES as f64))
    );
    // A typical editor view is ~40 visible lines; lexer state itself is cached
    // per line by the UI, so this is the per-frame lexing cost for one screen.
    bench("Highlight one visible screen (40 lines)", 200, || {
        let mut state = LineState::default();
        for line in all_lines.iter().skip(25_000).take(40) {
            let (_, next_state) = highlighter.highlight_line(line, state);
            state = next_state;
        }
        state
    });

    // Fuzzy quick-open over a synthetic repository listing.
    let paths: Vec<String> = (0..20_000)
        .map(|index| {
            let dir = match index % 5 {
                0 => "src",
                1 => "src/editor",
                2 => "src/workspace",
                3 => "tests",
                _ => "docs",
            };
            let stem = match index % 4 {
                0 => "main",
                1 => "domain",
                2 => "renderer",
                _ => "notes",
            };
            format!("{dir}/module_{index}/{stem}_{index}.rs")
        })
        .collect();
    let fuzzy_start = Instant::now();
    let mut hits = 0usize;
    for path in &paths {
        if fuzzy_match("main", path).is_some() {
            hits += 1;
        }
    }
    let fuzzy = fuzzy_start.elapsed();
    assert!(hits > 0);
    println!(
        "Fuzzy-score 20,000 paths for \"main\"            {:>12}   ({hits} matches)",
        fmt_duration(fuzzy)
    );

    // Whole-project search over the in-memory fixture via the public workspace
    // scanner is covered by unit tests; here we measure the line matcher used
    // for in-file find with a common term.
    bench("Find a common word across 50,000 lines", 10, || {
        search::find_matches(loaded.text(), "value_", true).len()
    });
}

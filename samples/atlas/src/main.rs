//! Atlas — a tiny workspace indexer used to demo SnowEditor.
//!
//! Walk a folder once, then answer fuzzy path queries and full-text searches
//! without touching the disk again.

use std::env;
use std::path::PathBuf;
use std::time::Instant;

mod query;
mod workspace;

use query::{FuzzyMatch, Query};
use workspace::{Index, SearchOptions};

const DEFAULT_ROOT: &str = ".";

fn main() {
    let root = env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT));

    if let Err(error) = run(&root) {
        eprintln!("atlas: {error}");
        std::process::exit(1);
    }
}

fn run(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let index = Index::build(root)?;
    let elapsed = started.elapsed();

    println!(
        "indexed {} files in {:.1} ms",
        index.file_count(),
        elapsed.as_secs_f64() * 1_000.0
    );

    let demo_queries = ["main", "query", "design"];
    for needle in demo_queries {
        let query = Query::parse(needle)?;
        let hits: Vec<FuzzyMatch> = index.find(&query, 5);
        println!("\n  {needle}");
        for hit in hits {
            println!("    {:>4}  {}", hit.score, hit.path);
        }
    }

    // Full-text search uses the same index; no second walk.
    let options = SearchOptions {
        case_sensitive: false,
        use_regex: false,
        max_results: 20,
    };
    let report = workspace::search(&index, "local-first", &options)?;
    println!("\n{} matches for \"local-first\"", report.matches.len());

    if report.truncated {
        println!("  (truncated — refine the query to see more)");
    }
    Ok(())
}

/// A small helper used by integration tests and the example binary.
pub fn greeting(name: &str) -> String {
    format!("Hello, {name}! Ready to index.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_is_friendly() {
        assert_eq!(greeting("Snow"), "Hello, Snow! Ready to index.");
    }
}

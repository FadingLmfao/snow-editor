//! In-document literal search and replacement.
//!
//! Find/replace is intentionally literal (no regex mode yet): it uses a
//! compiled regex internally only so that case-insensitive matching is
//! Unicode-correct and fast. Queries are single-line; the find widget is a
//! single-line input, so a newline in a query simply yields no matches.

use regex::{NoExpand, RegexBuilder};

use super::Position;

/// A single-line match, expressed in document positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiteralMatch {
    pub start: Position,
    pub end: Position,
}

fn compile(query: &str, case_sensitive: bool) -> Option<regex::Regex> {
    if query.is_empty() || query.contains(['\n', '\r']) {
        return None;
    }
    RegexBuilder::new(&regex::escape(query))
        .case_insensitive(!case_sensitive)
        .build()
        .ok()
}

/// Find every non-overlapping match of `query` in `text`.
///
/// Matches never cross line boundaries. Returned positions use character
/// columns so they can be handed straight to the editor for selection.
pub fn find_matches(text: &str, query: &str, case_sensitive: bool) -> Vec<LiteralMatch> {
    let Some(regex) = compile(query, case_sensitive) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for (line_index, line) in text.split('\n').enumerate() {
        for found in regex.find_iter(line) {
            let start_column = line[..found.start()].chars().count();
            let end_column = line[..found.end()].chars().count();
            matches.push(LiteralMatch {
                start: Position::new(line_index, start_column),
                end: Position::new(line_index, end_column),
            });
        }
    }
    matches
}

/// Replace every match of `query` with `replacement`.
///
/// Returns `None` when the query is empty, spans lines, or does not occur.
/// The replacement is literal: `$1` and backslashes are not interpreted.
pub fn replace_all(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> Option<(String, usize)> {
    let regex = compile(query, case_sensitive)?;
    let count = regex.find_iter(text).count();
    if count == 0 {
        return None;
    }
    let replaced = regex.replace_all(text, NoExpand(replacement));
    Some((replaced.into_owned(), count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(text: &str, query: &str, case_sensitive: bool) -> Vec<(usize, usize, usize)> {
        find_matches(text, query, case_sensitive)
            .into_iter()
            .map(|m| (m.start.line, m.start.column, m.end.column))
            .collect()
    }

    #[test]
    fn empty_or_multiline_query_has_no_matches() {
        assert!(find_matches("abc", "", true).is_empty());
        assert!(find_matches("abc", "b\nc", true).is_empty());
        assert!(replace_all("abc", "", "x", true).is_none());
        assert!(replace_all("abc", "a\nb", "x", true).is_none());
    }

    #[test]
    fn finds_non_overlapping_matches_with_char_columns() {
        let text = "foo Foo food\nbar foo";
        assert_eq!(
            matches(text, "foo", true),
            vec![(0, 0, 3), (0, 8, 11), (1, 4, 7)]
        );
        assert_eq!(
            matches(text, "foo", false),
            vec![(0, 0, 3), (0, 4, 7), (0, 8, 11), (1, 4, 7)]
        );
    }

    #[test]
    fn columns_are_chars_not_bytes() {
        let text = "let café = café;";
        assert_eq!(matches(text, "café", true), vec![(0, 4, 8), (0, 11, 15)]);
        assert_eq!(matches(text, "CAFÉ", false), vec![(0, 4, 8), (0, 11, 15)]);
    }

    #[test]
    fn regex_metacharacters_are_literal() {
        assert_eq!(
            matches("a.b axb a.b", "a.b", true),
            vec![(0, 0, 3), (0, 8, 11)]
        );
        assert_eq!(matches("price: $5", "$5", true), vec![(0, 7, 9)]);
    }

    #[test]
    fn replace_all_is_literal_and_counts_matches() {
        let (text, count) = replace_all("a.b axb a.b", "a.b", "$1", true).unwrap();
        assert_eq!(count, 2);
        assert_eq!(text, "$1 axb $1");

        let (text, count) = replace_all("foo Foo", "foo", "bar", false).unwrap();
        assert_eq!(count, 2);
        assert_eq!(text, "bar bar");
    }

    #[test]
    fn replace_all_returns_none_when_nothing_matches() {
        assert!(replace_all("hello", "world", "x", false).is_none());
    }

    #[test]
    fn replacement_can_contain_newlines() {
        let (text, count) = replace_all("a b", " ", "\n", true).unwrap();
        assert_eq!(count, 1);
        assert_eq!(text, "a\nb");
    }
}

//! Fuzzy path queries.
//!
//! A query is a sequence of characters that must appear in order. Later
//! characters may match far away, but every jump costs score — contiguous
//! runs, word boundaries, and file-name characters are rewarded.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct Query {
    needle: Vec<char>,
    lowered: Vec<char>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub path: String,
    pub score: i32,
    pub positions: Vec<usize>,
}

impl Query {
    pub fn parse(input: &str) -> Result<Self, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("query must not be empty".to_owned());
        }
        Ok(Self {
            needle: trimmed.chars().collect(),
            lowered: trimmed.chars().flat_map(char::to_lowercase).collect(),
        })
    }

    /// Score one candidate path. Returns `None` when the query is not a
    /// subsequence of the candidate.
    pub fn score(&self, candidate: &str) -> Option<FuzzyMatch> {
        let path = Path::new(candidate);
        let file_name_start = path
            .file_name()
            .and_then(|name| candidate.rfind(name.to_str()?))
            .unwrap_or(0);

        let mut positions = Vec::with_capacity(self.needle.len());
        let mut cursor = 0usize;
        let mut score = 0i32;

        for (index, needle) in self.lowered.iter().enumerate() {
            let lowered: Vec<(usize, char)> = candidate.char_indices().skip(cursor).collect();
            let found = lowered
                .iter()
                .find(|(_, character)| character.to_lowercase().eq(std::iter::once(*needle)))?;
            let (byte, _) = *found;
            let char_index = candidate[..byte].chars().count();
            let boundary = char_index == 0
                || matches!(candidate.as_bytes().get(byte.wrapping_sub(1)), Some(b'/' | b'_' | b'-' | b'.'));
            let base = 16
                + if char_index == cursor { 18 } else { 0 }
                + if boundary { 24 } else { 0 }
                + if byte >= file_name_start { 10 } else { 0 };
            score += base;
            score -= (char_index.saturating_sub(cursor)) as i32 * 6;
            positions.push(byte);
            cursor = byte + self.needle[index].len_utf8();
        }

        Some(FuzzyMatch {
            path: candidate.to_owned(),
            score,
            positions,
        })
    }
}

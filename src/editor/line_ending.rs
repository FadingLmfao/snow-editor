//! Line-ending detection and newline normalisation.
//!
//! Documents keep text with LF endings internally; [`LineEnding`] records how
//! the file is written on disk (and how it should be saved). Normalisation to
//! LF happens once at every entry point — loading, pasting, replacing and
//! inserting text — so the buffer never has to reason about CRLF.

/// How a document's lines are terminated on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    /// Detect the dominant ending by counting CRLF and lone LF terminators.
    /// Lone CR line endings are normalized to LF; a tie resolves to LF.
    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut crlf = 0usize;
        let mut lf = 0usize;
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                crlf += 1;
                index += 2;
            } else {
                if bytes[index] == b'\n' {
                    lf += 1;
                }
                index += 1;
            }
        }
        if crlf > lf { Self::Crlf } else { Self::Lf }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

/// Convert every `\r\n` and lone `\r` in `text` to `\n`.
///
/// This is the LF normalisation that [`crate::editor::Document`] applies when
/// loading, pasting, inserting and replacing text. Kept here so detection and
/// normalisation stay together and no other module re-implements the rule.
pub(super) fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(character);
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ending_detection_uses_the_majority_not_any_crlf() {
        assert_eq!(LineEnding::detect("a\nb\nc\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\nc\r\n"), LineEnding::Crlf);
        assert_eq!(
            LineEnding::detect("a\r\nb\nc\nd\n"),
            LineEnding::Lf,
            "one stray CRLF must not rewrite an LF file"
        );
        assert_eq!(
            LineEnding::detect("a\nb\r\nc\r\n"),
            LineEnding::Crlf,
            "the CRLF majority wins"
        );
        assert_eq!(
            LineEnding::detect("a\r\nb\n"),
            LineEnding::Lf,
            "ties resolve to LF"
        );
        assert_eq!(LineEnding::detect("no newline"), LineEnding::Lf);
        assert_eq!(
            LineEnding::detect("a\rb\rc\r"),
            LineEnding::Lf,
            "lone CR endings normalise to LF"
        );
    }

    #[test]
    fn line_ending_detection() {
        assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::Crlf);
        assert_eq!(LineEnding::detect("no newline"), LineEnding::Lf);
        assert_eq!(LineEnding::Crlf.as_str(), "\r\n");
        assert_eq!(LineEnding::Lf.as_str(), "\n");
        assert_eq!(LineEnding::Lf.label(), "LF");
        assert_eq!(LineEnding::Crlf.label(), "CRLF");
    }

    #[test]
    fn normalize_newlines_converts_crlf_and_lone_cr_to_lf() {
        assert_eq!(normalize_newlines("a\r\nb\r\n"), "a\nb\n");
        assert_eq!(normalize_newlines("a\rb\rc"), "a\nb\nc");
        assert_eq!(normalize_newlines("a\r\nb\nc\rd"), "a\nb\nc\nd");
        assert_eq!(normalize_newlines("already\nlf"), "already\nlf");
        assert_eq!(normalize_newlines(""), "");
        assert_eq!(normalize_newlines("\r\r\n"), "\n\n");
        assert_eq!(normalize_newlines("café\r\n🦀"), "café\n🦀");
    }
}

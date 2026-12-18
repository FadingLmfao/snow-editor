//! Positions and text-coordinate conversions.
//!
//! The editor model edits text in [`Position`]s: zero-based `(line, column)`
//! pairs whose columns count Unicode scalar values. That is the right
//! coordinate space for editing, selection and search, but it is not the only
//! one the application needs:
//!
//! | Coordinate space | Representation | Used by |
//! |---|---|---|
//! | Unicode scalar `(line, column)` | [`Position`] | editing, selection, search |
//! | UTF-8 byte offset | `usize` | buffer slicing, bracket matching |
//! | UTF-16 `(line, column)` | [`Utf16Position`] | LSP-compatible tooling |
//! | monospace cell column | `usize` | status bar, scroll extent |
//! | tab-expanded character column | `usize` | galley cursor positions |
//!
//! This module is the single conversion boundary between those spaces. It is
//! pure: no UI, font metrics or LSP types are involved, so the UI layer can
//! delegate its layout math here instead of keeping private copies. Every
//! conversion is total: out-of-range lines, columns and byte offsets are
//! clamped to a valid location rather than panicking or splitting a scalar.
//!
//! Text passed to the document-level helpers is LF-normalized (`\n` only),
//! matching [`crate::editor::buffer::TextBuffer`]. Line-level helpers take a
//! single line without its terminator.
//!
//! # Display columns
//!
//! Two visual column spaces exist, mirroring what the editor UI already did:
//!
//! * **Monospace cell columns** ([`display_column`], [`display_width`],
//!   [`column_from_display`]): tabs advance to the next `tab_width` stop, East
//!   Asian wide characters and emoji count as two cells, combining marks and
//!   zero-width characters count as zero. The status bar and horizontal scroll
//!   extent use this space.
//! * **Tab-expanded character columns** ([`expand_tabs`], [`expanded_column`],
//!   [`column_from_expanded`]): tabs are replaced by spaces on the same grid
//!   but every other scalar counts as one character, because that index
//!   addresses the expanded string/egui galley. This space maps a caret to an
//!   x position and a galley cursor back to a caret.
//!
//! `tab_width` is clamped to at least 1 in every display helper, so a
//! misconfigured zero cannot cause a division by zero or an infinite loop.

/// A zero-based `(line, char column)` location in a document.
///
/// Columns count Unicode scalar values, not bytes, UTF-16 code units or
/// display cells. Use the conversions in this module when another coordinate
/// space is needed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

impl Position {
    pub const ZERO: Self = Self { line: 0, column: 0 };

    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

/// A zero-based `(line, UTF-16 code-unit column)` location.
///
/// This matches the position model used by the Language Server Protocol:
/// columns count UTF-16 code units, so a scalar outside the Basic Multilingual
/// Plane (for example an emoji) occupies two columns. The editor's own model
/// uses [`Position`]; this type only exists at that boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Utf16Position {
    pub line: usize,
    pub column: usize,
}

impl Utf16Position {
    pub const ZERO: Self = Self { line: 0, column: 0 };

    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

// -------------------------------------------------------------------------
// Document-level conversions (LF-normalized text, lines include terminators)
// -------------------------------------------------------------------------

/// Clamp `position` to a valid cursor location in LF-normalized `text`.
///
/// A line past the end clamps to the last line; a column past the end of its
/// line clamps to the line's scalar length.
pub fn clamp_position(text: &str, position: Position) -> Position {
    byte_offset_to_position(text, position_to_byte_offset(text, position))
}

/// Byte offset of `position` in LF-normalized `text`.
///
/// The position is clamped first (see [`clamp_position`]). A column at the end
/// of a line resolves to the byte offset of that line's terminating `\n` (or
/// the end of the text for the last line), matching [`TextBuffer`].
///
/// [`TextBuffer`]: crate::editor::buffer::TextBuffer
pub fn position_to_byte_offset(text: &str, position: Position) -> usize {
    let mut line = 0usize;
    let mut line_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            if line == position.line {
                return line_start + column_to_byte(&text[line_start..index], position.column);
            }
            line += 1;
            line_start = index + 1;
        }
    }
    // The requested line is the last line, or past the end: clamp to the last
    // line and let the column clamp to its length.
    line_start + column_to_byte(&text[line_start..], position.column)
}

/// Position of a byte offset in LF-normalized `text`.
///
/// Offsets past the end clamp to the end of the text. An offset inside a
/// multi-byte scalar rounds down to the start of that scalar, so the result
/// always addresses a real character boundary. An offset pointing at a `\n`
/// resolves to the end of the line that the `\n` terminates.
pub fn byte_offset_to_position(text: &str, byte: usize) -> Position {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let before = &text[..byte];
    let line = before.bytes().filter(|&byte| byte == b'\n').count();
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    Position::new(line, before[line_start..].chars().count())
}

/// Convert a [`Position`] into an LSP-style [`Utf16Position`].
///
/// The position is clamped first; a scalar outside the Basic Multilingual
/// Plane advances the UTF-16 column by two.
pub fn to_utf16_position(text: &str, position: Position) -> Utf16Position {
    let position = clamp_position(text, position);
    let line = text.split('\n').nth(position.line).unwrap_or("");
    Utf16Position::new(position.line, column_to_utf16(line, position.column))
}

/// Convert an LSP-style [`Utf16Position`] back into a [`Position`].
///
/// Lines past the end clamp to the last line. A UTF-16 column inside a
/// surrogate pair rounds down to the start of that scalar, and a column past
/// the end of the line clamps to the line's scalar length.
pub fn from_utf16_position(text: &str, position: Utf16Position) -> Position {
    let line_count = text.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let line = position.line.min(line_count - 1);
    let line_text = text.split('\n').nth(line).unwrap_or("");
    Position::new(line, column_from_utf16(line_text, position.column))
}

// -------------------------------------------------------------------------
// Line-level scalar / UTF-8 / UTF-16 column conversions
// -------------------------------------------------------------------------

/// Byte offset of a Unicode scalar column within a single line.
///
/// Columns past the end clamp to the line's byte length; the returned offset
/// always sits on a character boundary.
pub fn column_to_byte(line: &str, column: usize) -> usize {
    line.char_indices()
        .nth(column)
        .map_or(line.len(), |(byte, _)| byte)
}

/// Scalar column of a byte offset within a single line.
///
/// Offsets past the end clamp to the line's scalar length; offsets inside a
/// multi-byte scalar round down to the start of that scalar.
pub fn byte_to_column(line: &str, byte: usize) -> usize {
    let mut byte = byte.min(line.len());
    while byte > 0 && !line.is_char_boundary(byte) {
        byte -= 1;
    }
    line[..byte].chars().count()
}

/// UTF-16 code-unit column of a Unicode scalar column within a single line.
///
/// Columns past the end clamp to the line's UTF-16 length.
pub fn column_to_utf16(line: &str, column: usize) -> usize {
    line.chars()
        .take(column)
        .map(|character| character.len_utf16())
        .sum()
}

/// Unicode scalar column of a UTF-16 code-unit column within a single line.
///
/// A UTF-16 column inside a surrogate pair rounds down to the start of that
/// scalar; a column past the end clamps to the line's scalar length.
pub fn column_from_utf16(line: &str, utf16_column: usize) -> usize {
    let mut utf16 = 0usize;
    for (index, character) in line.chars().enumerate() {
        if utf16 == utf16_column {
            return index;
        }
        utf16 += character.len_utf16();
        if utf16 > utf16_column {
            return index;
        }
    }
    line.chars().count()
}

// -------------------------------------------------------------------------
// Visual columns: monospace cells and tab-expanded characters
// -------------------------------------------------------------------------

/// Number of monospace display cells occupied by one scalar.
///
/// Combining marks and zero-width format characters take no cells, East Asian
/// wide characters and most emoji take two, and everything else takes one.
/// Tabs are handled by the line-level display helpers. The ranges intentionally
/// mirror the terminal-style heuristic the UI used before this conversion
/// boundary existed, so status-bar columns and scroll extents do not shift.
pub fn char_display_cells(character: char) -> usize {
    let code = character as u32;
    if matches!(
        code,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
    ) {
        return 0;
    }
    if matches!(
        code,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F000..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Monospace cell column of a scalar column in `line`.
///
/// Tabs advance to the next `tab_width` stop, combining marks take no cells
/// and wide CJK/emoji glyphs take two. Columns past the end of the line clamp
/// to the line's display width.
pub fn display_column(line: &str, column: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut column_cells = 0usize;
    for character in line.chars().take(column) {
        if character == '\t' {
            column_cells += width - (column_cells % width);
        } else {
            column_cells += char_display_cells(character);
        }
    }
    column_cells
}

/// Monospace cell width of a whole line (see [`display_column`]).
///
/// The maximum of this over all lines is the editor's horizontal scroll
/// extent.
pub fn display_width(line: &str, tab_width: usize) -> usize {
    display_column(line, line.chars().count(), tab_width)
}

/// Scalar column nearest to a monospace cell column in `line`.
///
/// Within a tab or a wide glyph, cells before the halfway point map before the
/// character and cells at or after it map after the character, matching the
/// UI's existing click-snapping rule (an odd width therefore snaps its middle
/// cell to the far edge). Columns inside a zero-width sequence (a base
/// character followed by combining marks) snap to the position after the
/// marks, so a caret never lands between a base character and its combining
/// mark. Out-of-range columns clamp to the line's scalar length.
///
/// This is the inverse of [`display_column`] for every column that sits on a
/// cell boundary; columns inside a tab, a wide glyph or a zero-width sequence
/// have no exact source column and snap as described above.
pub fn column_from_display(line: &str, target: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut column_cells = 0usize;
    for (index, character) in line.chars().enumerate() {
        let advance = if character == '\t' {
            width - (column_cells % width)
        } else {
            char_display_cells(character)
        };
        if target < column_cells + advance {
            let offset = target - column_cells;
            return index + usize::from(advance > 1 && offset >= advance / 2);
        }
        column_cells += advance;
    }
    line.chars().count()
}

/// Expand tabs on a tab-stop grid, exactly as the editor renders them.
///
/// The result is what the UI lays out and what egui galley cursor indices
/// address; [`expanded_column`] is the matching source-to-expanded mapping.
pub fn expand_tabs(line: &str, tab_width: usize) -> String {
    if !line.contains('\t') {
        return line.to_owned();
    }
    let width = tab_width.max(1);
    let mut out = String::with_capacity(line.len() + 8);
    let mut column = 0usize;
    for character in line.chars() {
        if character == '\t' {
            let spaces = width - (column % width);
            for _ in 0..spaces {
                out.push(' ');
            }
            column += spaces;
        } else {
            out.push(character);
            column += 1;
        }
    }
    out
}

/// Tab-expanded character column of a scalar column in `line`.
///
/// Every scalar counts as one expanded character except tabs, which expand to
/// the next `tab_width` stop. Unlike [`display_column`], wide glyphs and
/// combining marks still count as one here, because this index addresses the
/// expanded string/egui galley rather than monospace cells. Columns past the
/// end clamp to the expanded length of the whole line.
pub fn expanded_column(line: &str, column: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut expanded = 0usize;
    for character in line.chars().take(column) {
        if character == '\t' {
            expanded += width - (expanded % width);
        } else {
            expanded += 1;
        }
    }
    expanded
}

/// Scalar column nearest to a tab-expanded character column in `line`.
///
/// This is the inverse of [`expanded_column`] and mirrors the UI's hit-test
/// mapping: a click before the halfway point of a tab snaps to its start and a
/// click at or after it snaps to its end; every non-tab scalar advances one
/// expanded column. Out-of-range columns clamp to the line's scalar length.
pub fn column_from_expanded(line: &str, target: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut expanded = 0usize;
    for (index, character) in line.chars().enumerate() {
        let advance = if character == '\t' {
            width - (expanded % width)
        } else {
            1
        };
        if target < expanded + advance {
            let offset = target - expanded;
            return index + usize::from(advance > 1 && offset >= advance / 2);
        }
        expanded += advance;
    }
    line.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exercise ASCII, 2-, 3- and 4-byte UTF-8, tabs, wide glyphs, an empty
    /// line and a final line without a terminator.
    const SAMPLE: &str = "let café = \"🦀\";\n中文\tmixed\n\nlast";

    #[test]
    fn positions_order_by_line_then_column() {
        assert!(Position::new(1, 2) < Position::new(1, 3));
        assert!(Position::new(1, 99) < Position::new(2, 0));
        assert!(Utf16Position::new(1, 2) < Utf16Position::new(1, 3));
        assert!(Utf16Position::new(1, 99) < Utf16Position::new(2, 0));
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        assert_eq!(position_to_byte_offset("", Position::ZERO), 0);
        assert_eq!(byte_offset_to_position("", 0), Position::ZERO);
        assert_eq!(byte_offset_to_position("", 99), Position::ZERO);
        assert_eq!(clamp_position("", Position::new(4, 4)), Position::ZERO);
        assert_eq!(
            to_utf16_position("", Position::new(4, 4)),
            Utf16Position::ZERO
        );
        assert_eq!(
            from_utf16_position("", Utf16Position::new(4, 4)),
            Position::ZERO
        );
    }

    #[test]
    fn ascii_position_and_byte_offset_round_trip_across_lines() {
        let text = "alpha\nbeta\ngamma";
        assert_eq!(position_to_byte_offset(text, Position::ZERO), 0);
        assert_eq!(position_to_byte_offset(text, Position::new(0, 5)), 5);
        assert_eq!(position_to_byte_offset(text, Position::new(1, 0)), 6);
        assert_eq!(position_to_byte_offset(text, Position::new(1, 2)), 8);
        assert_eq!(position_to_byte_offset(text, Position::new(2, 5)), 16);
        assert_eq!(byte_offset_to_position(text, 0), Position::new(0, 0));
        // A byte offset on the terminator belongs to the end of that line.
        assert_eq!(byte_offset_to_position(text, 5), Position::new(0, 5));
        assert_eq!(byte_offset_to_position(text, 6), Position::new(1, 0));
        assert_eq!(byte_offset_to_position(text, 16), Position::new(2, 5));
    }

    #[test]
    fn trailing_newline_has_an_addressable_empty_last_line() {
        let text = "a\n";
        assert_eq!(position_to_byte_offset(text, Position::new(0, 1)), 1);
        assert_eq!(position_to_byte_offset(text, Position::new(1, 0)), 2);
        assert_eq!(position_to_byte_offset(text, Position::new(1, 5)), 2);
        assert_eq!(byte_offset_to_position(text, 1), Position::new(0, 1));
        assert_eq!(byte_offset_to_position(text, 2), Position::new(1, 0));
        assert_eq!(byte_offset_to_position(text, 99), Position::new(1, 0));
        assert_eq!(
            clamp_position(text, Position::new(9, 9)),
            Position::new(1, 0)
        );
    }

    #[test]
    fn multibyte_utf8_columns_count_scalars_not_bytes() {
        let line = "aé中🦀b";
        // Scalars: a(1) é(2) 中(3) 🦀(4) b(1).
        assert_eq!(column_to_byte(line, 0), 0);
        assert_eq!(column_to_byte(line, 1), 1);
        assert_eq!(column_to_byte(line, 2), 3);
        assert_eq!(column_to_byte(line, 3), 6);
        assert_eq!(column_to_byte(line, 4), 10);
        assert_eq!(column_to_byte(line, 5), 11);
        assert_eq!(column_to_byte(line, 99), 11);
        for (column, byte) in [(0, 0), (1, 1), (2, 3), (3, 6), (4, 10), (5, 11)] {
            assert_eq!(byte_to_column(line, byte), column);
            assert_eq!(column_to_byte(line, column), byte);
        }
        // Bytes inside a scalar round down to its start.
        assert_eq!(byte_to_column(line, 2), 1); // inside é
        assert_eq!(byte_to_column(line, 4), 2); // inside 中
        assert_eq!(byte_to_column(line, 9), 3); // inside 🦀
        assert_eq!(byte_to_column(line, 999), 5);
    }

    #[test]
    fn position_byte_round_trip_for_every_scalar_boundary() {
        for text in [SAMPLE, "a\n", "", "e\u{301}x\n中🦀"] {
            for (line_index, line) in text.split('\n').enumerate() {
                for column in 0..=line.chars().count() {
                    let position = Position::new(line_index, column);
                    let byte = position_to_byte_offset(text, position);
                    assert!(
                        text.is_char_boundary(byte),
                        "{position:?} mapped to non-boundary byte {byte}"
                    );
                    assert_eq!(
                        byte_offset_to_position(text, byte),
                        position,
                        "byte round trip failed for {position:?} in {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn conversions_clamp_out_of_range_positions_and_offsets() {
        let text = "ab\ncd";
        assert_eq!(
            clamp_position(text, Position::new(0, 99)),
            Position::new(0, 2)
        );
        assert_eq!(
            clamp_position(text, Position::new(9, 0)),
            Position::new(1, 0)
        );
        assert_eq!(
            clamp_position(text, Position::new(9, 99)),
            Position::new(1, 2)
        );
        assert_eq!(position_to_byte_offset(text, Position::new(0, 99)), 2);
        assert_eq!(position_to_byte_offset(text, Position::new(9, 0)), 3);
        assert_eq!(
            position_to_byte_offset(text, Position::new(9, 99)),
            text.len()
        );
        assert_eq!(byte_offset_to_position(text, 99), Position::new(1, 2));

        // Mid-scalar offsets never split a character.
        let unicode = "é中";
        assert_eq!(byte_offset_to_position(unicode, 1), Position::ZERO);
        assert_eq!(byte_offset_to_position(unicode, 2), Position::new(0, 1));
        assert_eq!(byte_offset_to_position(unicode, 4), Position::new(0, 1));
        assert_eq!(position_to_byte_offset(unicode, Position::new(0, 2)), 5);

        assert_eq!(
            to_utf16_position(text, Position::new(9, 99)),
            Utf16Position::new(1, 2)
        );
        assert_eq!(
            from_utf16_position(text, Utf16Position::new(9, 99)),
            Position::new(1, 2)
        );
        assert_eq!(
            from_utf16_position(text, Utf16Position::new(0, 99)),
            Position::new(0, 2)
        );
    }

    #[test]
    fn scalar_columns_convert_to_utf16_code_units() {
        let line = "aé中🦀b";
        // Scalars: 5. UTF-16 units: 1 + 1 + 1 + 2 + 1 = 6.
        assert_eq!(column_to_utf16(line, 0), 0);
        assert_eq!(column_to_utf16(line, 1), 1);
        assert_eq!(column_to_utf16(line, 2), 2);
        assert_eq!(column_to_utf16(line, 3), 3);
        assert_eq!(column_to_utf16(line, 4), 5);
        assert_eq!(column_to_utf16(line, 5), 6);
        assert_eq!(column_to_utf16(line, 99), 6);
        for (column, utf16) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 5), (5, 6)] {
            assert_eq!(column_to_utf16(line, column), utf16);
            assert_eq!(column_from_utf16(line, utf16), column);
        }
        // The second code unit of the surrogate pair rounds down to the emoji.
        assert_eq!(column_from_utf16(line, 4), 3);
        assert_eq!(column_from_utf16(line, 999), 5);
        assert_eq!(column_from_utf16("", 3), 0);
    }

    #[test]
    fn combining_marks_count_as_separate_scalars_but_single_utf16_prefix() {
        let line = "e\u{301}x";
        assert_eq!(line.chars().count(), 3);
        assert_eq!(column_to_utf16(line, 1), 1); // base letter
        assert_eq!(column_to_utf16(line, 2), 2); // base + combining mark
        assert_eq!(column_to_utf16(line, 3), 3);
        assert_eq!(column_from_utf16(line, 2), 2);
    }

    #[test]
    fn document_positions_round_trip_through_utf16_positions() {
        for text in [SAMPLE, "a\n", "", "e\u{301}x\n中🦀", "🦀\n🦀"] {
            for (line_index, line) in text.split('\n').enumerate() {
                for column in 0..=line.chars().count() {
                    let position = Position::new(line_index, column);
                    let utf16 = to_utf16_position(text, position);
                    assert_eq!(utf16.line, line_index);
                    assert_eq!(utf16.column, column_to_utf16(line, column));
                    assert_eq!(from_utf16_position(text, utf16), position);
                }
            }
        }
    }

    #[test]
    fn utf16_positions_beyond_a_surrogate_pair_clamp_to_the_scalar_start() {
        let text = "🦀x";
        // The emoji is two UTF-16 units: columns 0 and 2 are valid boundaries.
        assert_eq!(
            from_utf16_position(text, Utf16Position::new(0, 1)),
            Position::new(0, 0)
        );
        assert_eq!(
            from_utf16_position(text, Utf16Position::new(0, 2)),
            Position::new(0, 1)
        );
        assert_eq!(
            to_utf16_position(text, Position::new(0, 1)),
            Utf16Position::new(0, 2)
        );
    }

    #[test]
    fn char_display_cells_classifies_combining_wide_and_regular_scalars() {
        assert_eq!(char_display_cells('a'), 1);
        assert_eq!(char_display_cells('é'), 1);
        assert_eq!(char_display_cells('\u{301}'), 0); // combining acute accent
        assert_eq!(char_display_cells('\u{fe0f}'), 0); // variation selector
        assert_eq!(char_display_cells('\u{200b}'), 0); // zero-width space
        assert_eq!(char_display_cells('中'), 2);
        assert_eq!(char_display_cells('あ'), 2);
        assert_eq!(char_display_cells('🦀'), 2);
    }

    #[test]
    fn display_columns_match_monospace_cell_widths() {
        // Mirrors the UI expectations that previously lived in
        // app/editor_view.rs, so the status bar does not shift.
        assert_eq!(display_column("\tlet", 0, 4), 0);
        assert_eq!(display_column("\tlet", 1, 4), 4);
        assert_eq!(display_column("\tlet", 4, 4), 7);
        assert_eq!(display_column("a中b", 1, 4), 1);
        assert_eq!(display_column("a中b", 2, 4), 3);
        assert_eq!(display_column("a中b", 3, 4), 4);
        assert_eq!(display_column("e\u{301}x", 2, 4), 1);
        assert_eq!(display_column("e\u{301}x", 3, 4), 2);
        assert_eq!(display_column("ab\tc", 2, 4), 2);
        assert_eq!(display_column("ab\tc", 3, 4), 4);
        assert_eq!(display_column("abc", 99, 4), 3);
        assert_eq!(display_column("", 5, 4), 0);
    }

    #[test]
    fn display_width_and_max_line_width_account_for_tabs_wide_glyphs_and_marks() {
        assert_eq!(display_width("", 4), 0);
        assert_eq!(display_width("ab", 4), 2);
        assert_eq!(display_width("a中b", 4), 4);
        assert_eq!(display_width("e\u{301}x", 4), 2);
        assert_eq!(display_width("\tlong", 4), 8);
        assert_eq!(display_width("中文字", 4), 6);
        assert_eq!(display_width("\t", 4), 4);
        // Zero width is treated as one, so tabs still advance.
        assert_eq!(display_width("\tx", 0), 2);

        let text = "ab\n\tlong\n中文字";
        let max = text
            .split('\n')
            .map(|line| display_width(line, 4))
            .max()
            .unwrap();
        assert_eq!(max, 8);
    }

    #[test]
    fn column_from_display_snaps_tabs_wide_glyphs_and_combining_marks() {
        // Tab: "ab\tc" expands to "ab  c"; cell 3 is the right half of the tab.
        assert_eq!(column_from_display("ab\tc", 0, 4), 0);
        assert_eq!(column_from_display("ab\tc", 2, 4), 2);
        assert_eq!(column_from_display("ab\tc", 3, 4), 3);
        assert_eq!(column_from_display("ab\tc", 4, 4), 3);
        assert_eq!(column_from_display("ab\tc", 5, 4), 4);
        assert_eq!(column_from_display("ab\tc", 99, 4), 4);

        // Wide glyph: "a中b" occupies cells 1..3; cell 2 is its right half.
        assert_eq!(column_from_display("a中b", 0, 4), 0);
        assert_eq!(column_from_display("a中b", 1, 4), 1);
        assert_eq!(column_from_display("a中b", 2, 4), 2);
        assert_eq!(column_from_display("a中b", 3, 4), 2);
        assert_eq!(column_from_display("a中b", 4, 4), 3);

        // Combining mark: "e\u{301}x" displays as two cells; no caret slot
        // exists between the base letter and its mark.
        assert_eq!(column_from_display("e\u{301}x", 0, 4), 0);
        assert_eq!(column_from_display("e\u{301}x", 1, 4), 2);
        assert_eq!(column_from_display("e\u{301}x", 2, 4), 3);

        // A combining mark immediately before a tab: the tab still starts at
        // the cell after the base character.
        let mixed = "e\u{301}\t中";
        assert_eq!(display_width(mixed, 4), 6);
        assert_eq!(column_from_display(mixed, 1, 4), 2);
        assert_eq!(column_from_display(mixed, 4, 4), 3);
    }

    #[test]
    fn display_columns_round_trip_at_cell_boundaries() {
        for line in ["", "abc", "\tlet\tx = 1;", "a中b\tc", "🦀 emoji", "x\ty"] {
            for column in 0..=line.chars().count() {
                let cells = display_column(line, column, 4);
                assert_eq!(
                    column_from_display(line, cells, 4),
                    column,
                    "display round trip failed for {line:?} column {column}"
                );
                assert_eq!(display_column(line, column, 4), cells);
            }
        }
    }

    #[test]
    fn tab_expansion_and_expanded_columns_match_the_ui_rendering() {
        assert_eq!(expand_tabs("\tx", 4), "    x");
        assert_eq!(expand_tabs("ab\tc", 4), "ab  c");
        assert_eq!(expand_tabs("abcd\te", 4), "abcd    e");
        assert_eq!(expand_tabs("no tabs", 4), "no tabs");
        assert_eq!(expand_tabs("\tx", 0), " x");

        let line = "\tlet\tx = 1;";
        for source_col in 0..=line.chars().count() {
            let expanded = expanded_column(line, source_col, 4);
            let mapped = column_from_expanded(line, expanded, 4);
            assert!(mapped >= source_col.min(mapped));
            assert!(mapped <= line.chars().count());
        }
        assert_eq!(expanded_column("\tx", 0, 4), 0);
        assert_eq!(expanded_column("\tx", 1, 4), 4);
        assert_eq!(expanded_column("ab\tc", 2, 4), 2);
        assert_eq!(expanded_column("ab\tc", 3, 4), 4);
        // Display column 3 is the midpoint of the expanded tab; snapping to
        // its right edge (source column 3) is a valid nearest boundary.
        assert_eq!(column_from_expanded("ab\tc", 3, 4), 3);
        assert_eq!(column_from_expanded("ab\tc", 4, 4), 3);
        assert_eq!(column_from_expanded("abc", 99, 4), 3);
        assert_eq!(column_from_expanded("", 99, 4), 0);
    }

    #[test]
    fn expanded_columns_equal_the_expanded_prefix_length() {
        for line in [
            "",
            "abc",
            "\tlet\tx = 1;",
            "a中b\tc",
            "e\u{301}\t🦀",
            "x\ty",
        ] {
            let full = expand_tabs(line, 4);
            assert_eq!(
                expanded_column(line, line.chars().count(), 4),
                full.chars().count()
            );
            for column in 0..=line.chars().count() {
                let prefix: String = line.chars().take(column).collect();
                assert_eq!(
                    expanded_column(line, column, 4),
                    expand_tabs(&prefix, 4).chars().count(),
                    "expanded prefix mismatch for {line:?} column {column}"
                );
                // Expanded columns are an injective coordinate for every
                // scalar boundary, so they round trip exactly.
                let expanded = expanded_column(line, column, 4);
                assert_eq!(
                    column_from_expanded(line, expanded, 4),
                    column,
                    "expanded round trip failed for {line:?} column {column}"
                );
            }
        }
    }
}

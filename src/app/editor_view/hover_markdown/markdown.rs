//! Pure markdown subset parser for hover documentation.
//!
//! Hover markdown is parsed into [`MarkdownBlock`]s and inline [`InlineSpan`]s
//! without touching egui, so the parsing rules (headings, bullet lists, fenced
//! code, rules, inline code/bold/links, HTML tag stripping) can be unit-tested
//! in isolation from galley layout. `super` turns the blocks into galleys and
//! paints them.

const MAX_INLINE_DEPTH: usize = 6;

// -------------------------------------------------------------------------
// Markdown subset
// -------------------------------------------------------------------------

/// Block-level markdown recognised in hover documentation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MarkdownBlock {
    Heading {
        level: usize,
        text: String,
    },
    Paragraph {
        text: String,
    },
    Bullet {
        indent: usize,
        text: String,
    },
    Code {
        language: Option<String>,
        text: String,
    },
    Rule,
}

/// Split hover markdown into headings, paragraphs, bullet items, fenced code
/// blocks and horizontal rules. Consecutive plain lines are soft-wrapped into a
/// single paragraph; blank lines separate blocks. Anything unrecognised stays
/// prose, so plain-text hover content renders unchanged.
pub(super) fn parse_markdown(source: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = source.lines().collect();
    let mut index = 0usize;
    let mut paragraph: Option<String> = None;

    fn flush(paragraph: &mut Option<String>, blocks: &mut Vec<MarkdownBlock>) {
        if let Some(text) = paragraph.take() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                blocks.push(MarkdownBlock::Paragraph {
                    text: trimmed.to_owned(),
                });
            }
        }
    }

    while index < lines.len() {
        let line = lines[index].trim_end();
        let lead = line.trim_start();
        index += 1;

        // Fenced code block: collect until the closing fence or EOF. Leading
        // whitespace inside the block is preserved; only trailing spaces go.
        if let Some(fence) = lead.strip_prefix("```") {
            flush(&mut paragraph, &mut blocks);
            let language = fence
                .split_whitespace()
                .next()
                .filter(|language| !language.is_empty())
                .map(str::to_owned);
            let mut code = String::new();
            while index < lines.len() {
                let code_line = lines[index];
                index += 1;
                if code_line.trim_start().starts_with("```") {
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(code_line);
            }
            blocks.push(MarkdownBlock::Code {
                language,
                text: code,
            });
            continue;
        }
        if lead.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        if is_rule(lead) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(MarkdownBlock::Rule);
            continue;
        }
        if let Some((level, text)) = parse_heading(lead) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(MarkdownBlock::Heading {
                level,
                text: text.to_owned(),
            });
            continue;
        }
        if let Some((indent, text)) = parse_bullet(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(MarkdownBlock::Bullet {
                indent,
                text: text.to_owned(),
            });
            continue;
        }
        match &mut paragraph {
            Some(existing) => {
                existing.push(' ');
                existing.push_str(lead);
            }
            None => paragraph = Some(lead.to_owned()),
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn is_rule(text: &str) -> bool {
    let compact: String = text
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    if compact.len() < 3 {
        return false;
    }
    compact.chars().all(|character| character == '-')
        || compact.chars().all(|character| character == '*')
        || compact.chars().all(|character| character == '_')
}

fn parse_heading(text: &str) -> Option<(usize, &str)> {
    let level = text
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = text[level..].strip_prefix(' ')?;
    Some((level, rest.trim()))
}

fn parse_bullet(line: &str) -> Option<(usize, &str)> {
    let indent_spaces = line
        .chars()
        .take_while(|character| *character == ' ' || *character == '\t')
        .map(|character| if character == '\t' { 4 } else { 1 })
        .sum::<usize>();
    let rest = line.trim_start();
    let mut chars = rest.chars();
    let marker = chars.next()?;
    if !matches!(marker, '-' | '*' | '+') {
        return None;
    }
    let after = chars.as_str();
    if !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let text = after.trim_start();
    if text.is_empty() {
        return None;
    }
    Some((indent_spaces / 2, text))
}

// -------------------------------------------------------------------------
// Inline markdown subset
// -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineStyle {
    Plain,
    Bold,
    Code,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InlineSpan {
    pub(super) style: InlineStyle,
    pub(super) text: String,
}

/// Parse inline markdown into styled runs: `` `code` ``, `**bold**`/`__bold__`,
/// `[links](url)` (rendered as their text), autolinks and raw HTML tags. Styles
/// not worth supporting in a small hover card (single `*`/`_` emphasis) stay
/// literal so identifiers with underscores are never mangled.
pub(super) fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    parse_inline_into(text, false, 0, &mut spans);
    spans
}

fn plain_inline_text(text: &str) -> String {
    parse_inline(text)
        .into_iter()
        .map(|span| span.text)
        .collect()
}

fn flush_plain(plain: &mut String, bold: bool, out: &mut Vec<InlineSpan>) {
    if !plain.is_empty() {
        out.push(InlineSpan {
            style: if bold {
                InlineStyle::Bold
            } else {
                InlineStyle::Plain
            },
            text: std::mem::take(plain),
        });
    }
}

fn parse_inline_into(text: &str, bold: bool, depth: usize, out: &mut Vec<InlineSpan>) {
    let mut plain = String::new();
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        match ch {
            '\\' => {
                let mut chars = rest.chars();
                chars.next();
                if let Some(escaped) = chars.next() {
                    plain.push(escaped);
                    index += 1 + escaped.len_utf8();
                } else {
                    plain.push('\\');
                    index += 1;
                }
            }
            '`' => {
                if let Some(close) = rest[1..].find('`') {
                    let code = &rest[1..1 + close];
                    if !code.is_empty() {
                        flush_plain(&mut plain, bold, out);
                        out.push(InlineSpan {
                            style: InlineStyle::Code,
                            text: code.to_owned(),
                        });
                        index += 1 + close + 1;
                        continue;
                    }
                }
                plain.push('`');
                index += 1;
            }
            '*' | '_' if depth < MAX_INLINE_DEPTH => {
                let marker = if ch == '*' { "**" } else { "__" };
                let opening_ok = ch == '*'
                    || text[..index]
                        .chars()
                        .next_back()
                        .is_none_or(|previous| !previous.is_alphanumeric());
                if opening_ok
                    && rest.starts_with(marker)
                    && let Some(close) = find_closing_bold(rest, marker)
                {
                    let inner = &rest[2..2 + close];
                    if !inner.is_empty() {
                        flush_plain(&mut plain, bold, out);
                        parse_inline_into(inner, true, depth + 1, out);
                        index += 2 + close + 2;
                        continue;
                    }
                }
                plain.push(ch);
                index += ch.len_utf8();
            }
            '!' if rest.starts_with("![") => {
                if let Some((label, consumed)) = parse_link(&rest[1..]) {
                    flush_plain(&mut plain, bold, out);
                    if !label.is_empty() {
                        out.push(InlineSpan {
                            style: InlineStyle::Link,
                            text: label,
                        });
                    }
                    index += 1 + consumed;
                } else {
                    plain.push('!');
                    index += 1;
                }
            }
            '[' => {
                if let Some((label, consumed)) = parse_link(rest) {
                    flush_plain(&mut plain, bold, out);
                    if !label.is_empty() {
                        out.push(InlineSpan {
                            style: InlineStyle::Link,
                            text: label,
                        });
                    }
                    index += consumed;
                } else {
                    plain.push('[');
                    index += 1;
                }
            }
            '<' => {
                if let Some(gt) = rest.find('>') {
                    let inner = &rest[1..gt];
                    if inner.starts_with("http://")
                        || inner.starts_with("https://")
                        || inner.starts_with("mailto:")
                    {
                        flush_plain(&mut plain, bold, out);
                        out.push(InlineSpan {
                            style: InlineStyle::Link,
                            text: inner.to_owned(),
                        });
                        index += gt + 1;
                        continue;
                    }
                    if is_html_tag(inner) {
                        index += gt + 1;
                        continue;
                    }
                }
                plain.push('<');
                index += 1;
            }
            _ => {
                plain.push(ch);
                index += ch.len_utf8();
            }
        }
    }
    flush_plain(&mut plain, bold, out);
}

fn find_closing_bold(rest: &str, marker: &str) -> Option<usize> {
    let body = &rest[2..];
    let mut offset = 0usize;
    while let Some(found) = body[offset..].find(marker) {
        let position = offset + found;
        let escaped = position > 0 && body.as_bytes().get(position - 1) == Some(&b'\\');
        // Underscore emphasis must not end inside a word (`foo__bar__baz`
        // stays literal); the opening boundary is checked by the caller.
        let boundary_ok = marker == "**"
            || body[position + marker.len()..]
                .chars()
                .next()
                .is_none_or(|character| !character.is_alphanumeric());
        if !escaped && boundary_ok && position > 0 {
            return Some(position);
        }
        offset = position + marker.len();
    }
    None
}

/// Parse `[label](url)` at the start of `rest`. Returns the flattened label text
/// and the bytes consumed from `rest`.
fn parse_link(rest: &str) -> Option<(String, usize)> {
    let inner = rest.strip_prefix('[')?;
    let mut escaped = false;
    let mut depth = 1usize;
    let mut close = None;
    for (offset, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let label_raw = &inner[..close];
    let after = inner[close + 1..].strip_prefix('(')?;
    let end = after.find(')')?;
    let label = plain_inline_text(label_raw);
    // `[` + label + `]` + `(` + url + `)`.
    Some((label, close + end + 4))
}

fn is_html_tag(inner: &str) -> bool {
    match inner.chars().next() {
        Some(first) => first.is_ascii_alphabetic() || matches!(first, '/' | '!' | '?'),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_parser_handles_headings_lists_fences_rules_and_paragraphs() {
        let source = "# Title\nSome **bold** text\ncontinues here.\n\n- first\n  - nested\n- second\n\n---\n\n```rust\nfn main() {}\n```\n";
        let blocks = parse_markdown(source);
        assert_eq!(
            blocks,
            vec![
                MarkdownBlock::Heading {
                    level: 1,
                    text: "Title".to_owned(),
                },
                MarkdownBlock::Paragraph {
                    text: "Some **bold** text continues here.".to_owned(),
                },
                MarkdownBlock::Bullet {
                    indent: 0,
                    text: "first".to_owned(),
                },
                MarkdownBlock::Bullet {
                    indent: 1,
                    text: "nested".to_owned(),
                },
                MarkdownBlock::Bullet {
                    indent: 0,
                    text: "second".to_owned(),
                },
                MarkdownBlock::Rule,
                MarkdownBlock::Code {
                    language: Some("rust".to_owned()),
                    text: "fn main() {}".to_owned(),
                },
            ]
        );

        // Unclosed fence still produces a code block; plain text stays a paragraph.
        assert_eq!(
            parse_markdown("```\nlet x = 1;"),
            vec![MarkdownBlock::Code {
                language: None,
                text: "let x = 1;".to_owned(),
            }]
        );
        assert_eq!(
            parse_markdown("just text\nmore text"),
            vec![MarkdownBlock::Paragraph {
                text: "just text more text".to_owned(),
            }]
        );
        // `**bold**` at line start is prose, not a bullet; `#hashtag` is not a
        // heading; `*`/`+` and indented markers are bullets; `***`/`___` are rules.
        assert_eq!(
            parse_markdown("**bold start**"),
            vec![MarkdownBlock::Paragraph {
                text: "**bold start**".to_owned(),
            }]
        );
        assert_eq!(
            parse_markdown("#hashtag"),
            vec![MarkdownBlock::Paragraph {
                text: "#hashtag".to_owned(),
            }]
        );
        assert_eq!(
            parse_markdown("* star\n+ plus\n    - deep"),
            vec![
                MarkdownBlock::Bullet {
                    indent: 0,
                    text: "star".to_owned(),
                },
                MarkdownBlock::Bullet {
                    indent: 0,
                    text: "plus".to_owned(),
                },
                MarkdownBlock::Bullet {
                    indent: 2,
                    text: "deep".to_owned(),
                },
            ]
        );
        assert_eq!(
            parse_markdown("***\n___\n- - -"),
            vec![
                MarkdownBlock::Rule,
                MarkdownBlock::Rule,
                MarkdownBlock::Rule,
            ]
        );
        assert_eq!(parse_markdown(""), Vec::<MarkdownBlock>::new());
    }

    fn text_spans(spans: Vec<InlineSpan>) -> Vec<(InlineStyle, String)> {
        spans
            .into_iter()
            .map(|span| (span.style, span.text))
            .collect()
    }

    #[test]
    fn inline_markdown_styles_code_bold_links_and_strips_html() {
        assert_eq!(
            text_spans(parse_inline("a **b** c")),
            vec![
                (InlineStyle::Plain, "a ".to_owned()),
                (InlineStyle::Bold, "b".to_owned()),
                (InlineStyle::Plain, " c".to_owned()),
            ]
        );
        assert_eq!(
            text_spans(parse_inline("a __b__ c")),
            vec![
                (InlineStyle::Plain, "a ".to_owned()),
                (InlineStyle::Bold, "b".to_owned()),
                (InlineStyle::Plain, " c".to_owned()),
            ]
        );
        assert_eq!(
            text_spans(parse_inline("a `b` c")),
            vec![
                (InlineStyle::Plain, "a ".to_owned()),
                (InlineStyle::Code, "b".to_owned()),
                (InlineStyle::Plain, " c".to_owned()),
            ]
        );
        // Links render as their text; the URL is dropped.
        assert_eq!(
            text_spans(parse_inline("see [the docs](https://x.y/z) now")),
            vec![
                (InlineStyle::Plain, "see ".to_owned()),
                (InlineStyle::Link, "the docs".to_owned()),
                (InlineStyle::Plain, " now".to_owned()),
            ]
        );
        // Autolinks are kept as link text; raw HTML tags disappear.
        assert_eq!(
            text_spans(parse_inline("<https://example.com>")),
            vec![(InlineStyle::Link, "https://example.com".to_owned())]
        );
        assert_eq!(
            text_spans(parse_inline("<b>raw</b> text")),
            vec![(InlineStyle::Plain, "raw text".to_owned())]
        );
        // Bold may contain inline code; nested formatting keeps the code style.
        assert_eq!(
            text_spans(parse_inline("**a `b` c**")),
            vec![
                (InlineStyle::Bold, "a ".to_owned()),
                (InlineStyle::Code, "b".to_owned()),
                (InlineStyle::Bold, " c".to_owned()),
            ]
        );
        // Underscores inside identifiers and lone asterisks stay literal; escaped
        // markers are unescaped; unclosed markers stay literal.
        assert_eq!(
            text_spans(parse_inline("foo_bar_baz")),
            vec![(InlineStyle::Plain, "foo_bar_baz".to_owned())]
        );
        assert_eq!(
            text_spans(parse_inline("2 * 3 * 4")),
            vec![(InlineStyle::Plain, "2 * 3 * 4".to_owned())]
        );
        assert_eq!(
            text_spans(parse_inline(r"a \*b\* c")),
            vec![(InlineStyle::Plain, "a *b* c".to_owned())]
        );
        assert_eq!(
            text_spans(parse_inline("`unclosed")),
            vec![(InlineStyle::Plain, "`unclosed".to_owned())]
        );
        assert_eq!(
            text_spans(parse_inline("**unclosed")),
            vec![(InlineStyle::Plain, "**unclosed".to_owned())]
        );
    }
}

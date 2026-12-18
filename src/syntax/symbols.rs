//! Lightweight, language-aware symbol index for "Go to Symbol".
//!
//! This is intentionally a fast, dependency-light heuristic scanner: it does
//! not parse or type-check code. It recognises the declaration forms developers
//! navigate to most often (functions, classes, structs, traits, types,
//! constants, modules, macros, Markdown headings and TOML tables) and skips
//! obvious comment lines. Results are ordered by line number.

use std::sync::OnceLock;

use regex::Regex;

use crate::syntax::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Enum,
    Trait,
    Type,
    Const,
    Module,
    Macro,
    Class,
    Interface,
    Heading,
}

impl SymbolKind {
    /// Compact badge label shown in the symbol picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "fn",
            Self::Method => "method",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Type => "type",
            Self::Const => "const",
            Self::Module => "mod",
            Self::Macro => "macro",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Heading => "heading",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// Zero-based line index.
    pub line: usize,
    /// Zero-based character column of the symbol name.
    pub column: usize,
}

struct Rule {
    kind: SymbolKind,
    regex: Regex,
    /// Indented matches become `Method` for Python functions.
    method_when_indented: bool,
}

fn rule(kind: SymbolKind, pattern: &str) -> Rule {
    Rule {
        kind,
        regex: Regex::new(pattern).expect("symbol regex must compile"),
        method_when_indented: false,
    }
}

fn python_rule(kind: SymbolKind, pattern: &str, method_when_indented: bool) -> Rule {
    Rule {
        kind,
        regex: Regex::new(pattern).expect("symbol regex must compile"),
        method_when_indented,
    }
}

fn rust_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            rule(
                SymbolKind::Function,
                r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"#,
            ),
            rule(
                SymbolKind::Struct,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Enum,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Trait,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Type,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Const,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Module,
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Macro,
                r"^\s*macro_rules!\s*([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Type,
                r"^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[A-Za-z0-9_:<>]+\s+for\s+)?([A-Za-z_][A-Za-z0-9_]*)",
            ),
        ]
    })
}

fn script_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            rule(
                SymbolKind::Function,
                r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            rule(
                SymbolKind::Class,
                r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            rule(
                SymbolKind::Interface,
                r"^\s*(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            rule(
                SymbolKind::Enum,
                r"^\s*(?:export\s+)?(?:const\s+)?enum\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            ),
            rule(
                SymbolKind::Type,
                r"^\s*(?:export\s+)?type\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=",
            ),
            rule(
                SymbolKind::Function,
                r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][A-Za-z0-9_$]*)\s*=>",
            ),
        ]
    })
}

fn python_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            python_rule(
                SymbolKind::Function,
                r"^\s*(?:async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)",
                true,
            ),
            rule(SymbolKind::Class, r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)"),
        ]
    })
}

fn c_like_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            rule(
                SymbolKind::Class,
                r"^\s*(?:class|struct|enum|union|interface|record)\s+([A-Za-z_][A-Za-z0-9_]*)",
            ),
            rule(
                SymbolKind::Function,
                r"^\s*(?:[A-Za-z_][A-Za-z0-9_:<>*&]+[\s*&]+)+([A-Za-z_][A-Za-z0-9_]*)\s*\([^;{}]*\)\s*(?:const\s*)?\{",
            ),
        ]
    })
}

fn shell_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![rule(
            SymbolKind::Function,
            r"^\s*(?:function\s+)?([A-Za-z_][A-Za-z0-9_-]*)\s*\(\)\s*\{",
        )]
    })
}

fn toml_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![rule(
            SymbolKind::Module,
            r"^\s*\[{1,2}\s*([^\[\]]+?)\s*\]{1,2}\s*(?:#.*)?$",
        )]
    })
}

fn markdown_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| vec![rule(SymbolKind::Heading, r"^(#{1,6})\s+(.+?)\s*#*\s*$")])
}

fn rules_for(language: Language) -> &'static [Rule] {
    match language {
        Language::Rust => rust_rules(),
        Language::JavaScript | Language::TypeScript => script_rules(),
        Language::Python => python_rules(),
        Language::CLike => c_like_rules(),
        Language::Shell => shell_rules(),
        Language::Toml => toml_rules(),
        Language::Markdown => markdown_rules(),
        Language::Json | Language::Html | Language::Css | Language::Yaml | Language::PlainText => {
            &[]
        }
    }
}

fn is_comment_line(language: Language, trimmed: &str) -> bool {
    match language {
        Language::Rust | Language::JavaScript | Language::TypeScript | Language::CLike => {
            trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
        }
        Language::Python | Language::Shell | Language::Toml | Language::Yaml => {
            trimmed.starts_with('#')
        }
        _ => false,
    }
}

fn is_control_keyword(name: &str) -> bool {
    matches!(
        name,
        "if" | "else"
            | "for"
            | "while"
            | "switch"
            | "catch"
            | "return"
            | "sizeof"
            | "do"
            | "case"
            | "new"
            | "delete"
    )
}

/// Return the symbols declared in `text`, ordered by line. Indentation-based
/// methods are classified for Python; Markdown headings include their text.
pub fn symbols_for(language: Language, text: &str) -> Vec<Symbol> {
    let rules = rules_for(language);
    if rules.is_empty() {
        return Vec::new();
    }
    let mut symbols = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_comment_line(language, trimmed) {
            continue;
        }
        for rule in rules {
            let Some(captures) = rule.regex.captures(line) else {
                continue;
            };
            let (name, column) = if language == Language::Markdown {
                let Some(matched) = captures.get(2) else {
                    continue;
                };
                (matched.as_str().trim().to_owned(), matched.start())
            } else {
                let Some(matched) = captures.get(1) else {
                    continue;
                };
                let name = matched.as_str();
                if language == Language::CLike && is_control_keyword(name) {
                    continue;
                }
                (name.to_owned(), matched.start())
            };
            if name.is_empty() {
                continue;
            }
            let indented = line.starts_with([' ', '\t']);
            let kind = if rule.method_when_indented && indented {
                SymbolKind::Method
            } else {
                rule.kind
            };
            symbols.push(Symbol {
                name,
                kind,
                line: line_index,
                column: line[..column.min(line.len())].chars().count(),
            });
            // At most one symbol per declaration line.
            break;
        }
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(symbols: &[Symbol]) -> Vec<(&str, SymbolKind, usize)> {
        symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.line))
            .collect()
    }

    #[test]
    fn rust_symbols_cover_common_declarations_and_skip_comments() {
        let source = r#"
// fn commented_out() {}
/// Doc comment mentioning struct Nope
pub async fn run_task() {}

#[derive(Debug)]
pub struct Engine {
    value: i32,
}

enum Mode { Fast, Slow }
trait Runner { fn run(&self); }
type ResultAlias<T> = Result<T, String>;
const MAX: usize = 10;
static COUNT: usize = 0;
mod inner;
macro_rules! say { () => {} }
impl Engine {
    pub fn new() -> Self { Self { value: 0 } }
}
"#;
        let symbols = symbols_for(Language::Rust, source);
        let listed = names(&symbols);
        assert!(listed.contains(&("run_task", SymbolKind::Function, 3)));
        assert!(listed.contains(&("Engine", SymbolKind::Struct, 6)));
        assert!(listed.contains(&("Mode", SymbolKind::Enum, 10)));
        assert!(listed.contains(&("Runner", SymbolKind::Trait, 11)));
        assert!(listed.contains(&("ResultAlias", SymbolKind::Type, 12)));
        assert!(listed.contains(&("MAX", SymbolKind::Const, 13)));
        assert!(listed.contains(&("COUNT", SymbolKind::Const, 14)));
        assert!(listed.contains(&("inner", SymbolKind::Module, 15)));
        assert!(listed.contains(&("say", SymbolKind::Macro, 16)));
        assert!(listed.iter().any(|(name, kind, line)| *name == "Engine"
            && *kind == SymbolKind::Type
            && *line == 17));
        assert!(listed.contains(&("new", SymbolKind::Function, 18)));
        assert!(!listed.iter().any(|(name, _, _)| *name == "commented_out"));
        assert!(!listed.iter().any(|(name, _, _)| *name == "Nope"));
        assert!(symbols.windows(2).all(|pair| pair[0].line <= pair[1].line));
    }

    #[test]
    fn script_symbols_find_functions_classes_interfaces_and_types() {
        let source = r#"
// function hidden() {}
export async function loadIndex(path) {}
export default class Workspace {}
export interface IndexEntry { path: string }
type Query = string;
export const score = (needle) => 1;
const ignored = 42;
enum Status { Ready }
"#;
        let symbols = symbols_for(Language::TypeScript, source);
        let listed = names(&symbols);
        assert!(listed.contains(&("loadIndex", SymbolKind::Function, 2)));
        assert!(listed.contains(&("Workspace", SymbolKind::Class, 3)));
        assert!(listed.contains(&("IndexEntry", SymbolKind::Interface, 4)));
        assert!(listed.contains(&("Query", SymbolKind::Type, 5)));
        assert!(listed.contains(&("score", SymbolKind::Function, 6)));
        assert!(listed.contains(&("Status", SymbolKind::Enum, 8)));
        assert!(!listed.iter().any(|(name, _, _)| *name == "hidden"));
        assert!(!listed.iter().any(|(name, _, _)| *name == "ignored"));
    }

    #[test]
    fn python_distinguishes_functions_classes_and_methods() {
        let source = r#"
# def commented(): pass
class Engine:
    def run(self):
        pass

async def boot():
    pass
"#;
        let symbols = symbols_for(Language::Python, source);
        assert_eq!(
            names(&symbols),
            vec![
                ("Engine", SymbolKind::Class, 2),
                ("run", SymbolKind::Method, 3),
                ("boot", SymbolKind::Function, 6),
            ]
        );
    }

    #[test]
    fn c_like_shell_toml_and_markdown_rules_work() {
        let c_source = r#"
// int hidden(void) {}
struct Point { int x; };
int compute_sum(int a, int b) {
    if (a > b) { return a; }
    return b;
}
"#;
        let c_syms = symbols_for(Language::CLike, c_source);
        let c_symbols = names(&c_syms);
        assert!(c_symbols.contains(&("Point", SymbolKind::Class, 2)));
        assert!(c_symbols.contains(&("compute_sum", SymbolKind::Function, 3)));
        assert!(!c_symbols.iter().any(|(name, _, _)| *name == "hidden"));
        assert!(!c_symbols.iter().any(|(name, _, _)| *name == "if"));

        let shell_syms = symbols_for(
            Language::Shell,
            "build() {\n  echo hi\n}\nfunction clean() {\n  rm -rf target\n}\n",
        );
        let shell = names(&shell_syms);
        assert_eq!(
            shell,
            vec![
                ("build", SymbolKind::Function, 0),
                ("clean", SymbolKind::Function, 3),
            ]
        );

        let toml_syms = symbols_for(
            Language::Toml,
            "[package]\nname = \"snow\"\n[dependencies.serde]\nversion = \"1\"\n",
        );
        let toml = names(&toml_syms);
        assert_eq!(
            toml,
            vec![
                ("package", SymbolKind::Module, 0),
                ("dependencies.serde", SymbolKind::Module, 2),
            ]
        );

        let markdown_syms = symbols_for(
            Language::Markdown,
            "# Atlas\n\nSome prose.\n## What it does\n### Deep dive\n",
        );
        let markdown = names(&markdown_syms);
        assert_eq!(
            markdown,
            vec![
                ("Atlas", SymbolKind::Heading, 0),
                ("What it does", SymbolKind::Heading, 3),
                ("Deep dive", SymbolKind::Heading, 4),
            ]
        );
    }

    #[test]
    fn unsupported_languages_return_no_symbols() {
        assert!(symbols_for(Language::PlainText, "fn main() {}").is_empty());
        assert!(symbols_for(Language::Json, "{\"main\": true}").is_empty());
        assert!(symbols_for(Language::Yaml, "main: true").is_empty());
    }
}

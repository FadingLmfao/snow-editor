//! Language identifiers and detection from file names and extensions.
//!
//! [`Language`] is the single vocabulary the highlighter, editor view and
//! configuration use to talk about a buffer's syntax. Detection is
//! deliberately heuristic: well-known complete file names (Makefile,
//! Dockerfile, Cargo.lock, ...) win over the extension, matching is
//! case-insensitive, and unknown files fall back to [`Language::PlainText`].

use std::path::Path;

/// A programming/markup language understood by the highlighter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Json,
    Python,
    Html,
    Css,
    Markdown,
    Toml,
    Yaml,
    CLike,
    Shell,
    PlainText,
}

/// Every supported language in display order (used by docs/settings).
const ALL_LANGUAGES: &[Language] = &[
    Language::Rust,
    Language::JavaScript,
    Language::TypeScript,
    Language::Json,
    Language::Python,
    Language::Html,
    Language::Css,
    Language::Markdown,
    Language::Toml,
    Language::Yaml,
    Language::CLike,
    Language::Shell,
    Language::PlainText,
];

impl Language {
    /// Detect a language from the path's file name (well-known names such as
    /// `Makefile` or `Dockerfile`) and extension (case-insensitive).
    ///
    /// Unknown files fall back to [`Language::PlainText`].
    pub fn from_path(path: &Path) -> Self {
        // Well-known complete file names take precedence over the extension so
        // that e.g. `CMakeLists.txt` or `Dockerfile.dev` are still detected.
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_ascii_lowercase();
            if let Some(language) = language_from_file_name(&lower) {
                return language;
            }
        }
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let lower = ext.to_ascii_lowercase();
            if let Some(language) = language_from_extension(&lower) {
                return language;
            }
        }
        Language::PlainText
    }

    /// Human-readable label used in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Json => "JSON",
            Language::Python => "Python",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Markdown => "Markdown",
            Language::Toml => "TOML",
            Language::Yaml => "YAML",
            Language::CLike => "C / C++ / Java",
            Language::Shell => "Shell",
            Language::PlainText => "Plain Text",
        }
    }

    /// All languages in a sensible display order.
    pub fn all() -> &'static [Language] {
        ALL_LANGUAGES
    }

    /// The line-comment prefix used by "Toggle Line Comment", when the
    /// language has one. CSS/HTML/Markdown/JSON use block or markup comments
    /// and intentionally return `None` here.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Language::Rust | Language::JavaScript | Language::TypeScript | Language::CLike => {
                Some("//")
            }
            Language::Python | Language::Shell | Language::Toml | Language::Yaml => Some("#"),
            Language::Json
            | Language::Html
            | Language::Css
            | Language::Markdown
            | Language::PlainText => None,
        }
    }
}

fn language_from_file_name(lower: &str) -> Option<Language> {
    // Build files and shell dotfiles: `#` comments, quotes and `$VAR` syntax
    // make the Shell lexer a reasonable best-effort fit for Makefiles and
    // Dockerfiles.
    if lower.starts_with("dockerfile.")
        || matches!(
            lower,
            "makefile"
                | "gnumakefile"
                | "bsdmakefile"
                | "dockerfile"
                | "containerfile"
                | "cmakelists.txt"
                | ".bashrc"
                | ".bash_profile"
                | ".bash_aliases"
                | ".bash_logout"
                | ".zshrc"
                | ".zshenv"
                | ".zprofile"
                | ".profile"
                | ".env"
                | ".gitignore"
                | ".dockerignore"
        )
    {
        return Some(Language::Shell);
    }
    // INI-style configuration files share `[table]` and `key = value` syntax
    // with TOML.
    if matches!(
        lower,
        "cargo.lock" | ".gitconfig" | ".editorconfig" | ".npmrc"
    ) {
        return Some(Language::Toml);
    }
    // Extension-less READMEs are conventionally Markdown.
    if lower == "readme" {
        return Some(Language::Markdown);
    }
    None
}

fn language_from_extension(ext: &str) -> Option<Language> {
    Some(match ext {
        "rs" => Language::Rust,
        "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
        "ts" | "mts" | "cts" | "tsx" => Language::TypeScript,
        "json" | "jsonc" | "json5" | "geojson" | "webmanifest" => Language::Json,
        "py" | "pyi" | "pyw" => Language::Python,
        "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" => Language::Html,
        "css" | "scss" | "sass" | "less" => Language::Css,
        "md" | "markdown" | "mdx" | "mkd" => Language::Markdown,
        "toml" => Language::Toml,
        "yaml" | "yml" => Language::Yaml,
        "c" | "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "inl" | "cs"
        | "java" | "go" | "kt" | "kts" | "swift" | "zig" | "m" | "mm" => Language::CLike,
        "sh" | "bash" | "zsh" | "fish" | "ksh" | "dash" | "ash" => Language::Shell,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::Language;
    use std::path::Path;

    #[test]
    fn detects_language_from_extension_case_insensitively() {
        let cases: &[(&str, Language)] = &[
            ("main.rs", Language::Rust),
            ("SRC/MAIN.RS", Language::Rust),
            ("app.js", Language::JavaScript),
            ("mod.mjs", Language::JavaScript),
            ("x.jsx", Language::JavaScript),
            ("app.ts", Language::TypeScript),
            ("types.d.ts", Language::TypeScript),
            ("view.tsx", Language::TypeScript),
            ("data.json", Language::Json),
            ("script.py", Language::Python),
            ("index.html", Language::Html),
            ("page.HTM", Language::Html),
            ("icon.svg", Language::Html),
            ("style.css", Language::Css),
            ("theme.SCSS", Language::Css),
            ("README.md", Language::Markdown),
            ("doc.markdown", Language::Markdown),
            ("Cargo.toml", Language::Toml),
            ("config.yaml", Language::Yaml),
            ("ci.YML", Language::Yaml),
            ("main.c", Language::CLike),
            ("main.cpp", Language::CLike),
            ("main.CC", Language::CLike),
            ("lib.h", Language::CLike),
            ("lib.hpp", Language::CLike),
            ("App.java", Language::CLike),
            ("Program.cs", Language::CLike),
            ("main.go", Language::CLike),
            ("Main.kt", Language::CLike),
            ("App.swift", Language::CLike),
            ("main.zig", Language::CLike),
            ("run.sh", Language::Shell),
            ("deploy.BASH", Language::Shell),
            ("x.zsh", Language::Shell),
            ("notes.txt", Language::PlainText),
            ("noext", Language::PlainText),
            ("data.unknown", Language::PlainText),
            ("", Language::PlainText),
        ];
        for (path, expected) in cases {
            assert_eq!(
                Language::from_path(Path::new(path)),
                *expected,
                "path {path:?}"
            );
        }
    }

    #[test]
    fn detects_language_from_well_known_names() {
        let cases: &[(&str, Language)] = &[
            ("Makefile", Language::Shell),
            ("makefile", Language::Shell),
            ("Dockerfile", Language::Shell),
            ("dockerfile.dev", Language::Shell),
            ("Cargo.lock", Language::Toml),
            (".bashrc", Language::Shell),
            (".zshrc", Language::Shell),
            (".gitconfig", Language::Toml),
            ("README", Language::Markdown),
            ("CMakeLists.txt", Language::Shell),
            ("LICENSE", Language::PlainText),
        ];
        for (name, expected) in cases {
            assert_eq!(
                Language::from_path(Path::new(name)),
                *expected,
                "file name {name:?}"
            );
        }
    }

    #[test]
    fn labels_and_all_are_consistent() {
        let expected = [
            (Language::Rust, "Rust"),
            (Language::JavaScript, "JavaScript"),
            (Language::TypeScript, "TypeScript"),
            (Language::Json, "JSON"),
            (Language::Python, "Python"),
            (Language::Html, "HTML"),
            (Language::Css, "CSS"),
            (Language::Markdown, "Markdown"),
            (Language::Toml, "TOML"),
            (Language::Yaml, "YAML"),
            (Language::CLike, "C / C++ / Java"),
            (Language::Shell, "Shell"),
            (Language::PlainText, "Plain Text"),
        ];
        assert_eq!(Language::all().len(), expected.len());
        for (lang, label) in expected {
            assert_eq!(lang.label(), label);
            assert!(Language::all().contains(&lang), "all() is missing {lang:?}");
        }
        let mut seen = std::collections::HashSet::new();
        for lang in Language::all() {
            assert!(seen.insert(*lang), "all() contains {lang:?} twice");
        }
    }
}

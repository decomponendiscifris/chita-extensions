//! The languages Chita carries, picked by a file's name. Others are downloaded (see the
//! crate's documentation); a file whose name isn't here is theirs to color.

use std::sync::OnceLock;

use tree_sitter_highlight::HighlightConfiguration;

use crate::Span;

/// A grammar with its queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grammar {
    Bash,
    C,
    Cpp,
    Css,
    Go,
    Html,
    Java,
    JavaScript,
    Json,
    Markdown,
    MarkdownInline,
    Python,
    Rust,
    Swift,
    Toml,
    TypeScript,
    Tsx,
    Xml,
    Yaml,
}

const GRAMMARS: [Grammar; 19] = [
    Grammar::Bash,
    Grammar::C,
    Grammar::Cpp,
    Grammar::Css,
    Grammar::Go,
    Grammar::Html,
    Grammar::Java,
    Grammar::JavaScript,
    Grammar::Json,
    Grammar::Markdown,
    Grammar::MarkdownInline,
    Grammar::Python,
    Grammar::Rust,
    Grammar::Swift,
    Grammar::Toml,
    Grammar::TypeScript,
    Grammar::Tsx,
    Grammar::Xml,
    Grammar::Yaml,
];

impl Grammar {
    /// The grammar for a file's name: by extension, or by the whole name for files that
    /// have none.
    fn for_file(name: &str) -> Option<Self> {
        let base = name.rsplit('/').next().unwrap_or(name);
        let lower = base.to_ascii_lowercase();
        match lower.as_str() {
            "makefile" | "gnumakefile" | "dockerfile" | "containerfile" | "cmakelists.txt" => {
                return None;
            }
            ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" | ".zprofile" | ".envrc" => {
                return Some(Self::Bash);
            }
            "cargo.lock" | "pipfile" => return Some(Self::Toml),
            _ => {}
        }
        let (_, ext) = lower.rsplit_once('.')?;
        Self::named(ext)
    }

    /// The grammar a name stands for: an extension, or a language's name as code blocks and
    /// injection queries give it.
    fn named(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "sh" | "bash" | "zsh" | "ksh" | "command" | "shell" | "console" => Self::Bash,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "ipp" | "mm" | "m" | "objc" => {
                Self::Cpp
            }
            "css" | "scss" | "less" => Self::Css,
            "go" | "golang" => Self::Go,
            "html" | "htm" | "xhtml" | "vue" | "svelte" | "astro" => Self::Html,
            "java" => Self::Java,
            "js" | "jsx" | "mjs" | "cjs" | "javascript" => Self::JavaScript,
            "json" | "jsonc" | "json5" | "geojson" | "webmanifest" | "ipynb" => Self::Json,
            "md" | "markdown" | "mdx" | "mkd" => Self::Markdown,
            "markdown_inline" => Self::MarkdownInline,
            "py" | "pyi" | "pyw" | "python" | "py3" | "gyp" => Self::Python,
            "rs" | "rust" => Self::Rust,
            "swift" | "swiftinterface" => Self::Swift,
            "toml" => Self::Toml,
            "ts" | "mts" | "cts" | "typescript" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "xml" | "plist" | "svg" | "xib" | "storyboard" | "entitlements" | "xcstrings_xml"
            | "csproj" | "rss" | "atom" | "xsd" | "xsl" | "xslt" => Self::Xml,
            "yaml" | "yml" => Self::Yaml,
            _ => return None,
        })
    }

    fn index(self) -> usize {
        GRAMMARS.iter().position(|g| *g == self).unwrap_or(0)
    }

    /// This grammar's configuration, built once; `None` if its queries don't compile with
    /// this tree-sitter (a test checks they all do).
    fn config(self) -> Option<&'static HighlightConfiguration> {
        static CONFIGS: [OnceLock<Option<HighlightConfiguration>>; GRAMMARS.len()] =
            [const { OnceLock::new() }; GRAMMARS.len()];
        CONFIGS[self.index()]
            .get_or_init(|| self.build().ok())
            .as_ref()
    }

    fn build(self) -> Result<HighlightConfiguration, tree_sitter::QueryError> {
        let (language, name, highlights, injections, locals): (
            tree_sitter::Language,
            _,
            String,
            &str,
            &str,
        ) = match self {
            Self::Bash => (
                tree_sitter_bash::LANGUAGE.into(),
                "bash",
                tree_sitter_bash::HIGHLIGHT_QUERY.into(),
                "",
                "",
            ),
            Self::C => (
                tree_sitter_c::LANGUAGE.into(),
                "c",
                tree_sitter_c::HIGHLIGHT_QUERY.into(),
                "",
                "",
            ),
            Self::Cpp => (
                tree_sitter_cpp::LANGUAGE.into(),
                "cpp",
                [
                    tree_sitter_c::HIGHLIGHT_QUERY,
                    tree_sitter_cpp::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                "",
                "",
            ),
            Self::Css => (
                tree_sitter_css::LANGUAGE.into(),
                "css",
                tree_sitter_css::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::Go => (
                tree_sitter_go::LANGUAGE.into(),
                "go",
                tree_sitter_go::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::Html => (
                tree_sitter_html::LANGUAGE.into(),
                "html",
                tree_sitter_html::HIGHLIGHTS_QUERY.into(),
                tree_sitter_html::INJECTIONS_QUERY,
                "",
            ),
            Self::Java => (
                tree_sitter_java::LANGUAGE.into(),
                "java",
                tree_sitter_java::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::JavaScript => (
                tree_sitter_javascript::LANGUAGE.into(),
                "javascript",
                [
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
                tree_sitter_javascript::LOCALS_QUERY,
            ),
            Self::Json => (
                tree_sitter_json::LANGUAGE.into(),
                "json",
                tree_sitter_json::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::Markdown => (
                tree_sitter_md::LANGUAGE.into(),
                "markdown",
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.into(),
                tree_sitter_md::INJECTION_QUERY_BLOCK,
                "",
            ),
            Self::MarkdownInline => (
                tree_sitter_md::INLINE_LANGUAGE.into(),
                "markdown_inline",
                tree_sitter_md::HIGHLIGHT_QUERY_INLINE.into(),
                tree_sitter_md::INJECTION_QUERY_INLINE,
                "",
            ),
            Self::Python => (
                tree_sitter_python::LANGUAGE.into(),
                "python",
                tree_sitter_python::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::Rust => (
                tree_sitter_rust::LANGUAGE.into(),
                "rust",
                tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
                tree_sitter_rust::INJECTIONS_QUERY,
                "",
            ),
            Self::Swift => (
                tree_sitter_swift::LANGUAGE.into(),
                "swift",
                tree_sitter_swift::HIGHLIGHTS_QUERY.into(),
                tree_sitter_swift::INJECTIONS_QUERY,
                tree_sitter_swift::LOCALS_QUERY,
            ),
            Self::Toml => (
                tree_sitter_toml_ng::LANGUAGE.into(),
                "toml",
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
            Self::TypeScript => (
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                "typescript",
                [
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
                tree_sitter_typescript::LOCALS_QUERY,
            ),
            Self::Tsx => (
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                "tsx",
                [
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                ]
                .join("\n"),
                tree_sitter_javascript::INJECTIONS_QUERY,
                tree_sitter_typescript::LOCALS_QUERY,
            ),
            Self::Xml => (
                tree_sitter_xml::LANGUAGE_XML.into(),
                "xml",
                tree_sitter_xml::XML_HIGHLIGHT_QUERY.into(),
                "",
                "",
            ),
            Self::Yaml => (
                tree_sitter_yaml::LANGUAGE.into(),
                "yaml",
                tree_sitter_yaml::HIGHLIGHTS_QUERY.into(),
                "",
                "",
            ),
        };
        crate::configure(language, name, &highlights, injections, locals)
    }
}

/// Whether a file's name has a grammar Chita carries.
pub fn handles(name: &str) -> bool {
    Grammar::for_file(name).is_some()
}

/// `source`'s styled runs, one list per line, with the grammar its name calls for (see
/// [`crate::run`]), or `None` when Chita carries none for it, it's too large or can't be
/// parsed.
pub fn highlight(name: &str, source: &str) -> Option<Vec<Vec<Span>>> {
    let config = Grammar::for_file(name)?.config()?;
    crate::run(config, source, |injected| {
        Grammar::named(injected)?.config()
    })
}

/// Like [`highlight`], for part of a file (see [`crate::fragment`]).
pub fn highlight_fragment(name: &str, source: &str) -> Option<Vec<Vec<Span>>> {
    crate::fragment(source, |text| highlight(name, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grammar_builds() {
        for grammar in GRAMMARS {
            if let Err(error) = grammar.build() {
                panic!("{grammar:?}: {error}");
            }
        }
    }
}

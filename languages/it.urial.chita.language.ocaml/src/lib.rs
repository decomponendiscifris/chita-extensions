//! OCaml colors for Chita: a language extension (see `chita-highlight`).

use chita_ext_sdk::{HighlightArgument, extension};
use chita_highlight::HighlightConfiguration;

/// The grammar's licence and tree-sitter's, carried in the module (a custom section) as
/// their licences ask.
#[cfg(target_arch = "wasm32")]
#[used]
#[unsafe(link_section = "licenses")]
static LICENSES: [u8; include_bytes!("../LICENSES.txt").len()] = *include_bytes!("../LICENSES.txt");

fn config() -> Option<&'static HighlightConfiguration> {
    // Built once, kept for good (a module has one thread).
    thread_local! {
        static CONFIG: Option<&'static HighlightConfiguration> = chita_highlight::configure(
            tree_sitter_ocaml::LANGUAGE_OCAML.into(),
            "ocaml",
            tree_sitter_ocaml::HIGHLIGHTS_QUERY,
            "",
            tree_sitter_ocaml::LOCALS_QUERY,
        )
        .ok()
        .map(|config| &*Box::leak(Box::new(config)));
    }
    CONFIG.with(|config| *config)
}

fn colors(argument: HighlightArgument) -> Option<String> {
    chita_highlight::language(config(), &argument.text, argument.fragment)
}

extension! { highlight: colors }

#[cfg(test)]
mod tests {
    use super::config;
    use chita_highlight::{Style, testing::has};

    #[test]
    fn colors_ocaml() {
        let source = "(* note *)\nlet f x = print_string \"s\"; 1";
        has(source, config(), 0, "(* note *)", Style::Comment);
        has(source, config(), 1, "let", Style::Keyword);
        has(source, config(), 1, "\"s\"", Style::String);
    }
}

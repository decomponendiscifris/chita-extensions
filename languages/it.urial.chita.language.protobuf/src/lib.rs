//! Protocol Buffers colors for Chita: a language extension (see `chita-highlight`).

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
            tree_sitter_proto::LANGUAGE.into(),
            "protobuf",
            tree_sitter_proto::HIGHLIGHTS_QUERY,
            "",
            "",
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
    fn colors_protobuf() {
        let source = "// note\nsyntax = \"proto3\";\nmessage A { int32 x = 1; }";
        has(source, config(), 0, "// note", Style::Comment);
        has(source, config(), 1, "syntax", Style::Keyword);
        has(source, config(), 2, "message", Style::Keyword);
    }
}

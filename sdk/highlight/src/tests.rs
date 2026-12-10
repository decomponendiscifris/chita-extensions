use super::*;

/// The text of each run of `line`, with its style.
fn runs(source: &str, spans: &[Vec<Span>], line: usize) -> Vec<(String, Style)> {
    let text: Vec<u16> = source
        .split('\n')
        .nth(line)
        .unwrap_or("")
        .encode_utf16()
        .collect();
    spans[line]
        .iter()
        .map(|s| {
            let range = s.start as usize..(s.start + s.len) as usize;
            (String::from_utf16_lossy(&text[range]), s.style)
        })
        .collect()
}

fn has(source: &str, name: &str, line: usize, text: &str, style: Style) {
    let spans = highlight(name, source).unwrap_or_else(|| panic!("no colors for {name}"));
    let found = runs(source, &spans, line);
    assert!(
        found.iter().any(|(t, s)| t == text && *s == style),
        "{name} line {line}: {text:?} as {style:?} not in {found:?}"
    );
}

#[test]
fn styles_the_usual_kinds() {
    let rust = "// note\nfn main() {\n    let s = \"hi\";\n    let n = 42;\n}";
    has(rust, "main.rs", 0, "// note", Style::Comment);
    has(rust, "main.rs", 1, "fn", Style::Keyword);
    has(rust, "main.rs", 1, "main", Style::Function);
    has(rust, "main.rs", 2, "\"hi\"", Style::String);
    has(rust, "main.rs", 3, "42", Style::Number);
    let swift = "import Foundation\nstruct Step { let name: String }";
    has(swift, "Step.swift", 0, "import", Style::Keyword);
    has(swift, "Step.swift", 1, "String", Style::Type);
    let ts = "interface Step { name: string }\nconst n: number = 1;";
    has(ts, "steps.ts", 0, "interface", Style::Keyword);
    has(ts, "steps.ts", 1, "const", Style::Keyword);
    let py = "def run(x):\n    return None";
    has(py, "steps.py", 0, "def", Style::Keyword);
    has(py, "steps.py", 1, "None", Style::Number);
}

#[test]
fn embedded_languages_use_their_own_grammar() {
    let html = "<p class=\"x\">hi</p>\n<script>\nconst a = 1;\n</script>";
    has(html, "index.html", 0, "p", Style::Tag);
    has(html, "index.html", 0, "class", Style::Attribute);
    has(html, "index.html", 2, "const", Style::Keyword);
    let md = "# Title\n\n```rust\nfn main() {}\n```";
    has(md, "README.md", 0, "Title", Style::Heading);
    has(md, "README.md", 3, "fn", Style::Keyword);
}

#[test]
fn counts_utf16_and_splits_runs_at_line_ends() {
    let source = "let s = \"é😀\"; /* a\nb */ let t = 1;";
    let spans = highlight("x.rs", source).unwrap_or_default();
    assert_eq!(
        runs(source, &spans, 0)
            .iter()
            .find(|(_, s)| *s == Style::String)
            .map(|(t, _)| t.as_str()),
        Some("\"é😀\"")
    );
    let comment: Vec<_> = runs(source, &spans, 0)
        .into_iter()
        .filter(|(_, s)| *s == Style::Comment)
        .collect();
    assert_eq!(comment, vec![("/* a".to_string(), Style::Comment)]);
    has(source, "x.rs", 1, "b */", Style::Comment);
    has(source, "x.rs", 1, "let", Style::Keyword);
    assert_eq!(spans.len(), 2);
}

#[test]
fn leaves_unknown_and_large_files_plain() {
    assert!(highlight("notes.txt", "hello").is_none());
    assert!(highlight("Makefile", "all:").is_none());
    assert!(highlight("big.rs", &"a".repeat(MAX_BYTES + 1)).is_none());
    assert!(handles("src/Steps.java"));
    assert!(handles(".zshrc"));
    // Downloaded languages color these.
    assert!(!handles("Gemfile") && !handles("app.rb") && !handles("Program.cs"));
    assert_eq!(highlight("empty.rs", "").map(|l| l.len()), Some(1));
}

#[test]
fn a_fragment_starting_inside_something_still_gets_colors() {
    let hunk = "  </div>\n);\n\nexport const Step8 = ({ value }: { value: number }) => (\n  <div className=\"step\">\n    {value * 2 + 8}\n  </div>";
    let spans = highlight_fragment("Step.tsx", hunk).unwrap_or_default();
    assert_eq!(spans.len(), 7);
    assert!(
        runs(hunk, &spans, 3).contains(&("export".to_string(), Style::Keyword)),
        "{:?}",
        runs(hunk, &spans, 3)
    );
    assert!(
        runs(hunk, &spans, 4).contains(&("div".to_string(), Style::Tag)),
        "{:?}",
        runs(hunk, &spans, 4)
    );
    // A part that starts where a parser can is parsed once, as it is.
    assert_eq!(anchor("fn a() {\n    1\n}\nfn b() {}"), None);
    assert_eq!(anchor("    let x = 1;\n}\n\nfn b() {}"), Some(3));
    assert_eq!(anchor("\n\n"), None);
}

#[test]
fn broken_code_still_gets_colors() {
    // A diff's side starts and ends anywhere: half a function still colors.
    let half = "    let x = \"open\n    }\n}\nfn next() {";
    has(half, "a.rs", 3, "fn", Style::Keyword);
}

#[test]
fn runs_go_through_their_encoding_unchanged() {
    let source = "// é😀\nfn main() {\n    let s = \"hi\";\n}\n";
    let spans = highlight("main.rs", source).unwrap_or_default();
    assert_eq!(decode(&encode(&spans)), Some(spans));
    assert_eq!(
        encode(&[
            vec![],
            vec![Span {
                start: 1,
                len: 2,
                style: Style::Link
            }]
        ]),
        "[[],[1,2,12]]"
    );
    assert_eq!(decode("[[1,2]]"), None);
    assert_eq!(decode("[[1,2,13]]"), None);
    assert_eq!(decode("{}"), None);
}

#[test]
fn captures_about_spelling_are_left_out() {
    assert_eq!(
        without_spelling("(comment) @comment @spell\n(x) @nospell\n(y) @spelling @a.b"),
        "(comment) @comment \n(x) \n(y) @spelling @a.b"
    );
}

#[test]
fn lua_patterns_become_regexes() {
    assert_eq!(
        with_regexes(
            r#"((x) @a (#lua-match? @a "^#!/")) ((y) @b (#not-lua-match? @b "^[%u_][%u%d_]*$")) (#lua-match? @c "^%.%d+$")"#
        ),
        r#"((x) @a (#match? @a "^#!/")) ((y) @b (#not-match? @b "^[A-Z_][A-Z0-9_]*$")) (#match? @c "^\\.[0-9]+$")"#
    );
    assert_eq!(with_regexes("(#match? @a \"x\")"), "(#match? @a \"x\")");
}

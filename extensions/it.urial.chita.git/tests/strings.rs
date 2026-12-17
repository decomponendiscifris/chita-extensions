//! The manifest's translations (`strings`) against the text the extension shows: every
//! English text passed to `tr` or `tr_with` in `src/`, and the manifest's own titles and
//! descriptions. Each language has every text, with the same placeholders, and nothing
//! that neither uses.

use chita_ext_sdk::l10n::placeholders;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The languages the extension is translated into.
const LANGUAGES: &[&str] = &["it", "de", "fr", "es", "ja", "zh-Hans", "pt-BR"];

fn manifest() -> serde_json::Value {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("extension.json"))
            .expect("extension.json");
    serde_json::from_str(&text).expect("extension.json is JSON")
}

/// A Rust string literal starting at `text` (just after its opening quote), unescaped, and
/// the length of the source it took (closing quote included).
fn literal(text: &str) -> (String, usize) {
    let mut out = String::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return (out, i + 1),
            '\\' => {
                let Some((_, escaped)) = chars.next() else {
                    break;
                };
                match escaped {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    'u' => {
                        // \u{XXXX}
                        let mut hex = String::new();
                        for (_, h) in chars.by_ref() {
                            match h {
                                '{' => {}
                                '}' => break,
                                h => hex.push(h),
                            }
                        }
                        let code = u32::from_str_radix(&hex, 16).expect("a \\u{…} escape");
                        out.push(char::from_u32(code).expect("a character"));
                    }
                    '\n' => {
                        // A line continuation: the next line's leading whitespace goes too.
                        while chars.peek().is_some_and(|(_, w)| w.is_whitespace()) {
                            chars.next();
                        }
                    }
                    other => panic!("an escape this scan doesn't know: \\{other}"),
                }
            }
            c => out.push(c),
        }
    }
    panic!("a string literal that doesn't end");
}

/// The text of every `tr(` and `tr_with(` call in `source` (its first argument), and the
/// key of every `tr_in(` and `tr_in_with(` call (`context|text`, its first two), which must
/// be string literals (else their text couldn't be checked here).
fn texts_in(file: &str, source: &str) -> Vec<String> {
    let mut texts = Vec::new();
    for call in ["tr(", "tr_with(", "tr_in(", "tr_in_with("] {
        let mut from = 0;
        while let Some(found) = source[from..].find(call) {
            let at = from + found;
            from = at + call.len();
            // `tr(`, not `str(` or `attr(`.
            if source[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let rest = source[from..].trim_start();
            let line = source[..at].lines().count();
            let Some(rest) = rest.strip_prefix('"') else {
                panic!("{file}:{line}: {call} is given something other than a string literal");
            };
            let (first, used) = literal(rest);
            if !call.starts_with("tr_in") {
                texts.push(first);
                continue;
            }
            let Some(rest) = rest[used..]
                .trim_start()
                .strip_prefix(',')
                .map(str::trim_start)
                .and_then(|r| r.strip_prefix('"'))
            else {
                panic!("{file}:{line}: {call} is given a text other than a string literal");
            };
            texts.push(format!("{first}|{}", literal(rest).0));
        }
    }
    texts
}

/// Every text the code translates.
fn code_texts() -> BTreeSet<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut texts = BTreeSet::new();
    for entry in std::fs::read_dir(&src).expect("src/") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "rs") {
            let source = std::fs::read_to_string(&path).expect("a source file");
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            texts.extend(texts_in(&file, &source));
        }
    }
    texts
}

/// The manifest's texts Chita translates from `strings` (`ExtManifest.translated`): the
/// contexts' and screens' titles, the commands' titles, descriptions and groups, the
/// columns' and panels' titles.
fn manifest_texts(manifest: &serde_json::Value) -> BTreeSet<String> {
    let contributes = &manifest["contributes"];
    let list = |key: &str| contributes[key].as_array().cloned().unwrap_or_default();
    let mut texts = BTreeSet::new();
    let mut add = |value: &serde_json::Value| {
        if let Some(text) = value.as_str().filter(|t| !t.is_empty()) {
            texts.insert(text.to_owned());
        }
    };
    for context in list("contexts") {
        add(&context["title"]);
        for screen in context["screens"].as_array().cloned().unwrap_or_default() {
            add(&screen["title"]);
        }
    }
    for command in list("commands") {
        add(&command["title"]);
        add(&command["description"]);
        // The group heads its commands in the menus; `menu` is a place, not text.
        add(&command["group"]);
    }
    for column in list("columns") {
        add(&column["title"]);
    }
    for panel in list("panels") {
        add(&panel["title"]);
    }
    texts
}

#[test]
fn the_scan_reads_literals_as_rust_does() {
    assert_eq!(
        texts_in(
            "x.rs",
            "a(tr(\"One\")); str(\"no\"); tr_with(\n    \"{n} isn\\u{2019}t \\\"q\\\"\\n\\\n     more\", &[]); tr_in(\"issues\", \"Open\"); tr_in_with(\n \"pull requests\",\n \"{n} open\", &[]);"
        ),
        vec![
            "One".to_owned(),
            "{n} isn\u{2019}t \"q\"\nmore".to_owned(),
            "issues|Open".to_owned(),
            "pull requests|{n} open".to_owned(),
        ]
    );
}

#[test]
fn every_language_has_every_text_with_the_same_placeholders() {
    let manifest = manifest();
    let code = code_texts();
    // The scan found what the code says (a sample of each kind of call).
    for text in [
        "Untracked",
        "{count} ahead of {upstream}",
        "New Branch\u{2026}",
    ] {
        assert!(code.contains(text), "the scan missed {text:?}");
    }
    let mut used = code.clone();
    used.extend(manifest_texts(&manifest));
    assert!(used.contains("Git repository") && used.contains("History of This File"));

    let strings: BTreeMap<String, BTreeMap<String, String>> = match manifest.get("strings") {
        None => return, // Not translated yet.
        Some(strings) => serde_json::from_value(strings.clone())
            .expect("strings: language \u{2192} English \u{2192} translation"),
    };
    let languages: BTreeSet<&str> = strings.keys().map(String::as_str).collect();
    assert_eq!(
        languages,
        LANGUAGES.iter().copied().collect::<BTreeSet<_>>(),
        "the languages in strings"
    );
    let mut problems = Vec::new();
    for (language, table) in &strings {
        for text in &used {
            match table.get(text) {
                None => problems.push(format!("{language}: no translation of {text:?}")),
                Some(translation) => {
                    let want: BTreeSet<&str> = placeholders(text).into_iter().collect();
                    let have: BTreeSet<&str> = placeholders(translation).into_iter().collect();
                    if want != have {
                        problems.push(format!(
                            "{language}: {translation:?} has placeholders {have:?}, {text:?} has {want:?}"
                        ));
                    }
                }
            }
        }
        for text in table.keys() {
            if !used.contains(text) {
                problems.push(format!("{language}: {text:?} isn't used"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Where a Markdown `**` run in `text` can't open or close bold (CommonMark's flanking
/// rules, as Chita reads an alert's message): "**コミット…**で" shows its asterisks, since
/// punctuation before the closing run must be followed by a space or punctuation.
fn broken_bold(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut runs = Vec::new();
    let mut i = 0;
    while i + 1 < chars.len() {
        if chars[i] == '*' && chars[i + 1] == '*' {
            runs.push(i);
            i += 2;
        } else {
            i += 1;
        }
    }
    let space = |c: Option<&char>| c.is_none_or(|c| c.is_whitespace());
    let punctuation = |c: Option<&char>| {
        c.is_some_and(|c| c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace()))
    };
    let mut broken = Vec::new();
    if runs.len() % 2 != 0 {
        broken.push(format!("{text:?} has an odd number of **"));
    }
    for (n, &at) in runs.iter().enumerate() {
        let before = at.checked_sub(1).and_then(|b| chars.get(b));
        let after = chars.get(at + 2);
        let opens = !space(after) && (!punctuation(after) || space(before) || punctuation(before));
        let closes = !space(before) && (!punctuation(before) || space(after) || punctuation(after));
        if n % 2 == 0 && !opens {
            broken.push(format!("{text:?}: the ** at {at} can't open bold"));
        }
        if n % 2 == 1 && !closes {
            broken.push(format!("{text:?}: the ** at {at} can't close bold"));
        }
    }
    broken
}

/// Text outside backticks, where an apostrophe is a curly one.
fn outside_code(text: &str) -> String {
    text.split('`').step_by(2).collect()
}

#[test]
fn bold_is_told_from_asterisks() {
    assert!(broken_bold("Resolve them in **Changes**, then choose **Continue**.").is_empty());
    assert!(broken_bold("**コミット…** で設定します").is_empty());
    assert_eq!(broken_bold("**コミット…**で設定します").len(), 1);
    assert_eq!(broken_bold("git は**{account}**として").len(), 2);
}

#[test]
fn what_is_left_out_is_said_as_one_when_its_one() {
    let texts = code_texts();
    let missing: Vec<&String> = texts
        .iter()
        .filter(|t| t.ends_with("{count} more") && !texts.contains(&t.replace("{count}", "1")))
        .collect();
    assert!(missing.is_empty(), "no text for 1: {missing:?}");
}

/// Lists shown to the user go through `said::listed`, whose separator is translated; only
/// what's written in the repository itself is joined with a plain comma.
#[test]
fn lists_are_joined_with_the_translated_separator() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut plain = Vec::new();
    for entry in std::fs::read_dir(&src).expect("src/") {
        let path = entry.expect("an entry").path();
        let source = std::fs::read_to_string(&path).expect("a source file");
        for (number, line) in source.lines().enumerate() {
            if line.contains(".join(\", \")") {
                plain.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap().to_string_lossy(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    // The name of the stash Discard makes, in English like every repository's.
    assert!(
        matches!(plain.as_slice(), [one] if one.contains("let mut text = shown.join")),
        "use said::listed: {plain:#?}"
    );
}

#[test]
fn texts_are_typeset_and_confirm_buttons_never_say_cancel() {
    // What each language's Cancel says in macOS's alerts: a button confirming an action
    // beside it must say something else ("Undo" is "Annulla" in Italian, like Cancel).
    let cancel: BTreeMap<&str, &str> = BTreeMap::from([
        ("it", "Annulla"),
        ("de", "Abbrechen"),
        ("fr", "Annuler"),
        ("es", "Cancelar"),
        ("ja", "\u{30AD}\u{30E3}\u{30F3}\u{30BB}\u{30EB}"),
        ("zh-Hans", "\u{53D6}\u{6D88}"),
        ("pt-BR", "Cancelar"),
    ]);
    let manifest = manifest();
    let mut texts: Vec<(String, String)> = code_texts()
        .into_iter()
        .chain(manifest_texts(&manifest))
        .map(|text| ("en".to_owned(), text))
        .collect();
    let strings: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_value(manifest["strings"].clone()).expect("strings");
    for (language, table) in strings {
        texts.extend(table.into_values().map(|text| (language.clone(), text)));
    }
    let mut problems = Vec::new();
    for (language, text) in &texts {
        if outside_code(text).contains('\'') {
            problems.push(format!("{language}: a straight apostrophe in {text:?}"));
        }
        // A line can't break before : ; ? ! or inside « ».
        let space = [" ;", " ?", " !", " »", "« ", " : "];
        let outside = outside_code(text);
        if language == "fr" && (space.iter().any(|s| outside.contains(s)) || text.ends_with(" :")) {
            problems.push(format!("fr: a space that breaks in {text:?}"));
        }
        for broken in broken_bold(text) {
            problems.push(format!("{language}: {broken}"));
        }
        if cancel.get(language.as_str()).is_some_and(|c| c == text) {
            problems.push(format!("{language}: {text:?} is what Cancel says"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

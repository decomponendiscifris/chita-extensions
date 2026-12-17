//! Text in the user's language. An extension writes its text in English and keeps the
//! translations in its manifest (`strings`: language → English → translation, signed with
//! it); Chita translates what it shows from the manifest (titles of screens, commands,
//! columns) and tells every call the language it shows (`language` in each argument), and
//! the extension translates the rest with [`tr`] and [`tr_with`] from the same table, which
//! the module carries (`extension!(strings = include_str!("../extension.json"); …)`).
//!
//! Placeholders are names in braces (`{count} ahead of {upstream}`): a translation may move
//! them, never drop or add one (`chita ext check` and Chita refuse a manifest where it
//! does). A missing translation shows the English.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Language → English → translation.
type Table = BTreeMap<String, BTreeMap<String, String>>;

static TABLE: OnceLock<Table> = OnceLock::new();

thread_local! {
    /// The language of the call being answered ("it", "pt-BR"; empty: English).
    static LANGUAGE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Keeps the translations from the manifest's text (its `strings`), once.
#[doc(hidden)]
pub fn register(manifest: &str) {
    TABLE.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct Strings {
            #[serde(default)]
            strings: Table,
        }
        serde_json::from_str::<Strings>(manifest)
            .map(|s| s.strings)
            .unwrap_or_default()
    });
}

/// The language the user reads, for this call.
pub fn language() -> String {
    LANGUAGE.with(|l| l.borrow().clone())
}

/// Sets the language for what follows (the SDK does it from each call's argument; tests
/// may too).
pub fn set_language(language: &str) {
    LANGUAGE.with(|l| *l.borrow_mut() = language.to_owned());
}

/// `text` in the user's language: the translation for their language, else for its base
/// language ("pt" for "pt-BR"), else `text`.
pub fn tr(text: &str) -> String {
    translation(text).unwrap_or_else(|| text.to_owned())
}

/// [`tr`], then each `{name}` replaced by its value.
pub fn tr_with(text: &str, values: &[(&str, &str)]) -> String {
    fill(&tr(text), values)
}

/// [`tr`] for an English text that's said differently depending on what it's about
/// ("Open" as a list of pull requests and as a list of issues, where a language gives
/// them different genders): its key in `strings` is `context|text`
/// (`"issues|Open"`), shown as `text` where there's no translation.
pub fn tr_in(context: &str, text: &str) -> String {
    translation(&format!("{context}|{text}")).unwrap_or_else(|| text.to_owned())
}

/// [`tr_in`], then each `{name}` replaced by its value.
pub fn tr_in_with(context: &str, text: &str, values: &[(&str, &str)]) -> String {
    fill(&tr_in(context, text), values)
}

/// The translation of `key` for the user's language or its base language, if any.
fn translation(key: &str) -> Option<String> {
    let language = language();
    if language.is_empty() {
        return None;
    }
    let table = TABLE.get()?;
    let base = language.split('-').next().unwrap_or_default();
    table
        .get(&language)
        .and_then(|t| t.get(key))
        .or_else(|| table.get(base).and_then(|t| t.get(key)))
        .cloned()
}

/// `text` with each `{name}` replaced by its value (a value is never read for braces).
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                match values.iter().find(|(n, _)| *n == name) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The placeholders of `text` (`{name}`), sorted: a translation must have the same.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        names.push(&after[..close]);
        rest = &after[close + 1..];
    }
    names.sort_unstable();
    names
}

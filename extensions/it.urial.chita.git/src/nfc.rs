//! Names in Unicode's composed form (NFC), as git reports them on a Mac
//! (`core.precomposeUnicode`): a name the file system keeps decomposed ("e" and a combining
//! accent) is matched with git's. Composition only, with marks put in their canonical order
//! first, which takes both forms to one; pure, with its tables in `nfc_tables.rs`.

use std::borrow::Cow;

#[rustfmt::skip]
#[path = "nfc_tables.rs"]
mod tables;

/// `text` composed: unchanged (and not copied) when it's ASCII or composed already.
pub fn nfc(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut chars: Vec<char> = text.chars().collect();
    reorder(&mut chars);
    let composed = compose(&chars);
    if composed.iter().copied().eq(text.chars()) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(composed.into_iter().collect())
    }
}

/// A character's canonical combining class (0 for a starter).
fn class(c: char) -> u8 {
    let c = c as u32;
    if c < 0x300 {
        return 0;
    }
    match tables::CLASSES.binary_search_by(|(first, last, _)| {
        if *last < c {
            std::cmp::Ordering::Less
        } else if *first > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => tables::CLASSES[i].2,
        Err(_) => 0,
    }
}

/// Each run of marks in the order of their classes (a stable sort, as Unicode says).
fn reorder(chars: &mut [char]) {
    let mut start = 0;
    while start < chars.len() {
        if class(chars[start]) == 0 {
            start += 1;
            continue;
        }
        let end = chars[start..]
            .iter()
            .position(|c| class(*c) == 0)
            .map_or(chars.len(), |n| start + n);
        chars[start..end].sort_by_key(|c| class(*c));
        start = end;
    }
}

// Hangul syllables are composed by arithmetic.
const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const S_COUNT: u32 = L_COUNT * V_COUNT * T_COUNT;

/// The character `first` and `second` make together, if they make one.
fn pair(first: char, second: char) -> Option<char> {
    let (a, b) = (first as u32, second as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return char::from_u32(S_BASE + ((a - L_BASE) * V_COUNT + (b - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return char::from_u32(a + (b - T_BASE));
    }
    tables::COMPOSE
        .binary_search_by(|(x, y, _)| (*x, *y).cmp(&(a, b)))
        .ok()
        .and_then(|i| char::from_u32(tables::COMPOSE[i].2))
}

/// Unicode's canonical composition: a mark joins the starter before it unless a mark of
/// the same class or a starter comes between them.
fn compose(chars: &[char]) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut starter: Option<usize> = None;
    // The class of the last character kept after the starter; `None` right after it.
    let mut last: Option<u8> = None;
    for &c in chars {
        let cc = class(c);
        if let Some(at) = starter {
            let open = match last {
                None => true,
                Some(lc) => lc < cc,
            };
            if open && let Some(both) = pair(out[at], c) {
                out[at] = both;
                continue;
            }
        }
        if cc == 0 {
            starter = Some(out.len());
            last = None;
        } else {
            last = Some(cc);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::nfc;

    #[test]
    fn decomposed_names_are_composed_and_composed_ones_stay() {
        assert_eq!(nfc("caf\u{65}\u{301}.txt"), "caf\u{e9}.txt");
        assert!(matches!(
            nfc("caf\u{e9}.txt"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert!(matches!(nfc("plain.txt"), std::borrow::Cow::Borrowed(_)));
        // Marks in another order: put in theirs first (dot below, 220, before circumflex, 230).
        assert_eq!(nfc("a\u{302}\u{323}"), "\u{1ead}");
        assert_eq!(nfc("a\u{323}\u{302}"), "\u{1ead}");
        // Two marks that don't make one character with it: the first joins, the second stays.
        assert_eq!(nfc("e\u{301}\u{301}"), "\u{e9}\u{301}");
        // Hangul, from its letters.
        assert_eq!(nfc("\u{1112}\u{1161}\u{11ab}"), "\u{d55c}");
        // An excluded composition stays apart.
        assert_eq!(nfc("\u{5d9}\u{5b4}"), "\u{5d9}\u{5b4}");
        assert_eq!(
            nfc("Übersicht \u{65e5}\u{672c}"),
            "Übersicht \u{65e5}\u{672c}"
        );
    }
}

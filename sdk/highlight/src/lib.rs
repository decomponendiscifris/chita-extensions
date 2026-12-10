//! Syntax highlighting for diffs and file previews, with tree-sitter grammars.
//!
//! Text is parsed with a language's grammar and given, for each line, the runs that have a
//! [`Style`], in UTF-16 units from the line's start (what AppKit's strings count). This part
//! knows no grammar: [`configure`] prepares one, [`run`] colors text with it (and with the
//! grammars it embeds), [`fragment`] handles part of a file. Two things are built on it:
//!
//! - with the `builtin` feature (the default), the languages Chita carries:
//!   [`highlight`] picks one by the file's name, languages embedded in others (scripts and
//!   styles in HTML, code blocks in Markdown) are colored with their own grammar;
//! - a language Chita downloads: a WebAssembly module with one grammar, built with this
//!   crate without `builtin`, which gives its runs as [`encode`] writes them.
//!
//! Text without a grammar, or larger than [`MAX_BYTES`], gets `None`: the caller shows it
//! plain.

pub use tree_sitter_highlight::HighlightConfiguration;
use tree_sitter_highlight::{HighlightEvent, Highlighter};

#[cfg(feature = "builtin")]
mod builtin;
#[cfg(feature = "builtin")]
pub use builtin::{handles, highlight, highlight_fragment};

/// Larger text is left plain: parsing it would hold up whoever waits for the colors.
pub const MAX_BYTES: usize = 1 << 20;

/// What a run of text is, which the caller turns into a color. The numbers are what
/// [`encode`] writes: a downloaded language gives them, so they never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Style {
    Keyword = 0,
    String = 1,
    Comment = 2,
    Number = 3,
    Type = 4,
    Function = 5,
    Constant = 6,
    Property = 7,
    Tag = 8,
    Attribute = 9,
    Escape = 10,
    Heading = 11,
    Link = 12,
}

impl Style {
    const ALL: [Style; 13] = [
        Style::Keyword,
        Style::String,
        Style::Comment,
        Style::Number,
        Style::Type,
        Style::Function,
        Style::Constant,
        Style::Property,
        Style::Tag,
        Style::Attribute,
        Style::Escape,
        Style::Heading,
        Style::Link,
    ];

    /// The style a number from [`encode`] stands for.
    pub fn from_code(code: u32) -> Option<Style> {
        Style::ALL.get(usize::try_from(code).ok()?).copied()
    }
}

/// A run of one line with a style: `start` and `len` count UTF-16 units from the line's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub len: u32,
    pub style: Style,
}

/// Capture names the grammars' queries use, most specific first where one name extends
/// another (tree-sitter picks the longest that matches), with the style each gets.
const CAPTURES: &[(&str, Style)] = &[
    ("keyword", Style::Keyword),
    ("conditional", Style::Keyword),
    ("repeat", Style::Keyword),
    ("include", Style::Keyword),
    ("import", Style::Keyword),
    ("preproc", Style::Keyword),
    ("storageclass", Style::Keyword),
    ("supports", Style::Keyword),
    ("media", Style::Keyword),
    ("keyframes", Style::Keyword),
    ("charset", Style::Keyword),
    ("variable.builtin", Style::Keyword),
    // Literal values: numbers, true, false, nil (grammars give them the same capture).
    ("constant.builtin", Style::Number),
    ("boolean", Style::Number),
    ("string", Style::String),
    ("string.regexp", Style::String),
    ("string.special.regex", Style::String),
    ("string.special.symbol", Style::Constant),
    ("string.special.key", Style::Property),
    ("string.escape", Style::Escape),
    ("character", Style::String),
    ("escape", Style::Escape),
    ("comment", Style::Comment),
    ("number", Style::Number),
    ("float", Style::Number),
    ("type", Style::Type),
    ("constructor", Style::Type),
    ("module", Style::Type),
    ("namespace", Style::Type),
    ("function", Style::Function),
    ("method", Style::Function),
    ("constant", Style::Constant),
    ("label", Style::Constant),
    ("property", Style::Property),
    ("field", Style::Property),
    ("attribute", Style::Attribute),
    ("tag", Style::Tag),
    ("markup.heading", Style::Heading),
    ("text.title", Style::Heading),
    ("markup.link", Style::Link),
    ("text.uri", Style::Link),
    ("text.reference", Style::Link),
    ("markup.raw", Style::String),
    ("text.literal", Style::String),
];

/// A grammar ready to color with: its capture names mapped to the styles above. Where
/// patterns match the same node the last one wins, so a language's own queries come after
/// the ones it builds on (`highlights` joins them).
pub fn configure(
    language: tree_sitter::Language,
    name: &str,
    highlights: &str,
    injections: &str,
    locals: &str,
) -> Result<HighlightConfiguration, tree_sitter::QueryError> {
    let names: Vec<&str> = CAPTURES.iter().map(|(name, _)| *name).collect();
    let highlights = with_regexes(&without_spelling(highlights));
    let mut config = HighlightConfiguration::new(language, name, &highlights, injections, locals)?;
    config.configure(&names);
    Ok(config)
}

/// `query` without the captures that are about spelling (`@spell`, `@nospell`, as
/// nvim-treesitter's queries have them): a pattern that captures a comment only for spelling,
/// after the one that colors it, would otherwise take its color away.
fn without_spelling(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_' || c == '-'))
            .unwrap_or(after.len());
        let capture = &after[..end];
        if capture != "spell" && capture != "nospell" {
            out.push('@');
            out.push_str(capture);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// `query` with Neovim's Lua-pattern predicates (`#lua-match?`, `#not-lua-match?`, which
/// tree-sitter doesn't know and so would ignore, applying the pattern everywhere) made
/// regex ones (`#match?`, `#not-match?`): Lua's `%` classes and escapes become a regex's.
fn with_regexes(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(at) = rest.find("lua-match?") {
        let negated = rest[..at].ends_with("#not-");
        let start = if negated { at - 5 } else { at - 1 };
        if !rest[..at].ends_with('#') && !negated {
            out.push_str(&rest[..at + 10]);
            rest = &rest[at + 10..];
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str(if negated { "#not-match?" } else { "#match?" });
        rest = &rest[at + 10..];
        // Up to the pattern's string, then the pattern itself.
        let Some(open) = rest.find('"') else { break };
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
        let mut chars = rest.char_indices();
        let mut end = rest.len();
        let mut in_set = false;
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    end = i + 1;
                    out.push('"');
                    break;
                }
                '\\' => {
                    out.push('\\');
                    if let Some((_, next)) = chars.next() {
                        out.push(next);
                    }
                }
                '[' => {
                    in_set = true;
                    out.push(c);
                }
                ']' => {
                    in_set = false;
                    out.push(c);
                }
                '%' => {
                    let Some((_, class)) = chars.next() else {
                        break;
                    };
                    let set = match class {
                        'a' => "A-Za-z",
                        'd' => "0-9",
                        'l' => "a-z",
                        'u' => "A-Z",
                        'w' => "A-Za-z0-9",
                        'x' => "A-Fa-f0-9",
                        's' => " \\t\\n\\r",
                        'p' => "!-/:-@\\[-`{-~",
                        _ => "",
                    };
                    if set.is_empty() {
                        // An escaped character: itself, escaped for a regex.
                        out.push_str("\\\\");
                        out.push(class);
                    } else if in_set {
                        out.push_str(set);
                    } else {
                        out.push('[');
                        out.push_str(set);
                        out.push(']');
                    }
                }
                _ => out.push(c),
            }
        }
        rest = &rest[end.min(rest.len())..];
    }
    out.push_str(rest);
    out
}

/// `source`'s styled runs, one list per line (lines end at `\n`; a `\r` before it belongs to
/// the line), colored with `config` (kept for good, as grammars are), and with what `inject` gives for the languages it
/// embeds (by the name the injection query gives). `None` when `source` is too large or
/// can't be parsed.
pub fn run(
    config: &'static HighlightConfiguration,
    source: &str,
    mut inject: impl FnMut(&str) -> Option<&'static HighlightConfiguration> + 'static,
) -> Option<Vec<Vec<Span>>> {
    if source.len() > MAX_BYTES {
        return None;
    }
    let mut highlighter = Highlighter::new();
    let events = highlighter
        .highlight(config, source.as_bytes(), None, None, move |name| {
            inject(name)
        })
        .ok()?;
    let mut lines = Lines::new(source);
    let mut stack: Vec<Style> = Vec::new();
    for event in events {
        match event.ok()? {
            HighlightEvent::HighlightStart(highlight) => {
                stack.push(
                    CAPTURES
                        .get(highlight.0)
                        .map_or(Style::Keyword, |(_, style)| *style),
                );
            }
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => lines.run(start, end, stack.last().copied()),
        }
    }
    Some(lines.finish())
}

/// Colors part of a file (a side of a diff's hunk) with `whole`, which colors text as a
/// file. The part may start inside something it doesn't show the start of: a parser that
/// meets `}` or `</div>` first can leave the lines after it uncolored. When the part doesn't
/// start at its least indented line, the lines from the first least indented line that
/// doesn't close something are colored again on their own, and keep those colors.
pub fn fragment(
    source: &str,
    whole: impl Fn(&str) -> Option<Vec<Vec<Span>>>,
) -> Option<Vec<Vec<Span>>> {
    let mut lines = whole(source)?;
    let Some(anchor) = anchor(source) else {
        return Some(lines);
    };
    let offset = source
        .split('\n')
        .take(anchor)
        .map(|line| line.len() + 1)
        .sum::<usize>();
    if let Some(rest) = source.get(offset..).and_then(&whole) {
        lines.truncate(anchor);
        lines.extend(rest);
    }
    Some(lines)
}

/// What a downloaded language's `highlight` gives back: `text` (a file, or with `fragment`
/// part of one) colored with `config`, encoded, or `None` to leave it plain.
pub fn language(
    config: Option<&'static HighlightConfiguration>,
    text: &str,
    fragment: bool,
) -> Option<String> {
    let config = config?;
    let whole = |text: &str| run(config, text, |_| None);
    let lines = if fragment {
        crate::fragment(text, whole)
    } else {
        whole(text)
    }?;
    Some(encode(&lines))
}

/// Runs as a downloaded language gives them back: a JSON array with one array per line, of
/// `start, length, style` numbers one after the other (`[[0,2,0,3,4,1],[]]`). Compact, and
/// read back with [`decode`].
pub fn encode(lines: &[Vec<Span>]) -> String {
    let mut out = String::with_capacity(lines.len() * 8);
    out.push('[');
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        for (j, span) in line.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&format!("{},{},{}", span.start, span.len, span.style as u8));
        }
        out.push(']');
    }
    out.push(']');
    out
}

/// What [`encode`] wrote, or `None` when it isn't that (a broken or wrong language).
pub fn decode(text: &str) -> Option<Vec<Vec<Span>>> {
    let lines: Vec<Vec<u32>> = serde_json::from_str(text).ok()?;
    lines
        .into_iter()
        .map(|numbers| {
            let (runs, rest) = numbers.as_chunks::<3>();
            if !rest.is_empty() {
                return None;
            }
            runs.iter()
                .map(|&[start, len, style]| {
                    Some(Span {
                        start,
                        len,
                        style: Style::from_code(style)?,
                    })
                })
                .collect()
        })
        .collect()
}

/// The line a parser should start again from: the first of the least indented lines with
/// text that doesn't close a block, tag or call, when it isn't the first line with text.
fn anchor(source: &str) -> Option<usize> {
    let lines: Vec<&str> = source.split('\n').collect();
    let has_text = |line: &str| !line.trim().is_empty();
    let indent = |line: &str| line.len() - line.trim_start().len();
    let closes = |line: &str| {
        let text = line.trim_start();
        text.starts_with(['}', ')', ']'])
            || text.starts_with("</")
            || text.starts_with("*/")
            || text.starts_with("end")
    };
    let least = lines
        .iter()
        .filter(|line| has_text(line))
        .map(|line| indent(line))
        .min()?;
    let first = lines.iter().position(|line| has_text(line))?;
    let found = lines
        .iter()
        .position(|line| has_text(line) && indent(line) == least && !closes(line))?;
    (found > first).then_some(found)
}

/// Turns byte ranges in order into runs per line, in UTF-16 units.
struct Lines<'a> {
    source: &'a str,
    /// How far the source has been read, in bytes.
    at: usize,
    /// Where `at` is in its line, in UTF-16 units.
    column: u32,
    out: Vec<Vec<Span>>,
}

impl<'a> Lines<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            at: 0,
            column: 0,
            out: vec![Vec::new()],
        }
    }

    /// Reads `start..end` (bytes, on character boundaries, never before what was read) and
    /// records it with `style` if it has one.
    fn run(&mut self, start: usize, end: usize, style: Option<Style>) {
        if start > self.at {
            self.advance(start, None);
        }
        self.advance(end, style);
    }

    fn advance(&mut self, to: usize, style: Option<Style>) {
        let Some(text) = self.source.get(self.at..to) else {
            return;
        };
        let mut from = self.column;
        for ch in text.chars() {
            if ch == '\n' {
                self.push(from, style);
                self.out.push(Vec::new());
                self.column = 0;
                from = 0;
            } else {
                self.column += if ch.len_utf16() == 2 { 2 } else { 1 };
            }
        }
        self.push(from, style);
        self.at = to;
    }

    /// Records `from..column` of the current line, joined to the run before it when they touch
    /// and share a style.
    fn push(&mut self, from: u32, style: Option<Style>) {
        let (Some(style), Some(line)) = (style, self.out.last_mut()) else {
            return;
        };
        if self.column <= from {
            return;
        }
        if let Some(last) = line.last_mut()
            && last.style == style
            && last.start + last.len == from
        {
            last.len = self.column - last.start;
            return;
        }
        line.push(Span {
            start: from,
            len: self.column - from,
            style,
        });
    }

    fn finish(self) -> Vec<Vec<Span>> {
        self.out
    }
}

#[cfg(all(test, feature = "builtin"))]
mod tests;

/// For a language's tests: checks that its colors are what they should be.
#[doc(hidden)]
pub mod testing {
    use super::*;

    /// The text of each run of `line`, with its style.
    pub fn runs(source: &str, spans: &[Vec<Span>], line: usize) -> Vec<(String, Style)> {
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

    /// Panics unless `text` on `line` of `source` is colored as `style`, as a downloaded
    /// language gives it (through its encoding, as a file and as part of one).
    pub fn has(
        source: &str,
        config: Option<&'static HighlightConfiguration>,
        line: usize,
        text: &str,
        style: Style,
    ) {
        for fragment in [false, true] {
            let spans = language(config, source, fragment)
                .and_then(|runs| decode(&runs))
                .unwrap_or_else(|| panic!("no colors"));
            let found = runs(source, &spans, line);
            assert!(
                found.iter().any(|(t, s)| t == text && *s == style),
                "line {line}: {text:?} as {style:?} not in {found:?}"
            );
        }
    }
}

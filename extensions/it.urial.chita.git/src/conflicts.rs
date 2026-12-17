//! The places git marked in a file it couldn't merge (`<<<<<<<`, `=======`, `>>>>>>>`, and
//! `|||||||` with the common version when `merge.conflictStyle` asks), and the file once
//! one of them is settled: the current side, the incoming one, or both.

use chita_ext_sdk::{Action, Post, Screen, ScreenRow, Section, tr, tr_with};

/// A marked place: where it is, and what each side has there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The line of its `<<<<<<<`, from 1.
    pub line: usize,
    /// What the markers call each side ("HEAD", a branch, a commit).
    pub current_label: String,
    pub incoming_label: String,
    /// Each side's lines, as written (line endings kept).
    pub current: String,
    pub base: Option<String>,
    pub incoming: String,
}

/// How a place is settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Current,
    Incoming,
    /// The current side, then the incoming one.
    Both,
    /// The incoming side, then the current one.
    BothIncomingFirst,
}

impl Choice {
    pub fn from_command(command: &str) -> Option<Choice> {
        Some(match command {
            "conflict-current" => Choice::Current,
            "conflict-incoming" => Choice::Incoming,
            "conflict-both" => Choice::Both,
            "conflict-both-incoming" => Choice::BothIncomingFirst,
            _ => return None,
        })
    }
}

/// A marker: `size` of its character at the start of a line (seven, or what the file's
/// `conflict-marker-size` attribute says), then a space, or the line's end (git writes
/// `=======` alone).
fn marker(line: &str, c: char, size: usize) -> Option<&str> {
    let rest = line.strip_prefix(&c.to_string().repeat(size))?;
    if rest.starts_with(c) {
        return None;
    }
    let rest = rest.trim_end_matches(['\n', '\r']);
    match rest.strip_prefix(' ') {
        Some(label) => Some(label),
        None if rest.is_empty() => Some(""),
        None => None,
    }
}

/// The versions of both sides, current and incoming, when they can be had.
pub type Sides<'a> = dyn Fn() -> Option<[String; 2]> + 'a;

/// Where the file's places are, by their lines: what comes before each, each, and the
/// rest. `None` when the markers don't pair up (a file that merely shows some, or edited by
/// hand halfway), or when a line of the file that looks like one can't be told from git's by
/// what the `sides` have.
fn pieces(text: &str, sides: &Sides<'_>) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut lines = text.split_inclusive('\n').enumerate();
    while let Some((n, line)) = lines.next() {
        // The opening marker says how long the place's markers are: seven, or more.
        let size = line.chars().take_while(|c| *c == '<').count();
        let Some(current_label) = (size >= 7).then(|| marker(line, '<', size)).flatten() else {
            // The end of a place that has no start.
            if marker(line, '>', 7).is_some_and(|label| !label.is_empty()) {
                return None;
            }
            plain.push_str(line);
            continue;
        };
        let mut raw = line.to_owned();
        let mut inside: Vec<&str> = Vec::new();
        let mut base_at = None;
        // Where the sides may part.
        let mut middles: Vec<usize> = Vec::new();
        let mut incoming_label = None;
        for (_, line) in lines.by_ref() {
            raw.push_str(line);
            if marker(line, '<', size).is_some() {
                // One inside another: not git's.
                return None;
            }
            if marker(line, '|', size).is_some() && base_at.is_none() {
                // What comes before it is the current side's.
                base_at = Some(inside.len());
                middles.clear();
            } else if marker(line, '=', size) == Some("") {
                middles.push(inside.len());
            } else if !middles.is_empty()
                && let Some(label) = marker(line, '>', size)
            {
                incoming_label = Some(label.to_owned());
                break;
            }
            inside.push(line);
        }
        let incoming_label = incoming_label?;
        let parted = |middle: usize| {
            let current = inside[..base_at.unwrap_or(middle)].concat();
            let base = base_at.map(|at| inside[at + 1..middle].concat());
            (current, base, inside[middle + 1..].concat())
        };
        let (current, base, incoming) = match middles.as_slice() {
            [one] => parted(*one),
            several => {
                let [ours, theirs] = sides()?;
                let mut fitting = several
                    .iter()
                    .map(|at| parted(*at))
                    .filter(|place| has_lines(&ours, &place.0) && has_lines(&theirs, &place.2));
                let only = fitting.next()?;
                if fitting.next().is_some() {
                    return None;
                }
                only
            }
        };
        out.push(Piece::Plain(std::mem::take(&mut plain)));
        out.push(Piece::Marked(
            Conflict {
                line: n + 1,
                current_label: current_label.trim_end().to_owned(),
                incoming_label: incoming_label.trim_end().to_owned(),
                current,
                base,
                incoming,
            },
            raw,
        ));
    }
    out.push(Piece::Plain(plain));
    Some(out)
}

/// Whether `part`, whole lines, is somewhere in `text`, line endings aside.
fn has_lines(text: &str, part: &str) -> bool {
    let plain = |t: &str| format!("\n{}\n", t.replace("\r\n", "\n").trim_end_matches('\n'));
    part.is_empty() || plain(text).contains(&plain(part))
}

#[derive(Debug)]
enum Piece {
    Plain(String),
    /// A place, and its text as git wrote it, markers and all.
    Marked(Conflict, String),
}

/// The places marked in `text`, in order; `None` when they can't be told ([`pieces`]).
pub fn find(text: &str, sides: &Sides<'_>) -> Option<Vec<Conflict>> {
    let places = pieces(text, sides)?.into_iter().filter_map(|p| match p {
        Piece::Marked(c, _) => Some(c),
        Piece::Plain(_) => None,
    });
    Some(places.collect())
}

/// `text` with the place whose `<<<<<<<` is on `line` settled as `choice`; `None` when
/// there's no such place (the file changed meanwhile).
pub fn settle(text: &str, line: usize, choice: Choice, sides: &Sides<'_>) -> Option<String> {
    let pieces = pieces(text, sides)?;
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    for piece in pieces {
        match piece {
            Piece::Plain(t) => out.push_str(&t),
            Piece::Marked(c, _) if c.line == line => {
                found = true;
                let (first, second) = match choice {
                    Choice::Current => (c.current.as_str(), ""),
                    Choice::Incoming => (c.incoming.as_str(), ""),
                    Choice::Both => (c.current.as_str(), c.incoming.as_str()),
                    Choice::BothIncomingFirst => (c.incoming.as_str(), c.current.as_str()),
                };
                out.push_str(first);
                // Both sides end their last line, so neither runs into the other.
                if !second.is_empty() && !first.is_empty() && !first.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(second);
            }
            // Left as git wrote it.
            Piece::Marked(_, raw) => out.push_str(&raw),
        }
    }
    found.then_some(out)
}

fn lines(text: &str) -> usize {
    text.lines().count()
}

fn count(n: usize) -> String {
    match n {
        0 => tr("nothing"),
        1 => tr("1 line"),
        n => tr_with("{count} lines", &[("count", &n.to_string())]),
    }
}

/// The screen of a file's places (`name` as shown). `none`: what to say when there are none.
pub fn screen(name: &str, conflicts: &[Conflict], none: String) -> Screen {
    let screen = Screen::new()
        .heading(
            name,
            tr("Choose what to keep at each place both sides changed."),
            "exclamationmark.triangle.fill",
            "red",
        )
        .inspector("conflict-sides")
        .detail_beside()
        .toolbar(Action::show_screen("changes", tr("Changes")).symbol("pencil.line"));
    if conflicts.is_empty() {
        return screen.empty(none).empty_symbol("checkmark.circle").toolbar(
            Action::new("conflict-resolved", tr("Mark Resolved"))
                .symbol("checkmark")
                .prominent(),
        );
    }
    let mut section = Section::new("places", tr("Places to Choose"));
    for c in conflicts {
        let current = c.current_label.as_str();
        let incoming = c.incoming_label.as_str();
        section = section.row(
            ScreenRow::new(
                format!("conflict:{}", c.line),
                tr_with("Line {line}", &[("line", &c.line.to_string())]),
            )
            .subtitle(tr_with(
                "Current: {current} \u{00B7} Incoming: {incoming}",
                &[
                    ("current", &count(lines(&c.current))),
                    ("incoming", &count(lines(&c.incoming))),
                ],
            ))
            .symbol("arrow.triangle.merge", "red")
            .action(
                Action::new(
                    "conflict-current",
                    tr_with("Keep Current ({side})", &[("side", short(current))]),
                )
                .symbol("arrow.left.circle"),
            )
            .action(
                Action::new(
                    "conflict-incoming",
                    tr_with("Keep Incoming ({side})", &[("side", short(incoming))]),
                )
                .symbol("arrow.right.circle"),
            )
            .action(
                Action::new("conflict-both", tr("Keep Both, Current First"))
                    .symbol("square.stack")
                    .group("both"),
            )
            .action(
                Action::new("conflict-both-incoming", tr("Keep Both, Incoming First"))
                    .symbol("square.stack")
                    .group("both"),
            )
            .primary("conflict-current"),
        );
    }
    screen.section(section)
}

/// A marker's label, short enough for a button: a commit's hash and subject ("a1b2c3d
/// Fix it") become the hash.
fn short(label: &str) -> &str {
    let first = label.split_whitespace().next().unwrap_or(label);
    let hash = first.len() >= 7 && first.bytes().all(|b| b.is_ascii_hexdigit());
    if hash || label.chars().count() > 30 {
        first
    } else {
        label
    }
}

/// What each side has at a place, for the Inspector, in a fixed-width font.
pub fn sides(c: &Conflict) -> Vec<Post> {
    let side = |title: String, text: &str, symbol: &str, color: &str| {
        let post = Post::new(title, "").symbol(symbol, color);
        if text.is_empty() {
            Post {
                text: tr("Nothing here on this side."),
                ..post
            }
        } else {
            post.quote(text.trim_end_matches(['\n', '\r']))
        }
    };
    let mut posts = vec![
        side(
            tr_with("Current ({side})", &[("side", &c.current_label)]),
            &c.current,
            "arrow.left.circle",
            "blue",
        ),
        side(
            tr_with("Incoming ({side})", &[("side", &c.incoming_label)]),
            &c.incoming,
            "arrow.right.circle",
            "orange",
        ),
    ];
    if let Some(base) = &c.base {
        posts.push(side(
            tr("Before Either Changed It"),
            base,
            "circle.dashed",
            "gray",
        ));
    }
    posts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(text: &str) -> Option<Vec<Conflict>> {
        find(text, &|| None)
    }

    /// A heading's underline is as git's own middle marker: the sides tell them apart.
    #[test]
    fn a_line_of_the_file_that_looks_like_a_marker_is_the_file_s() {
        let text = "<<<<<<< HEAD\nInstall\n=======\nrun make\n=======\nrun ninja\n>>>>>>> up\n";
        let sides = |ours: &str, theirs: &str| Some([ours.to_owned(), theirs.to_owned()]);
        let ours = || sides("Install\r\n=======\r\nrun make\r\nend\r\n", "run ninja\n");
        let kept = settle(text, 1, Choice::Current, &ours).unwrap();
        assert_eq!(kept, "Install\n=======\nrun make\n");
        let theirs = || sides("Install\n", "run make\n=======\nrun ninja");
        let kept = settle(text, 1, Choice::Incoming, &theirs).unwrap();
        assert_eq!(kept, "run make\n=======\nrun ninja\n");
        // Nothing to go by, or both would do.
        assert_eq!(places(text), None);
        let all = "Install\n=======\nrun make\n=======\nrun ninja\n";
        assert_eq!(find(text, &|| sides(all, all)), None);
        // Before the common version it's the current side's.
        let text = "<<<<<<< a\nT\n=======\n||||||| b\nT\n=======\nU\n>>>>>>> c\n";
        let place = &places(text).unwrap()[0];
        assert_eq!((&*place.current, &*place.incoming), ("T\n=======\n", "U\n"));
    }

    const TEXT: &str = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\nmore\n>>>>>>> feature\nb\n<<<<<<< HEAD\nx\n||||||| 1234567\nbase\n=======\n>>>>>>> 89abcde Fix it\nc";

    #[test]
    fn markers_of_another_size_are_read_as_the_file_has_them() {
        // `conflict-marker-size=10` in .gitattributes; a line of seven inside is text.
        let text =
            "a\n<<<<<<<<<< HEAD\nours\n<<<<<<< not one\n==========\ntheirs\n>>>>>>>>>> topic\nz\n";
        let found = places(text).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].current, "ours\n<<<<<<< not one\n");
        assert_eq!(found[0].incoming, "theirs\n");
        assert_eq!(found[0].incoming_label, "topic");
        assert_eq!(
            settle(text, 2, Choice::Incoming, &|| None).as_deref(),
            Some("a\ntheirs\nz\n")
        );
    }

    #[test]
    fn places_are_found_with_both_sides_and_the_common_version() {
        let found = places(TEXT).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            (
                found[0].line,
                found[0].current.as_str(),
                found[0].incoming.as_str()
            ),
            (2, "mine\n", "theirs\nmore\n")
        );
        assert_eq!(found[0].incoming_label, "feature");
        assert_eq!(found[1].base.as_deref(), Some("base\n"));
        assert_eq!(
            (found[1].current.as_str(), found[1].incoming.as_str()),
            ("x\n", "")
        );
        assert_eq!(short(&found[1].incoming_label), "89abcde");
    }

    #[test]
    fn a_place_is_settled_and_the_others_stay_as_git_wrote_them() {
        let current = settle(TEXT, 2, Choice::Current, &|| None).unwrap();
        assert!(current.starts_with(
            "a\nmine\nb\n<<<<<<< HEAD\nx\n||||||| 1234567\nbase\n=======\n>>>>>>> 89abcde Fix it\nc"
        ));
        let left = places(&current).unwrap();
        assert_eq!((left.len(), left[0].line), (1, 4));
        let both = settle(&current, 4, Choice::BothIncomingFirst, &|| None).unwrap();
        assert_eq!(both, "a\nmine\nb\nx\nc");
        assert_eq!(
            settle(TEXT, 2, Choice::Incoming, &|| None)
                .unwrap()
                .lines()
                .take(4)
                .collect::<Vec<_>>(),
            ["a", "theirs", "more", "b"]
        );
        assert_eq!(
            settle(TEXT, 2, Choice::Both, &|| None)
                .unwrap()
                .lines()
                .take(5)
                .collect::<Vec<_>>(),
            ["a", "mine", "theirs", "more", "b"]
        );
        // The file changed: nothing there now.
        assert_eq!(settle(TEXT, 5, Choice::Current, &|| None), None);
    }

    #[test]
    fn markers_that_dont_pair_up_are_left_alone() {
        assert!(places("<<<<<<< HEAD\nonly\n").is_none());
        assert!(places("=======\nheading underline\n").unwrap().is_empty());
        assert!(places("<<<<<<<< eight\n=======\n>>>>>>> x\n").is_none());
        assert!(places("a\n=======\nb\n>>>>>>> theirs\n").is_none());
        // Windows line endings stay.
        let crlf = "<<<<<<< HEAD\r\na\r\n=======\r\nb\r\n>>>>>>> x\r\nz\r\n";
        assert_eq!(
            settle(crlf, 1, Choice::Incoming, &|| None).unwrap(),
            "b\r\nz\r\n"
        );
    }
}

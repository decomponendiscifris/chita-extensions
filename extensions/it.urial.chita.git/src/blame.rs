//! Who changed each line of a file: `git blame --porcelain` read into runs of lines that
//! came from the same commit, one row each.

use chita_ext_sdk::{Action, Screen, ScreenRow, Section, tr, tr_with};
use std::collections::HashMap;

/// Lines one after the other that the same commit last changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub hash: String,
    /// The first line's number in the file as it is, from 1.
    pub first: usize,
    pub count: usize,
    /// The first line of the run that isn't blank, trimmed.
    pub text: String,
    pub author: String,
    pub time: i64,
    pub summary: String,
    /// The file's name in that commit.
    pub then: String,
}

impl Run {
    /// Lines git hasn't seen in a commit: changed in the folder, not committed.
    pub fn uncommitted(&self) -> bool {
        self.hash.bytes().all(|b| b == b'0')
    }

    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

/// What a commit's first header in the stream says about it.
#[derive(Default, Clone)]
struct About {
    author: String,
    time: i64,
    summary: String,
    file: String,
}

/// The longest a row's title gets, in characters.
const TITLE: usize = 120;

/// Reads `git blame --porcelain`: a header ("<hash> <then> <now> [<lines>]"), what git
/// says about the commit the first time it comes (author, time, summary, filename…), then
/// the line itself after a tab.
pub fn parse(porcelain: &str) -> Vec<Run> {
    let mut abouts: HashMap<&str, About> = HashMap::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut lines = porcelain.lines();
    while let Some(header) = lines.next() {
        let mut words = header.split(' ');
        let (Some(hash), Some(_), Some(now)) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        let Ok(now) = now.parse::<usize>() else {
            continue;
        };
        if !(hash.len() == 40 || hash.len() == 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let about = abouts.entry(hash).or_default();
        let mut text = "";
        for line in lines.by_ref() {
            if let Some(content) = line.strip_prefix('\t') {
                text = content;
                break;
            }
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "author" => about.author = value.to_owned(),
                "author-time" => about.time = value.parse().unwrap_or(0),
                "summary" => about.summary = value.to_owned(),
                "filename" => about.file = value.to_owned(),
                _ => {}
            }
        }
        let about = about.clone();
        match runs.last_mut() {
            Some(run) if run.hash == hash && run.first + run.count == now => {
                run.count += 1;
                if run.text.is_empty() {
                    run.text = title(text);
                }
            }
            _ => runs.push(Run {
                hash: hash.to_owned(),
                first: now,
                count: 1,
                text: title(text),
                author: about.author,
                time: about.time,
                summary: about.summary,
                then: about.file,
            }),
        }
    }
    runs
}

fn title(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= TITLE {
        line.to_owned()
    } else {
        let mut cut: String = line.chars().take(TITLE - 1).collect();
        cut.push('\u{2026}');
        cut
    }
}

/// The screen's item: the file, and the commit to look from when it isn't the latest
/// (after a unit separator).
pub fn item(name: &str, at: Option<&str>) -> String {
    match at {
        Some(at) => format!("{name}\u{1f}{at}"),
        None => name.to_owned(),
    }
}

/// The item of the History of These Lines screen: lines `first` to `last` of `name`
/// (from the repository's root), as the file is now.
pub fn lines_item(name: &str, first: usize, last: usize) -> String {
    format!("{name}\u{1f}{first},{last}")
}

/// The file and the lines a History of These Lines item names.
pub fn read_lines_item(item: &str) -> Option<(&str, usize, usize)> {
    let (name, range) = item.split_once('\u{1f}')?;
    let (first, last) = range.split_once(',')?;
    let (first, last) = (first.parse().ok()?, last.parse().ok()?);
    (!name.is_empty() && first >= 1 && last >= first).then_some((name, first, last))
}

/// The History of These Lines screen: the commits that changed them, newest first.
pub fn lines_screen(
    name: &str,
    first: usize,
    last: usize,
    commits: &[crate::history::Commit],
    branch: Option<&str>,
) -> Screen {
    let file = name.rsplit('/').next().unwrap_or(name);
    let lines = if first == last {
        tr_with(
            "Line {line} of {file}",
            &[("line", &first.to_string()), ("file", file)],
        )
    } else {
        tr_with(
            "Lines {first}\u{2013}{last} of {file}",
            &[
                ("first", &first.to_string()),
                ("last", &last.to_string()),
                ("file", file),
            ],
        )
    };
    Screen::new()
        .multiple()
        .inspector("commit-show")
        .detail_beside()
        .empty(tr("No commit changed these lines."))
        .section(crate::history::commit_section(
            "lines", lines, commits, branch,
        ))
}

/// The file and the commit an item names.
pub fn read_item(item: &str) -> (&str, Option<&str>) {
    match item.split_once('\u{1f}') {
        Some((name, at)) if !at.is_empty() => (name, Some(at)),
        Some((name, _)) => (name, None),
        None => (item, None),
    }
}

/// How many rows a page of the screen shows; Show More adds as many.
pub const PAGE: usize = 1500;

/// Whether git, asked for a file's lines, says there are none to have: not in that commit (or
/// it's the first, with none `at` its parent), or no commit yet.
pub fn nothing_there(said: &str, at: Option<&str>) -> bool {
    said.contains("no such path")
        || said.contains("no such ref: HEAD")
        || (at.is_some_and(|at| at.ends_with('^')) && said.contains("revision"))
}

/// The screen: a row for each run, in the file's order; selecting
/// one shows its commit. `shown` is how many runs to show (the rest wait for Show More).
pub fn screen(name: &str, at: Option<&str>, runs: &[Run], shown: usize, copies: bool) -> Screen {
    let short_at = at
        .map(|a| a.trim_end_matches('^'))
        .map(|a| &a[..a.len().min(7)]);
    let mut screen = Screen::new()
        .inspector("commit-show")
        .detail_beside()
        .heading(
            name.rsplit('/').next().unwrap_or(name),
            match short_at {
                Some(commit) => tr_with("Before {commit}", &[("commit", commit)]),
                None => tr("Who changed each line, and in which commit"),
            },
            "person.text.rectangle",
            "gray",
        )
        .empty(match short_at {
            Some(commit) => tr_with(
                "{file} wasn\u{2019}t there before {commit}.",
                &[("file", name), ("commit", commit)],
            ),
            None => tr_with("{file} isn\u{2019}t in any commit yet.", &[("file", name)]),
        });
    if at.is_some() {
        screen = screen.toolbar(
            Action::show_item("blame", name, tr("Latest Version")).symbol("arrow.uturn.forward"),
        );
    }
    screen = screen.toolbar(
        Action::new("blame-options", tr("Lines"))
            .symbol("text.magnifyingglass")
            .menu(vec![
                Action::new("blame-copies", tr("Find Copied Lines")).checked(copies),
            ]),
    );
    if runs.len() > shown {
        screen = screen.toolbar(
            Action::new(chita_ext_sdk::MORE, tr("Show More Lines")).symbol("arrow.down.to.line"),
        );
    }
    let mut section = Section::new("lines", tr("Lines by Commit"));
    for run in runs.iter().take(shown) {
        let mut row = row(name, run);
        // The lines as they are now: their numbers mean nothing in an earlier version.
        if at.is_none() && !run.uncommitted() {
            row = row.action(
                Action::show_item(
                    "lines",
                    &lines_item(name, run.first, run.first + run.count - 1),
                    tr("History of These Lines"),
                )
                .symbol("clock")
                .for_one(),
            );
        }
        section = section.row(row);
    }
    screen.section(section)
}

fn row(name: &str, run: &Run) -> ScreenRow {
    let lines = if run.count == 1 {
        tr_with("Line {line}", &[("line", &run.first.to_string())])
    } else {
        tr_with(
            "Lines {first}\u{2013}{last}",
            &[
                ("first", &run.first.to_string()),
                ("last", &(run.first + run.count - 1).to_string()),
            ],
        )
    };
    let title = if run.text.is_empty() {
        tr("Blank lines")
    } else {
        run.text.clone()
    };
    let id = format!("{}\u{1f}{}", run.hash, run.first);
    if run.uncommitted() {
        return ScreenRow::new(id, title)
            .subtitle(format!("{lines} \u{00B7} {}", tr("Not committed yet")))
            .symbol("pencil", "orange");
    }
    let mut subtitle = format!(
        "{lines} \u{00B7} {} \u{00B7} {} \u{00B7} {}",
        run.short(),
        run.author,
        run.summary
    );
    let then = if run.then.is_empty() {
        name
    } else {
        run.then.as_str()
    };
    if then != name {
        subtitle.push_str(" \u{00B7} ");
        subtitle.push_str(&tr_with(
            "as {file}",
            &[("file", then.rsplit('/').next().unwrap_or(then))],
        ));
    }
    ScreenRow::new(id, title)
        .subtitle(subtitle)
        .time(run.time)
        .symbol("text.alignleft", "gray")
        .action(
            Action::show_item(
                "blame",
                &item(then, Some(&format!("{}^", run.hash))),
                tr("Before This Commit"),
            )
            .symbol("clock.arrow.circlepath"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";
    const Z: &str = "0000000000000000000000000000000000000000";

    fn porcelain() -> String {
        [
            format!("{A} 1 1 2"),
            "author Ann".into(),
            "author-time 100".into(),
            "summary First".into(),
            "filename old.rs".into(),
            "\tfn main() {".into(),
            format!("{A} 2 2"),
            "\t".into(),
            format!("{B} 3 3 1"),
            "author Bo".into(),
            "author-time 200".into(),
            "summary Second".into(),
            "previous 1111111111111111111111111111111111111111 old.rs".into(),
            "filename new.rs".into(),
            "\t    println!(\"hi\");".into(),
            format!("{A} 3 4 1"),
            "filename old.rs".into(),
            "\t}".into(),
            format!("{Z} 5 5 1"),
            "author Not Committed Yet".into(),
            "summary Version of new.rs from new.rs".into(),
            "filename new.rs".into(),
            "\t// later".into(),
        ]
        .join("\n")
    }

    #[test]
    fn lines_from_the_same_commit_make_one_run() {
        let runs = parse(&porcelain());
        let summary: Vec<(&str, usize, usize, &str)> = runs
            .iter()
            .map(|r| (r.short(), r.first, r.count, r.text.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("1111111", 1, 2, "fn main() {"),
                ("2222222", 3, 1, "println!(\"hi\");"),
                ("1111111", 4, 1, "}"),
                ("0000000", 5, 1, "// later"),
            ]
        );
        // What git said the first time a commit came holds for its later lines.
        assert_eq!(
            (
                runs[2].author.as_str(),
                runs[2].time,
                runs[2].summary.as_str()
            ),
            ("Ann", 100, "First")
        );
        assert_eq!(runs[0].then, "old.rs");
        assert!(runs[3].uncommitted() && !runs[0].uncommitted());
    }

    #[test]
    fn the_screen_shows_a_row_a_run_and_goes_back_before_a_commit() {
        let runs = parse(&porcelain());
        let screen = screen("new.rs", None, &runs, PAGE, false);
        let rows = &screen.sections[0].rows;
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0].subtitle,
            "Lines 1\u{2013}2 \u{00B7} 1111111 \u{00B7} Ann \u{00B7} First \u{00B7} as old.rs"
        );
        assert_eq!(
            rows[1].subtitle,
            "Line 3 \u{00B7} 2222222 \u{00B7} Bo \u{00B7} Second"
        );
        assert_eq!(
            rows[0].actions[0].id,
            format!("show-screen:blame/old.rs\u{1f}{A}^")
        );
        assert!(rows[3].actions.is_empty());
        // The lines as they are now have their history; not in an earlier version.
        assert_eq!(rows[0].actions[1].id, "show-screen:lines/new.rs\u{1f}1,2");
        assert_eq!(read_lines_item("new.rs\u{1f}1,2"), Some(("new.rs", 1, 2)));
        assert_eq!(read_lines_item("new.rs\u{1f}3,2"), None);
        assert_eq!(read_lines_item("new.rs"), None);
        let earlier = super::screen("new.rs", Some("abc^"), &runs, PAGE, true);
        assert!(
            earlier.sections[0].rows[0]
                .actions
                .iter()
                .all(|a| !a.id.contains("lines/"))
        );
        assert!(earlier.toolbar[1].menu[0].checked);
        assert_eq!(
            read_item(&item("a/b.rs", Some("abc^"))),
            ("a/b.rs", Some("abc^"))
        );
        assert_eq!(read_item("a/b.rs"), ("a/b.rs", None));
        // A page at a time.
        assert_eq!(
            super::screen("new.rs", None, &runs, 2, false).sections[0]
                .rows
                .len(),
            2
        );
        assert!(
            super::screen("new.rs", None, &runs, 2, false)
                .toolbar
                .iter()
                .any(|a| a.id == chita_ext_sdk::MORE)
        );
        assert!(title(&"x".repeat(300)).chars().count() == TITLE);
    }
}

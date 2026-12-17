//! `git status --porcelain=v2 -z --branch` read into what the column and the panel show.
//! Pure: no git here.

use chita_ext_sdk::{tr, tr_in, tr_with};

/// A repository's state as `git status` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: Option<Branch>,
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Branch {
    /// The branch, or "(detached)".
    pub head: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream is set but its branch is gone (deleted on the server, then pruned):
    /// git gives no ahead and behind then.
    pub gone: bool,
    /// No commits yet.
    pub initial: bool,
    /// The commit checked out ("" before the first).
    pub oid: String,
}

/// One changed, untracked, ignored or conflicted path, relative to the repository's root
/// (an untracked folder ends in `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `index` is the change staged (`.` for none), `worktree` the one not staged.
    Tracked {
        index: char,
        worktree: char,
        renamed_from: Option<String>,
    },
    Unmerged,
    Untracked,
    Ignored,
}

impl Status {
    /// Reads the `-z` output: records end in NUL; a rename's original path follows as one
    /// more NUL-ended field.
    pub fn parse(output: &[u8]) -> Status {
        let text = String::from_utf8_lossy(output);
        let mut fields = text.split('\0').filter(|f| !f.is_empty());
        let mut status = Status::default();
        let mut branch = Branch::default();
        let mut has_branch = false;
        let mut counted = false;
        while let Some(record) = fields.next() {
            let mut parts = record.splitn(2, ' ');
            let tag = parts.next().unwrap_or_default();
            let rest = parts.next().unwrap_or_default();
            match tag {
                "#" => {
                    has_branch = true;
                    let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
                    match key {
                        "branch.oid" => {
                            branch.initial = value == "(initial)";
                            if !branch.initial {
                                branch.oid = value.to_owned();
                            }
                        }
                        "branch.head" => branch.head = value.to_owned(),
                        "branch.upstream" => branch.upstream = Some(value.to_owned()),
                        "branch.ab" => {
                            counted = true;
                            for part in value.split(' ') {
                                if let Some(n) = part.strip_prefix('+') {
                                    branch.ahead = n.parse().unwrap_or(0);
                                } else if let Some(n) = part.strip_prefix('-') {
                                    branch.behind = n.parse().unwrap_or(0);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "1" | "2" => {
                    // XY sub mH mI mW hH hI [Xscore] path
                    let n = if tag == "1" { 8 } else { 9 };
                    let mut words = rest.splitn(n, ' ');
                    let xy = words.next().unwrap_or_default();
                    let path = words.nth(n - 2).unwrap_or_default().to_owned();
                    let mut chars = xy.chars();
                    let index = chars.next().unwrap_or('.');
                    let worktree = chars.next().unwrap_or('.');
                    let renamed_from = if tag == "2" {
                        fields.next().map(str::to_owned)
                    } else {
                        None
                    };
                    status.changes.push(Change {
                        path,
                        kind: Kind::Tracked {
                            index,
                            worktree,
                            renamed_from,
                        },
                    });
                }
                "u" => {
                    // XY sub m1 m2 m3 mW h1 h2 h3 path
                    let path = rest.splitn(10, ' ').nth(9).unwrap_or_default().to_owned();
                    status.changes.push(Change {
                        path,
                        kind: Kind::Unmerged,
                    });
                }
                "?" => status.changes.push(Change {
                    path: rest.to_owned(),
                    kind: Kind::Untracked,
                }),
                "!" => status.changes.push(Change {
                    path: rest.to_owned(),
                    kind: Kind::Ignored,
                }),
                _ => {}
            }
        }
        if has_branch {
            branch.gone = branch.upstream.is_some() && !counted;
            status.branch = Some(branch);
        }
        status
    }

    /// The text for each of `paths` (full paths inside `folder`, which is `prefix` below the
    /// repository's root, `""` at it): the item's own state, or for a folder how much changed
    /// inside it; empty for what's unchanged or outside the folder.
    pub fn column(&self, folder: &str, prefix: &str, paths: &[String]) -> Vec<String> {
        self.column_states(folder, prefix, paths)
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    /// [`Status::column`]'s texts, each with the mark that goes before it. Looked up in
    /// tables made once, so a big folder with many changes costs no more than the two lists.
    pub fn column_states(
        &self,
        folder: &str,
        prefix: &str,
        paths: &[String],
    ) -> Vec<(String, Mark)> {
        use crate::nfc::nfc;
        use std::borrow::Cow;
        use std::collections::HashMap;
        let folder = folder.trim_end_matches('/');
        // Names composed on both sides (NFC): git reports them so on a Mac, and the file
        // system may keep one decomposed. Only names that aren't ASCII cost a copy.
        let mut own: HashMap<Cow<'_, str>, &Change> = HashMap::with_capacity(self.changes.len());
        // Changes inside each folder (by its path with a trailing `/`), ignored ones apart.
        let mut inside: HashMap<Cow<'_, str>, usize> = HashMap::new();
        for change in &self.changes {
            let composed = nfc(&change.path);
            if change.kind != Kind::Ignored {
                let path = composed.trim_end_matches('/');
                for (i, _) in path.match_indices('/') {
                    let folder = match &composed {
                        Cow::Borrowed(p) => Cow::Borrowed(&p[..=i]),
                        Cow::Owned(p) => Cow::Owned(p[..=i].to_owned()),
                    };
                    *inside.entry(folder).or_default() += 1;
                }
            }
            own.entry(composed).or_insert(change);
        }
        // The viewed folder inside an untracked or ignored one: so is everything in it.
        let whole = self
            .changes
            .iter()
            .find(|c| {
                matches!(c.kind, Kind::Untracked | Kind::Ignored)
                    && c.path.ends_with('/')
                    && prefix.starts_with(c.path.as_str())
            })
            .map(|c| (c.text(), c.mark()));
        paths
            .iter()
            .map(|path| {
                let Some(name) = path.strip_prefix(folder).and_then(|r| r.strip_prefix('/')) else {
                    return (String::new(), Mark::None);
                };
                if let Some(whole) = &whole {
                    return whole.clone();
                }
                let relative = nfc(&format!("{prefix}{name}")).into_owned();
                if let Some(change) = own.get(relative.as_str()) {
                    return (change.text(), change.mark());
                }
                let as_folder = format!("{relative}/");
                if let Some(change) = own
                    .get(as_folder.as_str())
                    .filter(|c| matches!(c.kind, Kind::Untracked | Kind::Ignored))
                {
                    return (change.text(), change.mark());
                }
                match inside.get(as_folder.as_str()).copied().unwrap_or(0) {
                    0 => (String::new(), Mark::None),
                    1 => (tr("1 change"), Mark::Inside),
                    n => (
                        tr_with("{count} changes", &[("count", &n.to_string())]),
                        Mark::Inside,
                    ),
                }
            })
            .collect()
    }

    /// Staged, not staged, untracked and conflicted, in words ("2 staged, 1 modified"), or
    /// "None".
    pub fn summary(&self) -> String {
        let parts = self.summary_parts();
        if parts.is_empty() {
            tr_in("changes", "None")
        } else {
            crate::said::listed(&parts)
        }
    }

    /// [`Status::summary`]'s parts; none when nothing but ignored items is listed.
    pub fn summary_parts(&self) -> Vec<String> {
        let (mut staged, mut unstaged, mut untracked, mut conflicts) = (0, 0, 0, 0);
        for change in &self.changes {
            match &change.kind {
                Kind::Tracked {
                    index, worktree, ..
                } => {
                    if *index != '.' {
                        staged += 1;
                    }
                    if *worktree != '.' {
                        unstaged += 1;
                    }
                }
                Kind::Unmerged => conflicts += 1,
                Kind::Untracked => untracked += 1,
                Kind::Ignored => {}
            }
        }
        let mut parts = Vec::new();
        if conflicts > 0 {
            parts.push(if conflicts == 1 {
                tr("1 in conflict")
            } else {
                tr_with("{count} in conflict", &[("count", &conflicts.to_string())])
            });
        }
        if staged > 0 {
            parts.push(if staged == 1 {
                tr("1 staged")
            } else {
                tr_with("{count} staged", &[("count", &staged.to_string())])
            });
        }
        if unstaged > 0 {
            parts.push(if unstaged == 1 {
                tr("1 modified")
            } else {
                tr_with("{count} modified", &[("count", &unstaged.to_string())])
            });
        }
        if untracked > 0 {
            parts.push(if untracked == 1 {
                tr("1 untracked")
            } else {
                tr_with("{count} untracked", &[("count", &untracked.to_string())])
            });
        }
        parts
    }
}

impl Change {
    /// "Modified", "Added (staged)", "Modified, partly staged", "Untracked"…
    pub fn text(&self) -> String {
        match &self.kind {
            Kind::Untracked => tr("Untracked"),
            Kind::Ignored => tr("Ignored"),
            Kind::Unmerged => tr("Conflict"),
            Kind::Tracked {
                index, worktree, ..
            } => match (*index != '.', *worktree != '.') {
                (false, false) => String::new(),
                (true, false) => tr_with("{change} (staged)", &[("change", &word(*index))]),
                (false, true) => word(*worktree),
                (true, true) => tr_with("{change}, partly staged", &[("change", &word(*worktree))]),
            },
        }
    }

    /// The mark that goes before [`Change::text`].
    pub fn mark(&self) -> Mark {
        match &self.kind {
            Kind::Untracked => Mark::Untracked,
            Kind::Ignored => Mark::Ignored,
            Kind::Unmerged => Mark::Conflict,
            Kind::Tracked {
                index, worktree, ..
            } => match (*index != '.', *worktree != '.') {
                (false, false) => Mark::None,
                (true, false) => Mark::of(*index),
                (_, true) => Mark::of(*worktree),
            },
        }
    }

    /// What's staged of it (`A` for added), when something is.
    pub fn staged_code(&self) -> Option<char> {
        match &self.kind {
            Kind::Tracked { index, .. } if *index != '.' => Some(*index),
            _ => None,
        }
    }

    /// What's changed and not staged (`M` for modified), when something is.
    pub fn unstaged_code(&self) -> Option<char> {
        match &self.kind {
            Kind::Tracked { worktree, .. } if *worktree != '.' => Some(*worktree),
            _ => None,
        }
    }
}

/// A change's code in words: "Modified", "Added"…
pub fn word(code: char) -> String {
    match code {
        'M' => tr("Modified"),
        'A' => tr("Added"),
        'D' => tr("Deleted"),
        'R' => tr("Renamed"),
        'C' => tr("Copied"),
        'T' => tr("Type changed"),
        'U' => tr("Conflict"),
        _ => tr("Changed"),
    }
}

/// The mark before a state in the column: a symbol in a colour, or dimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Nothing to say.
    None,
    /// Dimmed, no symbol.
    Ignored,
    Conflict,
    Untracked,
    Added,
    Deleted,
    /// Renamed or copied.
    Moved,
    /// A folder with changes inside.
    Inside,
    Modified,
}

impl Mark {
    /// The mark for a change's code.
    pub fn of(code: char) -> Mark {
        match code {
            'U' => Mark::Conflict,
            'A' => Mark::Added,
            'D' => Mark::Deleted,
            'R' | 'C' => Mark::Moved,
            _ => Mark::Modified,
        }
    }

    /// Its symbol and colour (none for `None` and `Ignored`).
    pub fn symbol(self) -> Option<(&'static str, &'static str)> {
        match self {
            Mark::None | Mark::Ignored => None,
            Mark::Conflict => Some(("exclamationmark.triangle.fill", "red")),
            Mark::Untracked => Some(("questionmark.circle.fill", "gray")),
            Mark::Added => Some(("plus.circle.fill", "green")),
            Mark::Deleted => Some(("minus.circle.fill", "red")),
            Mark::Moved => Some(("arrow.right.circle.fill", "blue")),
            Mark::Inside => Some(("circle.fill", "orange")),
            Mark::Modified => Some(("pencil.circle.fill", "orange")),
        }
    }
}

impl Branch {
    /// "origin/main, 2 ahead, 1 behind", or "None".
    pub fn upstream_text(&self) -> String {
        let Some(upstream) = &self.upstream else {
            return tr_in("upstream", "None");
        };
        let says = |state: String| {
            tr_with(
                "{upstream}, {state}",
                &[("upstream", upstream), ("state", &state)],
            )
        };
        if self.gone {
            return says(tr("gone"));
        }
        let mut parts = Vec::new();
        if self.ahead > 0 {
            parts.push(tr_with(
                "{count} ahead",
                &[("count", &self.ahead.to_string())],
            ));
        }
        if self.behind > 0 {
            parts.push(tr_with(
                "{count} behind",
                &[("count", &self.behind.to_string())],
            ));
        }
        if self.ahead == 0 && self.behind == 0 {
            parts.push(tr("up to date"));
        }
        says(crate::said::listed(&parts))
    }
}

/// The submodules with files edited in them, from `git status --porcelain=v2 -z
/// --no-renames` (`S.M.`, whatever commit they're at).
pub fn edited_submodules(listed: &str) -> Vec<String> {
    listed
        .split('\0')
        .filter_map(|record| {
            let fields: Vec<&str> = record.splitn(9, ' ').collect();
            let [_, _, sub, _, _, _, _, _, path] = fields.as_slice() else {
                return None;
            };
            (sub.starts_with('S') && sub.contains('M')).then(|| (*path).to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"# branch.oid 1234\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 abc def src/lib.rs\0\
1 A. N... 000000 100644 100644 000 abc new file.txt\0\
1 MM N... 100644 100644 100644 a b both.txt\0\
2 R. N... 100644 100644 100644 a b R100 renamed.txt\0old.txt\0\
u UU N... 100644 100644 100644 100644 a b c conflict.txt\0\
? untracked.txt\0? newdir/\0! ignored.txt\0";

    #[test]
    fn the_branch_and_every_change_are_read() {
        let status = Status::parse(SAMPLE);
        let branch = status.branch.as_ref().unwrap();
        assert_eq!(branch.head, "main");
        assert_eq!(branch.upstream.as_deref(), Some("origin/main"));
        assert_eq!((branch.ahead, branch.behind), (2, 1));
        assert!(!branch.initial);
        assert_eq!(branch.upstream_text(), "origin/main, 2 ahead, 1 behind");
        let texts: Vec<(String, String)> = status
            .changes
            .iter()
            .map(|c| (c.path.clone(), c.text()))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("src/lib.rs".into(), "Modified".into()),
                ("new file.txt".into(), "Added (staged)".into()),
                ("both.txt".into(), "Modified, partly staged".into()),
                ("renamed.txt".into(), "Renamed (staged)".into()),
                ("conflict.txt".into(), "Conflict".into()),
                ("untracked.txt".into(), "Untracked".into()),
                ("newdir/".into(), "Untracked".into()),
                ("ignored.txt".into(), "Ignored".into()),
            ]
        );
        assert_eq!(
            status.changes[3].kind,
            Kind::Tracked {
                index: 'R',
                worktree: '.',
                renamed_from: Some("old.txt".into())
            }
        );
        assert_eq!(
            status.summary(),
            "1 in conflict, 3 staged, 2 modified, 2 untracked"
        );
    }

    #[test]
    fn the_column_follows_the_folder_and_the_prefix() {
        let status = Status::parse(SAMPLE);
        // At the root.
        let paths: Vec<String> = ["src", "new file.txt", "newdir", "clean.txt", "/elsewhere/x"]
            .iter()
            .map(|n| {
                if n.starts_with('/') {
                    (*n).to_owned()
                } else {
                    format!("/repo/{n}")
                }
            })
            .collect();
        assert_eq!(
            status.column("/repo", "", &paths),
            vec!["1 change", "Added (staged)", "Untracked", "", ""]
        );
        // In a subfolder: the prefix is what git's paths start with.
        assert_eq!(
            status.column("/repo/src/", "src/", &["/repo/src/lib.rs".to_owned()]),
            vec!["Modified"]
        );
        // A name the file system keeps decomposed, git's composed (and the other way).
        let accents =
            Status::parse("1 .M N... 1 1 1 a b caf\u{e9}/r\u{e9}sum\u{e9}.txt\0".as_bytes());
        assert_eq!(
            accents.column(
                "/r",
                "",
                &[
                    "/r/cafe\u{301}".to_owned(),
                    "/r/cafe\u{301}/re\u{301}sume\u{301}.txt".to_owned()
                ]
            ),
            vec!["1 change", "Modified"]
        );
        let decomposed = Status::parse("? na\u{308}me.txt\0".as_bytes());
        assert_eq!(
            decomposed.column("/r", "", &["/r/n\u{e4}me.txt".to_owned()]),
            vec!["Untracked"]
        );
        // Two changes below a folder.
        let two = Status::parse(b"1 .M N... 1 1 1 a b d/a\0? d/b\0! d/c\0");
        assert_eq!(
            two.column("/r", "", &["/r/d".to_owned()]),
            vec!["2 changes"]
        );
    }

    #[test]
    fn an_empty_repository_and_no_branch() {
        let status = Status::parse(b"# branch.oid (initial)\0# branch.head main\0");
        assert!(status.branch.as_ref().unwrap().initial);
        assert_eq!(status.branch.as_ref().unwrap().upstream_text(), "None");
        assert_eq!(status.summary(), "None");
        assert_eq!(Status::parse(b"").branch, None);
        // An upstream deleted on the server: git gives no ahead and behind.
        let gone = Status::parse(b"# branch.oid 1\0# branch.head x\0# branch.upstream origin/x\0");
        let gone = gone.branch.unwrap();
        assert!(gone.gone && gone.ahead == 0);
        assert_eq!(gone.upstream_text(), "origin/x, gone");
        assert!(!Status::parse(SAMPLE).branch.unwrap().gone);
        let detached = Status::parse(b"# branch.oid 1\0# branch.head (detached)\0");
        assert_eq!(detached.branch.unwrap().head, "(detached)");
    }
}

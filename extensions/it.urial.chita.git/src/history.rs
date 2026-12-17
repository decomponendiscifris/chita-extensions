//! The History screen: commits as `git log` lists them, laid out in lanes for the graph
//! Chita draws, with their refs as badges. Tags and worktrees as git lists them. Pure.

use crate::said::Trouble;
use chita_ext_sdk::{Action, GraphCell, Screen, ScreenRow, Section, tr, tr_with};

/// A commit as `git log --format=%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    /// When it was committed, in seconds since 1970 (Chita writes it in the user's
    /// language).
    pub time: i64,
    /// "HEAD -> main, origin/main, tag: v1" as git decorates it.
    pub refs: String,
    pub subject: String,
}

impl Commit {
    pub fn parse(output: &str) -> Vec<Commit> {
        output
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('\u{1f}').collect();
                if parts.len() < 7 {
                    return None;
                }
                Some(Commit {
                    hash: parts[0].trim().to_owned(),
                    short: parts[1].trim().to_owned(),
                    parents: parts[2].split_whitespace().map(str::to_owned).collect(),
                    author: parts[3].trim().to_owned(),
                    time: parts[4].trim().parse().unwrap_or(0),
                    refs: first_refs(parts[5].trim()).to_owned(),
                    subject: one_line(parts[6..].join("\u{1f}").trim()),
                })
            })
            .collect()
    }

    /// HEAD is on it.
    pub fn is_head(&self) -> bool {
        self.refs
            .split(", ")
            .any(|r| r == "HEAD" || r.starts_with("HEAD -> "))
    }

    /// The refs without "HEAD -> " and "tag: ", for a badge.
    pub fn badge(&self) -> String {
        self.refs
            .split(", ")
            .filter(|r| !r.is_empty())
            .map(|r| r.trim_start_matches("HEAD -> ").trim_start_matches("tag: "))
            .collect::<Vec<_>>()
            .join(" \u{00B7} ")
    }
}

/// The most of a subject a row is given: no list shows more, and some are whole texts.
const SUBJECT_MOST: usize = 500;
/// The most of a commit's refs (a commit may have thousands of tags).
const REFS_MOST: usize = 4000;

fn one_line(subject: &str) -> String {
    match subject.char_indices().nth(SUBJECT_MOST) {
        Some((end, _)) => format!("{}\u{2026}", &subject[..end]),
        None => subject.to_owned(),
    }
}

/// The refs as git decorates a commit with them, without the last ones when there are too
/// many (`HEAD` comes first).
fn first_refs(refs: &str) -> &str {
    if refs.len() <= REFS_MOST {
        return refs;
    }
    let end = (0..=REFS_MOST)
        .rev()
        .find(|at| refs.is_char_boundary(*at))
        .unwrap_or(0);
    let end = refs[..end].rfind(", ").unwrap_or(end);
    &refs[..end]
}

/// Commits in git's order, except that each comes after every child of it in the list:
/// git walks by date, and commits made in the same second (a script, a rebase) or with
/// clocks that disagree can come before a child of theirs, which tears the graph apart. A
/// commit waiting for its children goes right after the last of them.
pub fn children_first(commits: Vec<Commit>) -> Vec<Commit> {
    use std::collections::HashMap;
    let index: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c.hash.as_str(), i))
        .collect();
    let mut waiting_for = vec![0usize; commits.len()];
    for commit in &commits {
        for parent in &commit.parents {
            if let Some(&p) = index.get(parent.as_str()) {
                waiting_for[p] += 1;
            }
        }
    }
    if in_order(&commits, &index) {
        return commits;
    }
    let mut passed = vec![false; commits.len()];
    let mut order = Vec::with_capacity(commits.len());
    let mut stack = Vec::new();
    for i in 0..commits.len() {
        if waiting_for[i] > 0 {
            passed[i] = true;
            continue;
        }
        stack.push(i);
        while let Some(at) = stack.pop() {
            order.push(at);
            // Parents in reverse, so the first parent comes out first.
            for parent in commits[at].parents.iter().rev() {
                if let Some(&p) = index.get(parent.as_str()) {
                    waiting_for[p] -= 1;
                    if waiting_for[p] == 0 && passed[p] {
                        passed[p] = false;
                        stack.push(p);
                    }
                }
            }
        }
    }
    let mut slots: Vec<Option<Commit>> = commits.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

/// Whether every commit already comes after its children.
fn in_order(commits: &[Commit], index: &std::collections::HashMap<&str, usize>) -> bool {
    commits.iter().enumerate().all(|(i, c)| {
        c.parents
            .iter()
            .all(|p| index.get(p.as_str()).is_none_or(|&at| at > i))
    })
}

/// Lays commits out in lanes, newest first, as `git log --graph` does: a commit sits in
/// the lane that waits for it (or a free one); each parent's line goes to the lane
/// already waiting for that parent, else the first parent keeps a lane and the others
/// take free ones; other lanes pass straight through. Each cell says where the lines
/// come from above and go below.
pub fn layout(commits: &[Commit]) -> Vec<GraphCell> {
    // Each open lane holds the hash it waits for.
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut cells = Vec::with_capacity(commits.len());
    let mut above: Vec<(u32, u32)> = Vec::new();
    let waiting = |lanes: &[Option<String>], hash: &str| {
        lanes.iter().position(|l| l.as_deref() == Some(hash))
    };
    let free = |lanes: &mut Vec<Option<String>>| {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    };
    for commit in commits {
        let lane = match waiting(&lanes, &commit.hash) {
            Some(i) => i,
            None => free(&mut lanes),
        };
        // Lines arriving from the row above; lanes waiting for this commit, other than
        // its own, bend into it and end.
        let mut arriving = above.clone();
        for (i, l) in lanes.iter_mut().enumerate() {
            if l.as_deref() == Some(&commit.hash) {
                *l = None;
                if i != lane {
                    arriving.push((i as u32, lane as u32));
                }
            }
        }
        // Where the lines go next. Lanes open before this commit's parents pass straight
        // through; the ones its parents open start here.
        let existing: Vec<bool> = lanes.iter().map(Option::is_some).collect();
        let mut below: Vec<(u32, u32)> = Vec::new();
        for (k, parent) in commit.parents.iter().enumerate() {
            let target = match waiting(&lanes, parent) {
                Some(i) => i,
                None if k == 0 => {
                    lanes[lane] = Some(parent.clone());
                    lane
                }
                None => {
                    let j = free(&mut lanes);
                    lanes[j] = Some(parent.clone());
                    j
                }
            };
            if !below.contains(&(lane as u32, target as u32)) {
                below.push((lane as u32, target as u32));
            }
        }
        // Every other open lane passes straight through.
        for (i, l) in lanes.iter().enumerate() {
            if l.is_some()
                && existing.get(i).copied().unwrap_or(false)
                && !below.iter().any(|(from, _)| *from as usize == i)
            {
                below.push((i as u32, i as u32));
            }
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        // The lines arriving at the next row start where they ended here.
        above.clear();
        for (_, to) in &below {
            if !above.contains(&(*to, *to)) {
                above.push((*to, *to));
            }
        }
        cells.push(GraphCell {
            lane: lane as u32,
            above: arriving,
            below,
        });
    }
    cells
}

/// How many commits History shows first; Show Older Commits doubles them.
pub const FIRST: usize = 200;
/// The most it shows, however often older ones are asked for: the rest are searched.
pub const MOST: usize = 6400;
/// How much the commits shown may weigh (bytes of text, and of the lines of the graph):
/// hundreds of branches side by side, or subjects that are whole texts, stop it sooner
/// than [`MOST`]. What's made of it on the way, and git's answer, take several times as much
/// of the 64 MB an extension has.
const WEIGHT_MOST: usize = 6 << 20;

/// What comes after the commits History shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Older {
    /// Nothing: the first commit is there.
    None,
    /// More of them, for the asking.
    Show,
    /// More than History shows: they're searched.
    Search,
}

/// The commits History shows for the `more`th time older ones were asked for, of those git
/// listed (one more than shown says there are older), and what comes after them.
pub fn shown(commits: &[Commit], more: u32) -> (&[Commit], Older) {
    let asked = page(more);
    let mut weight = 0;
    let mut lanes: std::collections::HashSet<&str> = Default::default();
    let fits = commits
        .iter()
        .take(asked)
        .take_while(|c| {
            lanes.remove(c.hash.as_str());
            lanes.extend(c.parents.iter().map(String::as_str));
            // A line going through the row is two pairs of numbers, kept and written.
            weight += 600 + c.subject.len() + 2 * c.refs.len() + lanes.len() * 40;
            weight <= WEIGHT_MOST
        })
        .count();
    let older = if fits == commits.len() {
        Older::None
    } else if fits < asked || asked >= MOST {
        Older::Search
    } else {
        Older::Show
    };
    (&commits[..fits], older)
}

/// How many commits the `more`th asking shows.
pub fn page(more: u32) -> usize {
    (FIRST << more.min(16)).min(MOST)
}

/// The History screen. `older` says what comes after the commits; `branch` is the one
/// checked out (none when detached), which a commit's row can move.
pub fn history(
    commits: &[Commit],
    older: Older,
    branch: Option<&str>,
    editable: &std::collections::HashSet<String>,
    only_current: bool,
) -> Screen {
    let mut screen = Screen::new()
        .multiple()
        .inspector("commit-show")
        .empty(tr("No commits yet."));
    if older == Older::Show {
        screen = screen.toolbar(
            Action::new(chita_ext_sdk::MORE, tr("Show Older Commits")).symbol("arrow.down.to.line"),
        );
    }
    let all = Action::new("history-all", tr("All Branches")).checked(!only_current);
    let current = Action::new(
        "history-current",
        match branch {
            Some(branch) => tr_with("Only {branch}", &[("branch", branch)]),
            None => tr("Only What\u{2019}s Checked Out"),
        },
    )
    .checked(only_current);
    screen = screen
        .toolbar(
            Action::new("history-scope", tr("Branches"))
                .symbol("line.3.horizontal.decrease")
                .menu(vec![all, current]),
        )
        .toolbar(Action::new("search", tr("Search Commits\u{2026}")).symbol("magnifyingglass"))
        .toolbar(
            Action::new("compare-pick", tr("Compare\u{2026}")).symbol("arrow.left.arrow.right"),
        )
        .toolbar(Action::new("tag-new", tr("New Tag\u{2026}")).symbol("tag"))
        .toolbar(Action::show_screen("lost", tr("Lost Commits")).symbol("clock.arrow.circlepath"))
        .toolbar(Action::new("patch-apply", tr("Apply Patch\u{2026}")).symbol("doc.badge.plus"));
    screen = screen.section(editing_section(
        "commits",
        tr("Commits"),
        commits,
        branch,
        editable,
    ));
    if older == Older::Search {
        // Where the list ends: how to get to the rest. Its id is no commit's, so nothing is
        // asked of git about it.
        screen = screen.section(
            Section::new("older", tr("Show Older Commits")).row(
                ScreenRow::new("0", tr("Search Commits\u{2026}"))
                    .subtitle(tr(
                        "Search for commits by their message, their author, or code they changed.",
                    ))
                    .symbol("magnifyingglass", "accent")
                    .action(
                        Action::new("search", tr("Search Commits\u{2026}"))
                            .symbol("magnifyingglass")
                            .for_one(),
                    )
                    .primary("search"),
            ),
        );
    }
    screen
}

/// Commits as rows, with the graph and what can be done with each.
pub fn commit_section(
    id: &str,
    title: String,
    commits: &[Commit],
    branch: Option<&str>,
) -> Section {
    editing_section(id, title, commits, branch, &Default::default())
}

/// [`commit_section`], where the commits in `editable` (the branch's, not on the server)
/// can be reworded, combined, moved or taken out.
pub fn editing_section(
    id: &str,
    title: String,
    commits: &[Commit],
    branch: Option<&str>,
    editable: &std::collections::HashSet<String>,
) -> Section {
    let cells = layout(commits);
    let mut section = Section::new(id, title);
    for (commit, cell) in commits.iter().zip(cells) {
        let mut row = ScreenRow::new(commit.hash.clone(), commit.subject.clone())
            .subtitle(format!("{} \u{00B7} {}", commit.short, commit.author))
            .time(commit.time)
            .graph(cell)
            .action(
                Action::new("branch-here", tr("New Branch Here\u{2026}"))
                    .symbol("arrow.triangle.branch")
                    .for_one(),
            )
            .action(
                Action::new("checkout-commit", tr("Check Out This Commit"))
                    .symbol("arrow.right.circle")
                    .for_one(),
            )
            .action(
                Action::new("cherry-pick", tr("Cherry-Pick onto Current")).symbol("arrow.down.doc"),
            )
            .action(
                Action::new("revert", tr("Revert"))
                    .symbol("arrow.uturn.backward")
                    .destructive(tr("Make new commits that undo these, newest first?")),
            )
            .action(
                Action::new("tag-here", tr("Tag\u{2026}"))
                    .symbol("tag")
                    .for_one(),
            )
            .action(Action::new("patch-save", tr("Save as Patch")).symbol("doc.badge.arrow.up"))
            .action(
                Action::new("archive-zip", tr("Export as ZIP"))
                    .symbol("doc.zipper")
                    .for_one(),
            )
            .action(
                Action::new("note-edit", tr("Note\u{2026}"))
                    .symbol("note.text")
                    .for_one(),
            )
            .action(
                Action::new("compare-two", tr("Compare These Two"))
                    .symbol("arrow.left.arrow.right")
                    .for_several()
                    .group("compare"),
            );
        let head = commit.is_head();
        if head {
            row = row.action(
                Action::new("undo-commit", tr("Undo This Commit"))
                    .symbol("arrow.uturn.backward.circle")
                    .for_one()
                    .group("move")
                    .asking(tr(
                        "Take this commit back? Its changes stay, staged, to commit again.",
                    )),
            );
        } else {
            if let Some(branch) = branch {
                for action in crate::rewind::move_actions(branch) {
                    row = row.action(action);
                }
            }
            row = row.action(
                Action::show_item("compare", &commit.hash, tr("Compare with Current"))
                    .symbol("arrow.left.arrow.right")
                    .for_one()
                    .group("compare"),
            );
            row = row.action(
                Action::new("bisect-from", tr("Find What Broke Since This\u{2026}"))
                    .symbol("scope")
                    .for_one()
                    .group("bisect")
                    .asking(tr("Find the commit that broke something since this one? Chita checks out commits in between, halving what\u{2019}s left each time: try each and mark it Good or Bad.")),
            );
        }
        if let Some(branch) = branch.filter(|_| editable.contains(&commit.hash)) {
            for action in edit_actions(commit, branch, editable) {
                row = row.action(action);
            }
        }
        let badge = commit.badge();
        if !badge.is_empty() {
            row = row.badge(badge);
        }
        // Much the same for each: once for the section, or thousands don't fit in memory.
        section = section.sharing_row(row);
    }
    section
}

/// What can be done to a commit of the branch the server doesn't have yet.
fn edit_actions(
    commit: &Commit,
    branch: &str,
    editable: &std::collections::HashSet<String>,
) -> Vec<Action> {
    let parent_editable = commit.parents.first().is_some_and(|p| editable.contains(p));
    let mut actions = vec![
        Action::new("edit-message", tr("Edit Message\u{2026}"))
            .symbol("pencil")
            .for_one()
            .group("edit"),
        Action::new("combine-selected", tr("Combine into One\u{2026}"))
            .symbol("arrow.triangle.merge")
            .for_several()
            .group("edit"),
    ];
    if parent_editable {
        actions.push(
            Action::new("combine-previous", tr("Combine with Previous"))
                .symbol("arrow.triangle.merge")
                .for_one()
                .group("edit")
                .asking(tr("Make this commit and the one before it one commit? Both messages are kept, one after the other.")),
        );
        actions.push(
            Action::new("move-earlier", tr("Move Earlier"))
                .symbol("arrow.down")
                .for_one()
                .group("edit"),
        );
    }
    if !commit.is_head() {
        actions.push(
            Action::new("move-later", tr("Move Later"))
                .symbol("arrow.up")
                .for_one()
                .group("edit"),
        );
    }
    actions.push(
        Action::new("history-fixup", tr("Add Staged Changes to This Commit"))
            .symbol("plus.square.on.square")
            .for_one()
            .group("edit"),
    );
    actions.push(
        Action::new("remove-commit", tr("Remove from Branch\u{2026}"))
            .symbol("minus.circle")
            .group("edit")
            .destructive(if crate::keep::unrecorded() { tr_with("Take these commits out of {branch}? The commits after them stay. This repository keeps no record of the ones taken out (`core.logAllRefUpdates`): to be able to change your mind, make a branch first.", &[("branch", branch)]) } else { tr_with("Take these commits out of {branch}? The commits after them stay; Lost Commits finds them if you change your mind.", &[("branch", branch)]) }),
    );
    actions
}

/// What Search Commits looks for: text in messages, authors or code (added or removed, or
/// lines matching), or changes to a file or folder; on one branch or all of them, between
/// two dates. It travels as the screen's item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    /// "message", "author", "code" (the text appears more or fewer times), "lines" (lines
    /// added or removed match) or "path".
    pub kind: String,
    pub what: String,
    /// A branch's name; every branch when empty.
    pub branch: String,
    /// As git takes dates: "2 weeks ago", "2026-01-31".
    pub since: String,
    pub until: String,
    /// The text is a regular expression rather than itself.
    pub pattern: bool,
}

impl Search {
    /// As the screen's item: `kind:what`, then the rest after unit separators.
    pub fn item(&self) -> String {
        let mut item = format!("{}:{}", self.kind, self.what);
        for (key, value) in [
            ("branch", self.branch.as_str()),
            ("since", self.since.as_str()),
            ("until", self.until.as_str()),
            ("pattern", if self.pattern { "1" } else { "" }),
        ] {
            if !value.is_empty() {
                item.push('\u{1f}');
                item.push_str(key);
                item.push('=');
                item.push_str(value);
            }
        }
        item
    }

    /// Read back from [`Search::item`]; a plain `kind:what` (or text alone, a message
    /// search) too.
    pub fn from_item(item: &str) -> Search {
        let mut parts = item.split('\u{1f}');
        let head = parts.next().unwrap_or("");
        let (kind, what) = head.split_once(':').unwrap_or(("message", head));
        let mut search = Search {
            kind: match kind {
                "author" | "code" | "lines" | "path" => kind.to_owned(),
                _ => "message".to_owned(),
            },
            what: what.to_owned(),
            ..Search::default()
        };
        for part in parts {
            match part.split_once('=') {
                Some(("branch", v)) => search.branch = v.to_owned(),
                Some(("since", v)) => search.since = v.to_owned(),
                Some(("until", v)) => search.until = v.to_owned(),
                Some(("pattern", v)) => search.pattern = v == "1",
                _ => {}
            }
        }
        search
    }

    /// Whether anything at all is asked.
    pub fn is_empty(&self) -> bool {
        self.what.trim().is_empty()
            && self.branch.is_empty()
            && self.since.is_empty()
            && self.until.is_empty()
    }

    /// What git log is given, after the format and the count: what to look for, then
    /// where (the branch, or every branch, tag and server branch), then a path.
    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        let what = self.what.trim();
        if !what.is_empty() {
            match self.kind.as_str() {
                "author" => args.push(format!("--author={what}")),
                "code" => {
                    // Attached, so the term is git's pickaxe value whatever it is (even
                    // `--`), never read as a following option or an end of options.
                    args.push(format!("-S{what}"));
                    if self.pattern {
                        args.push("--pickaxe-regex".into());
                    }
                }
                "lines" => {
                    args.push(format!("-G{what}"));
                }
                "path" => {}
                _ => args.push(format!("--grep={what}")),
            }
        }
        args.push("--regexp-ignore-case".into());
        if !self.pattern && self.kind != "lines" {
            args.push("--fixed-strings".into());
        } else {
            args.push("--extended-regexp".into());
        }
        if !self.since.is_empty() {
            args.push(format!("--since={}", self.since));
        }
        if !self.until.is_empty() {
            args.push(format!("--until={}", self.until));
        }
        if self.branch.is_empty() {
            args.extend(["--branches", "--tags", "--remotes", "HEAD"].map(String::from));
        } else {
            args.push(format!("refs/heads/{}", self.branch));
        }
        if self.kind == "path" && !what.is_empty() {
            args.push("--".into());
            args.push(what.to_owned());
        }
        args
    }

    /// What it looks for, in a few words: the section's title. What and where are one
    /// phrase, whole for each language's order of words; the dates follow it.
    pub fn title(&self) -> String {
        let what = self.what.trim();
        let branch = self.branch.as_str();
        let title = match (what.is_empty(), self.kind == "path", branch.is_empty()) {
            (true, _, true) => tr("Commits"),
            (true, _, false) => tr_with("Commits on {branch}", &[("branch", branch)]),
            (false, true, true) => tr_with("Commits that change {file}", &[("file", what)]),
            (false, true, false) => tr_with(
                "Commits on {branch} that change {file}",
                &[("branch", branch), ("file", what)],
            ),
            (false, false, true) => {
                tr_with("Commits matching \u{201C}{text}\u{201D}", &[("text", what)])
            }
            (false, false, false) => tr_with(
                "Commits on {branch} matching \u{201C}{text}\u{201D}",
                &[("branch", branch), ("text", what)],
            ),
        };
        let (since, until) = (self.since.as_str(), self.until.as_str());
        let dates = match (since.is_empty(), until.is_empty()) {
            (false, false) => tr_with(
                "from {since} to {until}",
                &[("since", since), ("until", until)],
            ),
            (false, true) => tr_with("since {since}", &[("since", since)]),
            (true, false) => tr_with("until {until}", &[("until", until)]),
            (true, true) => return title,
        };
        format!("{title} \u{00B7} {dates}")
    }
}

/// Commits that match a search: the same rows as History's.
pub fn search(commits: &[Commit], search: &Search, branch: Option<&str>) -> Screen {
    Screen::new()
        .multiple()
        .inspector("commit-show")
        .empty(tr("No commit matches."))
        .toolbar(Action::new("search", tr("Search Again\u{2026}")).symbol("magnifyingglass"))
        .section(commit_section("found", search.title(), commits, branch))
}

/// The File screen: one file's commits, newest first, each with its version to look at
/// in the Inspector or to bring back.
/// A file's versions. Each commit comes with the file's path from the root at that commit
/// (another one before a rename): a row's id is the commit, the name in the folder, and
/// that path.
pub fn file_history(name: &str, commits: &[(Commit, String)]) -> Screen {
    let screen = Screen::new().inspector("file-version").empty(tr_with(
        "{file} isn\u{2019}t in any commit yet.",
        &[("file", name)],
    ));
    let mut section = Section::new("versions", tr_with("Versions of {file}", &[("file", name)]));
    for (commit, then) in commits {
        let was = then.rsplit('/').next().unwrap_or(then);
        let subtitle = if name.rsplit('/').next() == Some(was) {
            format!("{} \u{00B7} {}", commit.short, commit.author)
        } else {
            format!(
                "{} \u{00B7} {} \u{00B7} {}",
                commit.short,
                commit.author,
                tr_with("as {file}", &[("file", was)])
            )
        };
        let mut row = ScreenRow::new(format!("{}\u{1f}{name}\u{1f}{then}", commit.hash), commit.subject.clone())
            .subtitle(subtitle)
            .time(commit.time)
            .symbol("clock", "gray")
            .action(Action::new("file-restore", tr("Restore This Version")).symbol("arrow.uturn.backward").destructive(tr_with(
                "Put {file} back as it was in this commit? What it is now goes to a stash first (Undo Discard brings it back).",
                &[("file", name)],
            )))
            .action(Action::new("file-restore-copy", tr("Save a Copy of This Version")).symbol("doc.on.doc"));
        let badge = commit.badge();
        if !badge.is_empty() {
            row = row.badge(badge);
        }
        section = section.row(row);
    }
    screen.section(section)
}

/// Reads `log --format=%x1e<Commit's fields> --name-only` (`--follow` for one file; with
/// `-z` the fields and the names end in NUL, and a name may hold a newline): each commit
/// with the path its last line names.
pub fn parse_with_paths(output: &str) -> Vec<(Commit, String)> {
    output
        .split('\u{1e}')
        .filter_map(|record| {
            let mut lines: Box<dyn DoubleEndedIterator<Item = &str>> = if record.contains('\0') {
                Box::new(
                    record
                        .split('\0')
                        .map(|l| l.trim_start_matches('\n'))
                        .filter(|l| !l.is_empty()),
                )
            } else {
                Box::new(record.lines().filter(|l| !l.is_empty()))
            };
            let fields = lines.next()?;
            let path = lines.next_back()?.to_owned();
            let commit = Commit::parse(fields).into_iter().next()?;
            Some((commit, path))
        })
        .collect()
}

/// A worktree as `git worktree list --porcelain` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    /// The whole commit.
    pub head: String,
    /// "main" for refs/heads/main; "" when detached.
    pub branch: String,
    pub main: bool,
    /// Locked (kept even when its folder is away), with why when said.
    pub locked: Option<String>,
    /// Its folder is gone: Clean Up forgets it.
    pub prunable: bool,
}

impl Worktree {
    pub fn parse(output: &str) -> Vec<Worktree> {
        let mut list = Vec::new();
        let mut current: Option<Worktree> = None;
        let mut first = true;
        for line in output.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                if let Some(w) = current.take() {
                    list.push(w);
                }
                current = Some(Worktree {
                    path: path.to_owned(),
                    main: first,
                    ..Default::default()
                });
                first = false;
            } else if let Some(w) = current.as_mut() {
                if let Some(head) = line.strip_prefix("HEAD ") {
                    w.head = head.to_owned();
                } else if let Some(branch) = line.strip_prefix("branch ") {
                    w.branch = branch.trim_start_matches("refs/heads/").to_owned();
                } else if line == "locked" {
                    w.locked = Some(String::new());
                } else if let Some(why) = line.strip_prefix("locked ") {
                    w.locked = Some(why.to_owned());
                } else if line == "prunable" || line.starts_with("prunable ") {
                    w.prunable = true;
                }
            }
        }
        if let Some(w) = current {
            list.push(w);
        }
        list
    }
}

/// The Worktrees screen.
pub fn worktrees(list: &[Worktree]) -> Screen {
    let mut screen = Screen::new()
        .empty(tr("No worktrees besides this one."))
        .toolbar(
            Action::new("worktree-add", tr("New Worktree\u{2026}"))
                .symbol("plus")
                .prominent(),
        )
        .toolbar(
            Action::new("submodule-add", tr("Add Submodule\u{2026}"))
                .symbol("rectangle.stack.badge.plus"),
        );
    if list.iter().any(|w| w.prunable) {
        screen = screen.toolbar(
            Action::new("worktree-prune", tr("Forget Missing Worktrees")).symbol("xmark.bin"),
        );
    }
    let mut section = Section::new("worktrees", tr("Worktrees"));
    for w in list {
        let name = w.path.rsplit('/').next().unwrap_or(&w.path).to_owned();
        let mut subtitle = format!(
            "{} \u{00B7} {}",
            if w.branch.is_empty() {
                let short: String = w.head.chars().take(7).collect();
                tr_with("detached at {commit}", &[("commit", &short)])
            } else {
                w.branch.clone()
            },
            w.path
        );
        if w.prunable {
            subtitle = format!("{} \u{00B7} {subtitle}", tr("folder missing"));
        } else if let Some(why) = w.locked.as_ref().filter(|why| !why.is_empty()) {
            // The badge says it's locked; the subtitle, why.
            subtitle = format!("{why} \u{00B7} {subtitle}");
        }
        let mut row = ScreenRow::new(w.path.clone(), name)
            .subtitle(subtitle)
            .symbol(
                if w.main { "house" } else { "square.on.square" },
                if w.main { "accent" } else { "gray" },
            )
            .folder(w.path.clone());
        if w.main {
            row = row.badge(tr("main worktree"));
        } else {
            if w.locked.is_some() {
                row = row.badge(tr("Locked")).action(
                    Action::new("worktree-unlock", tr("Unlock"))
                        .symbol("lock.open")
                        .for_one(),
                );
            } else {
                row = row
                    .action(
                        Action::new("worktree-remove", tr("Remove"))
                            .symbol("trash")
                            .destructive(if w.branch.is_empty() {
                                tr("Remove this worktree? Its folder is deleted, with files git ignores there and changes to files it was told not to look at.")
                            } else {
                                tr("Remove this worktree? Its folder is deleted, with files git ignores there and changes to files it was told not to look at; the branch stays.")
                            }),
                    )
                    .action(
                        Action::new("worktree-lock", tr("Lock\u{2026}"))
                            .symbol("lock")
                            .for_one(),
                    );
            }
            if !w.prunable {
                row = row.action(
                    Action::new("worktree-move", tr("Move\u{2026}"))
                        .symbol("folder")
                        .for_one(),
                );
            }
        }
        section = section.row(row);
    }
    screen.section(section)
}

/// A submodule as `git submodule status` reports it: a mark (" " in place, "-" not
/// initialised, "+" at another commit, "U" with conflicts), the commit, the path, and
/// what `describe` says in parentheses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub mark: char,
    pub commit: String,
    pub describe: String,
}

impl Submodule {
    pub fn parse(output: &str) -> Vec<Submodule> {
        output
            .lines()
            .filter_map(|line| {
                let mut chars = line.chars();
                let mark = chars.next()?;
                let rest = chars.as_str();
                let mut parts = rest.splitn(2, ' ');
                let commit = parts.next()?.chars().take(7).collect();
                let tail = parts.next()?.trim();
                let (path, describe) = match tail.split_once(" (") {
                    Some((p, d)) => (p.trim().to_owned(), d.trim_end_matches(')').to_owned()),
                    None => (tail.to_owned(), String::new()),
                };
                Some(Submodule {
                    path,
                    mark,
                    commit,
                    describe,
                })
            })
            .collect()
    }

    /// Whether no branch, tag or server's branch is at its commit: git describes it by the
    /// nearest before it ("v1-2-g89abcde"), by its own hash alone, or not at all.
    fn on_no_ref(&self) -> bool {
        self.commit.starts_with(&self.describe)
            || (self.describe.starts_with(&self.commit)
                && self.describe.bytes().all(|b| b.is_ascii_hexdigit()))
            || self.describe.rsplit_once("-g").is_some_and(|(_, hash)| {
                hash.len() >= 4 && hash.bytes().all(|b| b.is_ascii_hexdigit())
            })
    }

    /// Its state, in English.
    pub fn state(&self) -> &'static str {
        match self.mark {
            '-' => "not set up",
            '+' => "at another commit than recorded",
            'U' => "in conflict",
            _ => "as recorded",
        }
    }

    /// Its state, in the user's language.
    pub fn state_text(&self) -> String {
        match self.mark {
            '-' => tr("not set up"),
            '+' => tr("at another commit than recorded"),
            'U' => tr("in conflict"),
            _ => tr("as recorded"),
        }
    }
}

/// The first submodule among `names` (all of the repository's, with none) whose own commits
/// Update would leave on no branch: made on a detached HEAD, after the commit this repository
/// records (staged, or in the commit `since`), or with that one not here yet to tell. Named
/// from the viewed folder.
pub fn on_no_branch(since: Option<&str>, names: &[String]) -> Result<Option<String>, Trouble> {
    let mut args = vec!["diff", "--submodule=log", "--ignore-submodules=dirty"];
    args.extend(since);
    args.push("--");
    args.extend(names.iter().map(String::as_str));
    let ahead = ahead(&crate::git_ok(&args)?);
    let prefix = crate::repo::prefix()?;
    let ahead: Vec<String> = ahead.iter().map(|n| crate::from_here(n, &prefix)).collect();
    // A branch, a tag or a server's branch at the commit is its description, whole.
    let all = match all_submodules(&prefix)? {
        Some(all) => all,
        None if ahead.is_empty() => return Ok(None),
        None => return Ok(ahead.into_iter().next()),
    };
    // One inside another says only that it's at some other commit than the one recorded there.
    let inside = |m: &Submodule| {
        let in_a = |path: &str| {
            m.path
                .strip_prefix(path)
                .is_some_and(|r| r.starts_with('/'))
        };
        m.mark == '+'
            && all.iter().any(|above| in_a(&above.path))
            && (names.is_empty() || names.iter().any(|n| in_a(n)))
    };
    Ok(all
        .iter()
        .find(|m| (ahead.contains(&m.path) || inside(m)) && m.on_no_ref() && !on_a_tip(&m.path))
        .map(|m| m.path.clone()))
}

/// Every submodule, those inside others too, but for the repositories committed with nothing
/// in `.gitmodules` about them: git says so of the first and stops, and takes none along.
/// `None` when one of those can't be left out, in a submodule.
pub fn all_submodules(prefix: &str) -> Result<Option<Vec<Submodule>>, Trouble> {
    Ok(submodules_but(prefix)?.map(|(listed, _)| listed))
}

/// What Update is to name: `names`, or with none every submodule when there's a repository
/// among them with nothing in `.gitmodules` about it, for which git updates none.
pub fn with_addresses(names: Vec<String>) -> Result<Vec<String>, Trouble> {
    if !names.is_empty() {
        return Ok(names);
    }
    let Some((all, without)) = submodules_but(&crate::repo::prefix()?)? else {
        return Ok(names);
    };
    if without.is_empty() {
        return Ok(names);
    }
    let mut own: Vec<String> = Vec::new();
    for module in all {
        let inside = |m: &String| {
            let rest = module.path.strip_prefix(m.as_str());
            rest.is_some_and(|rest| rest.starts_with('/'))
        };
        if !own.iter().any(inside) {
            own.push(module.path);
        }
    }
    Ok(own)
}

/// The submodules, and the pathspecs of those left out.
#[allow(clippy::type_complexity)]
fn submodules_but(prefix: &str) -> Result<Option<(Vec<Submodule>, Vec<String>)>, Trouble> {
    let mut without: Vec<String> = Vec::new();
    loop {
        let mut args = vec!["submodule", "status", "--recursive"];
        if !without.is_empty() {
            args.push("--");
            args.extend(without.iter().map(String::as_str));
        }
        let out = crate::git(&args)?;
        if out.succeeded() && !out.truncated {
            return Ok(Some((Submodule::parse(&out.stdout), without)));
        }
        let said = out.stderr.as_str();
        let unknown = said
            .split_once("no submodule mapping found in .gitmodules for path '")
            .and_then(|(_, rest)| rest.lines().next()?.strip_suffix('\''))
            .map(|name| format!(":!./{}", globless(&crate::from_here(name, prefix))));
        // All of them left out.
        if !without.is_empty() && said.contains("did not match any file(s) known to git") {
            return Ok(Some((Vec::new(), without)));
        }
        match unknown {
            Some(name) if without.len() < 50 && !without.contains(&name) => {
                without.push(name);
            }
            Some(_) => return Ok(None),
            None => return Err(crate::failure(&out)),
        }
    }
}

/// `name` as a pathspec of it alone: no character in it stands for others.
fn globless(name: &str) -> String {
    let mut whole = String::new();
    for c in name.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            whole.push('\\');
        }
        whole.push(c);
    }
    whole
}

/// The commits in the submodule at `name`, the one it's at or on its branches, that no branch
/// of its servers has; nothing when it isn't set up or git doesn't say.
pub fn not_pushed(name: &str) -> Vec<String> {
    let there = |args: &[&str]| {
        let args = [&["-C", name][..], args].concat();
        let out = chita_ext_sdk::run_tool("git", &args).ok()?;
        out.succeeded().then_some(out.stdout)
    };
    // Not set up, its folder is the repository's.
    if there(&["rev-parse", "--show-prefix"]).is_none_or(|prefix| !prefix.trim().is_empty()) {
        return Vec::new();
    }
    let mut log = vec!["log", "-n", "100", "--format=%h %s", "HEAD", "--branches"];
    log.extend(["--not", "--remotes"]);
    there(&log)
        .map(|listed| listed.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The submodules with commits of their own after the one recorded, in `git diff
/// --submodule=log`.
pub fn ahead(listed: &str) -> Vec<String> {
    let mut at = None;
    let mut ahead: Vec<String> = Vec::new();
    for line in listed.lines() {
        if let Some(rest) = line.strip_prefix("Submodule ") {
            // "name 1234567..89abcde:", or "(rewind)" with nothing of its own.
            let (rest, untold) = match rest.strip_suffix(" (commits not present)") {
                Some(rest) => (rest, true),
                None => (rest, false),
            };
            at = rest.rsplit_once(' ').map(|(name, _)| name.to_owned());
            if untold {
                ahead.extend(at.take());
            }
        } else if line.starts_with("  > ")
            && let Some(name) = at.take()
        {
            ahead.push(name);
        }
    }
    ahead
}

/// Whether the submodule at `path` has a branch checked out, which keeps its commits, or is
/// where a branch, a tag or a server's branch is: its own git folder says, when it can be
/// read from the viewed folder. Git describes it by a tag before it, if there's one.
fn on_a_tip(path: &str) -> bool {
    let read = |name: &str| {
        let bytes = chita_ext_sdk::read_file(name).ok()?;
        Some(String::from_utf8_lossy(&bytes).trim().to_owned())
    };
    let folder = match read(&format!("{path}/.git")) {
        // "gitdir: ../.git/modules/lib", from the submodule.
        Some(link) => link
            .strip_prefix("gitdir: ")
            .and_then(|to| resolved(path, to)),
        None => Some(format!("{path}/.git")),
    };
    let Some(folder) = folder else {
        return false;
    };
    let Some(head) = read(&format!("{folder}/HEAD")).filter(|h| !h.is_empty()) else {
        return false;
    };
    const KEPT: [&str; 3] = ["refs/heads", "refs/remotes", "refs/tags"];
    let packed = || {
        read(&format!("{folder}/packed-refs")).is_some_and(|all| {
            all.lines().any(|line| {
                line.split_once(' ').is_some_and(|(at, name)| {
                    at == head && KEPT.iter().any(|k| name.starts_with(k))
                })
            })
        })
    };
    let loose = || {
        let mut folders = KEPT.map(|k| format!("{folder}/{k}")).to_vec();
        let mut left = 2_000;
        while let Some(at) = folders.pop() {
            for entry in chita_ext_sdk::list_folder(&at).unwrap_or_default() {
                let name = format!("{at}/{}", entry.name);
                left -= 1;
                if left == 0 {
                    return false;
                }
                if entry.is_folder {
                    folders.push(name);
                } else if read(&name).as_ref() == Some(&head) {
                    return true;
                }
            }
        }
        false
    };
    head.starts_with("ref: ") || packed() || loose()
}

/// `to`, relative to `from`, without its "..": `None` when it's above where `from` starts.
fn resolved(from: &str, to: &str) -> Option<String> {
    let mut steps: Vec<&str> = from.split('/').collect();
    for step in to.split('/') {
        match step {
            ".." => {
                steps.pop()?;
            }
            "." => {}
            step => steps.push(step),
        }
    }
    (!to.starts_with('/')).then(|| steps.join("/"))
}

/// The submodules at another commit than the one recorded (staged, or in the commit `to`),
/// among `names` (all, with none), from the root.
fn elsewhere(to: Option<&str>, names: &[String]) -> Result<Vec<String>, Trouble> {
    let mut args = vec!["diff", "--raw", "-z", "--no-renames"];
    args.push("--ignore-submodules=none");
    args.extend(to);
    args.push("--");
    args.extend(names.iter().map(String::as_str));
    let listed = crate::all_of(&args)?;
    let mut parts = listed.split('\0');
    let mut found = Vec::new();
    // ":160000 160000 1234567 89abcde M", then the name.
    while let (Some(about), Some(name)) = (parts.next(), parts.next()) {
        if about.starts_with(":160000") {
            found.push(name.to_owned());
        }
    }
    Ok(found)
}

/// Why the submodules among `names` (all, with none) can't go to the commits recorded
/// (staged, or in the commit `to`): files there now where those have their own, which git
/// would write over when it ignores them.
pub fn in_the_way_of_update(to: Option<&str>, names: &[String]) -> Option<Trouble> {
    // Git goes to no commit it doesn't have, where it takes them along itself.
    match way_of_update(to, names, to.is_none()) {
        Ok(Way::Clear) => None,
        Ok(Way::Blocked(why) | Way::Unknown(why)) | Err(why) => Some(why),
    }
}

/// The same for a pull that brings `theirs`: git updates them all once it's in.
pub fn way_of_pull(theirs: &str) -> Way {
    way_of_update(Some(theirs), &[], true).unwrap_or_else(Way::Blocked)
}

/// Whether submodules can go where they're asked to.
pub enum Way {
    Clear,
    /// Something there would be lost.
    Blocked(Trouble),
    /// Where they'd go isn't here, to see what it has.
    Unknown(Trouble),
}

/// `fetches`: whether git would bring what they go to when it isn't here yet.
fn way_of_update(to: Option<&str>, names: &[String], fetches: bool) -> Result<Way, Trouble> {
    let modules = elsewhere(to, names)?;
    let prefix = crate::repo::prefix()?;
    if let Some(why) = own_files_there(to, names, fetches, &modules, &prefix)? {
        return Ok(Way::Blocked(why));
    }
    if modules.is_empty() {
        return Ok(Way::Clear);
    }
    // Only them, where git takes their names from here.
    let here: Option<Vec<String>> = modules
        .iter()
        .map(|m| crate::below(m, &prefix).map(str::to_owned))
        .collect();
    let mut args = vec![
        "diff",
        "--submodule=diff",
        // Those inside them too, at whatever commit they are.
        "--ignore-submodules=none",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--irreversible-delete",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-U0",
    ];
    args.extend(to);
    args.push("--");
    args.extend(here.iter().flatten().map(String::as_str));
    let mut listed = crate::all_of(&args)?;
    // What they'd go to isn't here yet: brought now, to be looked at as well.
    let missing = |listed: &str| {
        let mut lines = listed.lines();
        lines.any(|l| l.starts_with("Submodule ") && l.ends_with(" (commits not present)"))
    };
    if fetches && missing(&listed) {
        // Whether it all went well or not: what counts is what's here after it.
        let _ = crate::git(&["fetch", "-q", "--recurse-submodules=yes"]);
        listed = crate::all_of(&args)?;
        if missing(&listed) {
            return Ok(Way::Unknown(Trouble::titled(
                tr("The recorded commit isn\u{2019}t here yet"),
                tr(
                    "Without it there\u{2019}s no telling whether files git ignores in the submodule would be written over. Open the submodule and choose **Fetch** first.",
                ),
                "",
            )));
        }
    }
    let mut found = Vec::new();
    for place in set_up_inside(&listed, &modules, &prefix) {
        let Some(here) = crate::below(&place, &prefix) else {
            return Ok(Way::Blocked(not_seen_from_here(to)));
        };
        found.extend(files_of_no_repository(here));
    }
    for name in crate::patch::deleted(&listed) {
        // Not the repository's own files, which are looked at elsewhere.
        let in_one = |m: &String| name.strip_prefix(m).is_some_and(|r| r.starts_with('/'));
        if !modules.iter().any(in_one) {
            continue;
        }
        let Some(here) = crate::below(&name, &prefix) else {
            return Ok(Way::Blocked(not_seen_from_here(to)));
        };
        if crate::in_the_way(&[here.to_owned()]).unwrap_or(true) {
            found.push(name);
        }
    }
    Ok(if found.is_empty() {
        Way::Clear
    } else {
        Way::Blocked(crate::said::untracked_in_the_way(&found, ""))
    })
}

/// Where submodules inside others would be set up, from the root: `listed` has them as gone,
/// by their names in the one they're in, without saying which. Those of every one that's set
/// up are looked at, so a folder may be one that stays as it is.
fn set_up_inside(listed: &str, modules: &[String], prefix: &str) -> Vec<String> {
    let is_set_up = |path: &String| {
        crate::below(path, prefix).is_none_or(|here| {
            let there = chita_ext_sdk::list_folder(here).unwrap_or_default();
            there.iter().any(|e| e.name == ".git")
        })
    };
    let (mut set_up, mut places): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    // "Submodule deep/one 1234567...0000000 (submodule deleted)"
    for rest in listed.lines().filter_map(|l| l.strip_prefix("Submodule ")) {
        let gone = rest.strip_suffix(" (submodule deleted)");
        let Some((name, _)) = gone
            .or(rest
                .strip_suffix(':')
                .map(|r| r.strip_suffix(" (rewind)").unwrap_or(r)))
            .and_then(|r| r.rsplit_once(' '))
        else {
            continue;
        };
        let inside: Vec<String> = set_up.iter().map(|at| format!("{at}/{name}")).collect();
        if gone.is_some() {
            places.extend(inside);
            continue;
        }
        set_up.extend(inside.into_iter().filter(|path| is_set_up(path)));
        if modules.iter().any(|m| m == name) && !set_up.iter().any(|at| at == name) {
            set_up.push(name.to_owned());
        }
    }
    places.sort();
    places.dedup();
    places
}

pub fn not_seen_from_here(to: Option<&str>) -> Trouble {
    Trouble::titled(
        tr("Open the repository\u{2019}s top folder first"),
        match to {
            Some(_) => tr(
                "Git takes the submodules along (`submodule.recurse`), and what\u{2019}s in them can\u{2019}t be seen from this folder.",
            ),
            None => tr("What\u{2019}s in the submodule can\u{2019}t be seen from this folder."),
        },
        "",
    )
}

/// The user's own files in the folder of a submodule that isn't set up (moved to the Trash
/// and made again, say): git makes it one over them without a word, and no list of its own
/// has them. `modules` go to another commit; with `fetches`, all among `names` are set up.
fn own_files_there(
    to: Option<&str>,
    names: &[String],
    fetches: bool,
    modules: &[String],
    prefix: &str,
) -> Result<Option<Trouble>, Trouble> {
    if modules.is_empty() && !fetches {
        return Ok(None);
    }
    // Only Update sets up one nobody asked for: git leaves the others' folders alone.
    let wanted = |key: &str| {
        key == "submodule.active"
            || (key.starts_with("submodule.")
                && (key.ends_with(".url") || key.ends_with(".active")))
    };
    if to.is_some() && !crate::repo::Config::read().keys().any(wanted) {
        return Ok(None);
    }
    let moved: Vec<String> = modules
        .iter()
        .map(|m| crate::from_here(m, prefix))
        .collect();
    let among = |path: &str, all: &[String]| {
        let inside = |n: &String| {
            path.strip_prefix(n.as_str())
                .is_some_and(|r| r.starts_with('/'))
        };
        all.iter().any(|n| n == path || inside(n))
    };
    let all = all_submodules(prefix)?.unwrap_or_default();
    let set_up_now = |m: &&Submodule| {
        m.mark == '-'
            && (among(&m.path, &moved) || fetches && (names.is_empty() || among(&m.path, names)))
    };
    let mut places: Vec<String> = all
        .iter()
        .filter(set_up_now)
        .map(|m| m.path.clone())
        .collect();
    if places.iter().any(|p| p.starts_with("../")) {
        return Ok(Some(not_seen_from_here(to)));
    }
    // Those the commit brings, which git doesn't list yet.
    places.extend(moved.into_iter().filter(|m| !m.starts_with("../")));
    places.sort();
    places.dedup();
    let found: Vec<String> = places
        .iter()
        .flat_map(|p| files_of_no_repository(p))
        .collect();
    Ok((!found.is_empty()).then(|| crate::said::untracked_in_the_way(&found, "")))
}

/// The files in the folder at `path`, some of them when they're many; none when it's a
/// repository, or isn't there. What the Finder leaves in any folder doesn't count.
fn files_of_no_repository(path: &str) -> Vec<String> {
    const ENOUGH: usize = 100;
    let list = |at: &str| chita_ext_sdk::list_folder(at).unwrap_or_default();
    if list(path).iter().any(|e| e.name == ".git") {
        return Vec::new();
    }
    let (mut folders, mut found) = (vec![path.to_owned()], Vec::new());
    let mut looked = 0;
    while let Some(at) = folders.pop() {
        looked += 1;
        for entry in list(&at) {
            let name = format!("{at}/{}", entry.name);
            if entry.is_folder && looked < ENOUGH {
                folders.push(name);
            } else if entry.name != ".DS_Store" {
                found.push(name);
            }
        }
        if found.len() >= ENOUGH {
            break;
        }
    }
    found.sort();
    found
}

/// The Submodules section of the Worktrees screen; `root` is the repository's root.
pub fn submodules(list: &[Submodule], root: &str) -> Section {
    let root = root.trim_end_matches('/');
    let mut section = Section::new("submodules", tr("Submodules"));
    for m in list {
        let mut subtitle = m.state_text();
        if !m.describe.is_empty() {
            subtitle.push_str(&format!(" \u{00B7} {}", m.describe));
        }
        if !m.commit.is_empty() {
            subtitle.push_str(&format!(" \u{00B7} {}", m.commit));
        }
        let (color, symbol) = match m.mark {
            '-' => ("gray", "square.dashed"),
            '+' => ("orange", "square.stack.3d.up"),
            'U' => ("red", "exclamationmark.triangle.fill"),
            _ => ("blue", "square.stack.3d.up"),
        };
        section = section.row(
            ScreenRow::new(format!("{root}/{}", m.path), m.path.clone())
                .subtitle(subtitle)
                .symbol(symbol, color)
                .folder(format!("{root}/{}", m.path))
                .action(Action::new("submodule-update", tr("Update")).symbol("arrow.down.circle"))
                .action(
                    Action::new("submodule-remove", tr("Remove\u{2026}"))
                        .symbol("trash")
                        .for_one()
                        .destructive(tr(
                            "Remove this submodule? Its folder goes, files git ignores there too, with its entry in .gitmodules; commit to keep the change.",
                        )),
                ),
        );
    }
    section
}

/// A tag as `for-each-ref refs/tags` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// When it was made, in seconds since 1970; 0 when git didn't say.
    pub time: i64,
    pub subject: String,
}

impl Tag {
    /// Reads tab-separated `%(refname:lstrip=2)`, `%(creatordate:unix)`, `%(subject)`.
    pub fn parse(output: &str) -> Vec<Tag> {
        output
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(3, '\t').collect();
                if parts.is_empty() || parts[0].trim().is_empty() {
                    return None;
                }
                Some(Tag {
                    name: parts[0].trim().to_owned(),
                    time: parts
                        .get(1)
                        .and_then(|p| p.trim().parse().ok())
                        .unwrap_or(0),
                    subject: parts
                        .get(2)
                        .map(|p| p.trim().to_owned())
                        .unwrap_or_default(),
                })
            })
            .collect()
    }
}

/// The Tags section; on GitHub, with its releases and a way to make one.
pub fn tags(list: &[Tag], github: bool) -> Section {
    let mut section = Section::new("tags", tr("Tags"));
    if github {
        section = section.action(
            Action::show_screen(crate::issues::RELEASES, tr("Releases")).symbol("shippingbox"),
        );
    }
    for tag in list {
        let mut row = ScreenRow::new(format!("tag:{}", tag.name), tag.name.clone());
        if github {
            row = row.action(
                Action::new("release-new", tr("New Release\u{2026}"))
                    .symbol("shippingbox")
                    .group("server"),
            );
        }
        section = section.row(
            row
                .subtitle(tag.subject.clone())
                .time(tag.time)
                .symbol("tag", "gray")
                .action(Action::new("checkout", tr("Check Out")).symbol("arrow.right.circle"))
                .action(Action::new("archive-zip", tr("Export as ZIP")).symbol("doc.zipper"))
                .action(Action::new("tag-push", tr("Push to the Server")).symbol("arrow.up.circle").group("server"))
                .action(
                    Action::new("tag-delete-remote", tr("Delete from the Server"))
                        .symbol("icloud.slash")
                        .group("server")
                        .destructive(tr_with(
                            "Delete the tag {tag} from the server? It goes for everyone who uses the repository; here it stays.",
                            &[("tag", &tag.name)],
                        )),
                )
                .action(
                    Action::new("tag-delete", tr("Delete"))
                        .symbol("trash")
                        .destructive(tr_with(
                            "Delete the tag {tag}? If it was pushed, it stays on the server.",
                            &[("tag", &tag.name)],
                        )),
                )
                .primary("checkout"),
        );
    }
    section
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_is_called_by_a_whole_phrase_then_its_dates() {
        let title = |kind: &str, what: &str, branch: &str, since: &str, until: &str| {
            Search {
                kind: kind.into(),
                what: what.into(),
                branch: branch.into(),
                since: since.into(),
                until: until.into(),
                ..Default::default()
            }
            .title()
        };
        assert_eq!(
            title("message", "fix", "", "", ""),
            "Commits matching \u{201C}fix\u{201D}"
        );
        assert_eq!(
            title("message", "fix", "main", "2 weeks ago", ""),
            "Commits on main matching \u{201C}fix\u{201D} \u{00B7} since 2 weeks ago"
        );
        assert_eq!(
            title("path", "a.txt", "", "", ""),
            "Commits that change a.txt"
        );
        assert_eq!(
            title("message", "", "main", "2026-01-31", "yesterday"),
            "Commits on main \u{00B7} from 2026-01-31 to yesterday"
        );
        assert_eq!(
            title("message", "", "", "", "yesterday"),
            "Commits \u{00B7} until yesterday"
        );
        // The order of words is each language's own.
        chita_ext_sdk::l10n::register(include_str!("../extension.json"));
        chita_ext_sdk::l10n::set_language("ja");
        assert_eq!(
            title("message", "fix", "main", "", ""),
            "\u{300C}fix\u{300D}に一致するmainのコミット"
        );
        chita_ext_sdk::l10n::set_language("");
    }

    #[test]
    fn a_commit_comes_after_its_children_whatever_the_dates() {
        let c = |hash: &str, parents: &[&str]| Commit {
            hash: hash.into(),
            short: hash.into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            author: String::new(),
            time: 0,
            refs: String::new(),
            subject: hash.into(),
        };
        // As git listed a straight line made in one second, from three refs: "t" (tagged)
        // before its child "n4".
        let listed = vec![
            c("n6", &["n5"]),
            c("t", &["p"]),
            c("n3", &["n2"]),
            c("n5", &["n4"]),
            c("p", &["n3"]),
            c("n2", &["n1"]),
            c("n4", &["t"]),
            c("n1", &[]),
        ];
        let order: Vec<String> = children_first(listed).into_iter().map(|c| c.hash).collect();
        assert_eq!(order, ["n6", "n5", "n4", "t", "p", "n3", "n2", "n1"]);
        assert!(
            layout(&children_first(vec![c("b", &["a"]), c("a", &[])]))
                .iter()
                .all(|cell| cell.lane == 0)
        );
        // A merge's two sides stay where git put them; nothing moves when all is in order.
        let merge = vec![
            c("m", &["x", "y"]),
            c("y", &["a"]),
            c("x", &["a"]),
            c("a", &[]),
        ];
        let order: Vec<String> = children_first(merge).into_iter().map(|c| c.hash).collect();
        assert_eq!(order, ["m", "y", "x", "a"]);
    }

    fn commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
        Commit {
            hash: hash.into(),
            short: hash[..1].into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            author: "A".into(),
            time: 1_700_000_000,
            refs: String::new(),
            subject: subject.into(),
        }
    }

    #[test]
    fn a_line_of_commits_stays_in_one_lane() {
        let commits = [
            commit("c", &["b"], "C"),
            commit("b", &["a"], "B"),
            commit("a", &[], "A"),
        ];
        let cells = layout(&commits);
        assert!(cells.iter().all(|c| c.lane == 0));
        assert_eq!(cells[0].below, vec![(0, 0)]);
        assert_eq!(cells[1].above, vec![(0, 0)]);
        assert!(cells[2].below.is_empty());
    }

    #[test]
    fn a_merge_opens_a_lane_and_the_branch_closes_it() {
        // m merges f into d; f branched from a; d's parent is a.
        //   m
        //   |\
        //   d f
        //   |/
        //   a
        let commits = [
            commit("m", &["d", "f"], "Merge"),
            commit("d", &["a"], "D"),
            commit("f", &["a"], "F"),
            commit("a", &[], "A"),
        ];
        let cells = layout(&commits);
        assert_eq!(cells[0].lane, 0);
        assert_eq!(cells[0].below, vec![(0, 0), (0, 1)]);
        assert_eq!(cells[1].lane, 0);
        assert_eq!(cells[1].above, vec![(0, 0), (1, 1)]);
        assert_eq!(cells[1].below, vec![(0, 0), (1, 1)]);
        assert_eq!(cells[2].lane, 1);
        // f's parent a is already awaited in lane 0: its line bends there, and lane 0 goes on.
        assert_eq!(cells[2].below, vec![(1, 0), (0, 0)]);
        assert_eq!(cells[3].lane, 0);
        assert_eq!(cells[3].above, vec![(0, 0)]);
        assert!(cells[3].below.is_empty());
    }

    #[test]
    fn history_shows_what_fits() {
        let text = "x".repeat(20_000);
        let many: Vec<Commit> = (0..1000)
            .map(|n| {
                let parent = (n + 1).to_string();
                commit(&n.to_string(), &[&parent], &text)
            })
            .collect();
        // Whole texts for subjects: fewer, and the rest searched.
        let (fit, older) = shown(&many, 5);
        assert!((200..400).contains(&fit.len()), "{}", fit.len());
        assert_eq!(older, Older::Search);
        assert_eq!(shown(&many[..100], 5), (&many[..100], Older::None));
        // Thousands of branches side by side: lines through every row.
        let wide: Vec<Commit> = (0..6401)
            .map(|n| commit(&n.to_string(), &[&format!("p{n}")], "S"))
            .collect();
        let (fit, older) = shown(&wide, 9);
        assert!((400..1000).contains(&fit.len()), "{}", fit.len());
        assert_eq!(older, Older::Search);
        // A subject that is a whole text, and a commit with thousands of tags.
        // As git writes them.
        let between = ", ";
        let tags: Vec<String> = (0..2000).map(|n| format!("tag: v{n}")).collect();
        let line = format!(
            "a\u{1f}a\u{1f}\u{1f}A\u{1f}1\u{1f}HEAD -> main, {}\u{1f}{}\n",
            tags.join(between),
            "\u{e9}".repeat(3000)
        );
        let read = &Commit::parse(&line)[0];
        assert!(read.is_head() && read.refs.len() <= REFS_MOST);
        assert!(read.refs.contains("tag: v1,") && !read.refs.ends_with(','));
        assert_eq!(read.subject.chars().count(), SUBJECT_MOST + 1);
    }

    #[test]
    fn commits_tags_and_worktrees_are_read_from_gits_lines() {
        let commits = Commit::parse(
            "abc\u{1f}a\u{1f}def ghi\u{1f}Ann\u{1f}1700000000\u{1f}HEAD -> main, tag: v1, origin/main\u{1f}Merge it\n",
        );
        assert_eq!(commits[0].parents, vec!["def", "ghi"]);
        assert_eq!(commits[0].time, 1_700_000_000);
        assert_eq!(commits[0].badge(), "main \u{00B7} v1 \u{00B7} origin/main");
        let screen = history(
            &commits,
            Older::Show,
            Some("main"),
            &Default::default(),
            false,
        );
        assert_eq!(screen.toolbar[0].id, chita_ext_sdk::MORE);
        assert_eq!(
            screen.sections[0].rows[0].badge,
            "main \u{00B7} v1 \u{00B7} origin/main"
        );
        assert!(screen.sections[0].rows[0].graph.is_some());
        // The date goes as a time, for Chita to write in the user's language.
        assert_eq!(screen.sections[0].rows[0].subtitle, "a \u{00B7} Ann");
        assert_eq!(screen.sections[0].rows[0].time, 1_700_000_000);

        let trees = Worktree::parse(
            "worktree /r\nHEAD 0123456789\nbranch refs/heads/main\n\nworktree /r-feature\nHEAD 89abcdef0\nbranch refs/heads/feature\n\nworktree /r-detached\nHEAD 1111111aa\ndetached\n",
        );
        assert_eq!(trees.len(), 3);
        assert!(trees[0].main && trees[0].branch == "main");
        assert_eq!(
            (trees[2].branch.as_str(), trees[2].head.as_str()),
            ("", "1111111aa")
        );
        let screen = worktrees(&trees);
        assert_eq!(screen.sections[0].rows[0].badge, "main worktree");
        assert_eq!(screen.sections[0].rows[1].folder, "/r-feature");
        assert_eq!(screen.sections[0].rows[1].actions[0].id, "worktree-remove");
        let ids = |row: &ScreenRow| row.actions.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        assert_eq!(
            ids(&screen.sections[0].rows[1]),
            ["worktree-remove", "worktree-lock", "worktree-move"]
        );
        assert!(screen.toolbar.iter().all(|a| a.id != "worktree-prune"));
        let list = Worktree::parse(
            "worktree /r\nHEAD 0123456789\nbranch refs/heads/main\n\nworktree /r-a\nHEAD 89abcdef0\nbranch refs/heads/a\nlocked on a stick\n\nworktree /r-b\nHEAD 1111111aa\nbranch refs/heads/b\nprunable gitdir file points to non-existent location\n",
        );
        assert_eq!(list[1].locked.as_deref(), Some("on a stick"));
        assert!(list[2].prunable && list[2].locked.is_none());
        let screen = worktrees(&list);
        assert_eq!(
            ids(&screen.sections[0].rows[1]),
            ["worktree-unlock", "worktree-move"]
        );
        assert_eq!(
            ids(&screen.sections[0].rows[2]),
            ["worktree-remove", "worktree-lock"]
        );
        assert!(screen.toolbar.iter().any(|a| a.id == "worktree-prune"));

        let modules = Submodule::parse(
            " 0123456789abcdef libs/one (v1.2-3-g0123456)\n-fedcba9876543210 libs/two\n+aaaaaaa libs/three (heads/main)\n",
        );
        assert_eq!(modules.len(), 3);
        assert_eq!(
            (
                modules[0].path.as_str(),
                modules[0].mark,
                modules[0].describe.as_str()
            ),
            ("libs/one", ' ', "v1.2-3-g0123456")
        );
        assert_eq!(
            (modules[1].state(), modules[2].state()),
            ("not set up", "at another commit than recorded")
        );
        // With nothing before it to go by, git gives a commit's own hash.
        let alone = Submodule::parse("+0123456789abcdef lib (0123456789)\n");
        assert_eq!(
            [&modules[0], &modules[2], &alone[0]].map(Submodule::on_no_ref),
            [true, false, true]
        );
        let section = submodules(&modules, "/r/");
        assert_eq!(section.rows[1].folder, "/r/libs/two");
        let tags = Tag::parse("v1\t1699000000\tFirst release\nv2\t\t\n");
        assert_eq!(tags.len(), 2);
        let section = super::tags(&tags, false);
        assert_eq!(section.rows[0].id, "tag:v1");
        assert_eq!(
            (section.rows[0].subtitle.as_str(), section.rows[0].time),
            ("First release", 1_699_000_000)
        );
        assert_eq!(section.rows[1].time, 0);
    }
}

//! Going back: the last commit taken back with its changes kept, the branch moved to an
//! earlier (or any) commit, and the commits that went missing that way found again from
//! where HEAD has been (its reflog). The screen's parsing and layout are pure.

use chita_ext_sdk::{Action, Screen, ScreenRow, Section, tr, tr_in, tr_with};

/// How far a branch moved to another commit takes what's in the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// The changes since that commit stay, staged (`reset --soft`).
    Staged,
    /// They stay, not staged (`reset --mixed`).
    Unstaged,
    /// Everything is as it was in that commit (`reset --hard`), what was in the folder
    /// put away first, for Undo Discard.
    Nothing,
}

impl Keep {
    pub fn from_command(command: &str) -> Option<Keep> {
        match command {
            "reset-staged" => Some(Keep::Staged),
            "reset-unstaged" => Some(Keep::Unstaged),
            "reset-hard" => Some(Keep::Nothing),
            _ => None,
        }
    }

    pub fn option(self) -> &'static str {
        match self {
            Keep::Staged => "--soft",
            Keep::Unstaged => "--mixed",
            Keep::Nothing => "--hard",
        }
    }
}

/// The three ways of moving the branch to a commit, for its row's menu.
pub fn move_actions(branch: &str) -> Vec<Action> {
    let names = [("branch", branch)];
    vec![
        Action::new("reset-staged", tr("Move Branch Here, Changes Staged"))
            .for_one()
            .symbol("arrow.uturn.backward.circle")
            .group("move"),
        Action::new("reset-unstaged", tr("Move Branch Here, Changes Unstaged"))
            .for_one()
            .symbol("arrow.uturn.backward")
            .group("move"),
        Action::new("reset-hard", tr("Move Branch Here, Discard Changes"))
            .for_one()
            .symbol("arrow.uturn.backward.square")
            .group("move")
            .destructive(if crate::keep::unrecorded() { tr_with("Move {branch} to this commit and make the folder as it was then? What isn\u{2019}t committed goes to a stash first (Undo Discard brings it back). Commits after this one leave the branch, and this repository keeps no record of them (`core.logAllRefUpdates`): to keep them, make a branch first.", &names) } else { tr_with("Move {branch} to this commit and make the folder as it was then? What isn\u{2019}t committed goes to a stash first (Undo Discard brings it back); commits after this one leave the branch (Lost Commits finds them).", &names) }),
    ]
}

/// A place HEAD has been, as `git log -g --format=%H%x1f%h%x1f%an%x1f%ct%x1f%gs%x1f%s`
/// lists them, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub time: i64,
    /// What moved HEAD there ("reset: moving to HEAD~1", "commit: Fix it").
    pub why: String,
    pub subject: String,
}

impl Visit {
    pub fn parse(output: &str) -> Vec<Visit> {
        output
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('\u{1f}').collect();
                if parts.len() < 6 {
                    return None;
                }
                Some(Visit {
                    hash: parts[0].trim().to_owned(),
                    short: parts[1].trim().to_owned(),
                    author: parts[2].trim().to_owned(),
                    time: parts[3].trim().parse().unwrap_or(0),
                    why: parts[4].trim().to_owned(),
                    subject: parts[5..].join("\u{1f}").trim().to_owned(),
                })
            })
            .collect()
    }
}

/// A commit HEAD left that no branch holds, and what moved HEAD away from it (the entry
/// after it: an entry says how HEAD got to its commit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lost<'a> {
    pub visit: &'a Visit,
    pub left_by: &'a str,
}

/// The commits HEAD was on that no branch or tag holds any more (`reachable`: what
/// `rev-list --all` lists), each once, newest visit first.
pub fn lost<'a>(visits: &'a [Visit], reachable: &std::collections::HashSet<&str>) -> Vec<Lost<'a>> {
    let mut seen = std::collections::HashSet::new();
    visits
        .iter()
        .enumerate()
        .filter(|(_, v)| !reachable.contains(v.hash.as_str()))
        .filter(|(_, v)| seen.insert(v.hash.as_str()))
        .map(|(i, visit)| Lost {
            visit,
            left_by: i
                .checked_sub(1)
                .map_or("", |newer| visits[newer].why.as_str()),
        })
        .collect()
}

/// The oldest commit time among `visits`: commits reachable from a branch that are older
/// than it can't be among them, so `rev-list --all` stops there.
pub fn oldest(visits: &[Visit]) -> i64 {
    visits.iter().map(|v| v.time).min().unwrap_or(0)
}

/// The Lost Commits screen: commits to bring back, by making a branch of them, moving the
/// current one there, or picking them onto it.
pub fn screen(lost: &[Lost], branch: Option<&str>) -> Screen {
    let mut section = Section::new("lost", tr("Not on Any Branch")).help(tr(
        "Commits you were on that no branch or tag holds any more (after Undo Last Commit, moving a branch, a rebase, or deleting a branch you had checked out). Git forgets them after a few weeks.",
    ));
    for found in lost {
        let visit = found.visit;
        let mut subtitle = format!("{} \u{00B7} {}", visit.short, visit.author);
        if !found.left_by.is_empty() {
            subtitle = format!("{subtitle} \u{00B7} {}", what_moved(found.left_by));
        }
        let mut row = ScreenRow::new(visit.hash.clone(), visit.subject.clone())
            .subtitle(subtitle)
            .time(visit.time)
            .symbol("clock.arrow.circlepath", "orange")
            .action(
                Action::new("branch-here", tr("New Branch Here\u{2026}"))
                    .symbol("arrow.triangle.branch")
                    .group("bring"),
            )
            .action(
                Action::new("cherry-pick", tr("Cherry-Pick onto Current"))
                    .symbol("arrow.down.doc")
                    .group("bring"),
            )
            .primary("branch-here");
        if let Some(branch) = branch {
            for action in move_actions(branch) {
                row = row.action(action);
            }
        }
        section = section.row(row);
    }
    Screen::new()
        .inspector("commit-show")
        .empty(if crate::keep::unrecorded() {
            tr("This repository keeps no record of the commits you\u{2019}ve been on (`core.logAllRefUpdates`), so there\u{2019}s no telling whether some are on no branch.")
        } else {
            tr("Nothing is lost: every commit you\u{2019}ve been on is on a branch or a tag.")
        })
        .section(section)
}

/// Earlier Positions: where `branch` has been, newest first, as its reflog lists them
/// (`visits`), each commit once with what last moved it there; when it's the one checked out
/// (`checked_out`), it can be moved back to any of them.
pub fn positions(visits: &[Visit], branch: &str, checked_out: bool) -> Screen {
    let mut section = Section::new("positions", tr_with("Where {branch} has been", &[("branch", branch)]))
        .help(tr("Every commit the branch was on, newest first, and what moved it there. Git forgets them after a few months."));
    // Each commit once, at its latest visit: a row's id is its commit.
    let mut seen = std::collections::HashSet::new();
    for (i, visit) in visits.iter().enumerate() {
        if !seen.insert(visit.hash.as_str()) {
            continue;
        }
        let now = i == 0;
        let mut subtitle = format!("{} \u{00B7} {}", visit.short, did(&visit.why));
        if now {
            subtitle = format!("{subtitle} \u{00B7} {}", tr("now"));
        }
        let mut row = ScreenRow::new(visit.hash.clone(), visit.subject.clone())
            .subtitle(subtitle)
            .time(visit.time)
            .symbol(
                if now {
                    "largecircle.fill.circle"
                } else {
                    "circle"
                },
                if now { "green" } else { "gray" },
            )
            .action(
                Action::new("branch-here", tr("New Branch Here\u{2026}"))
                    .symbol("arrow.triangle.branch")
                    .group("bring"),
            );
        if !now {
            row = row.action(
                Action::show_item(
                    "compare",
                    &format!("{}..{branch}", visit.hash),
                    tr("Compare with Now"),
                )
                .symbol("arrow.left.arrow.right")
                .group("compare"),
            );
            if checked_out {
                for action in move_actions(branch) {
                    row = row.action(action);
                }
            }
        }
        section = section.row(row);
    }
    Screen::new()
        .inspector("commit-show")
        .empty(tr_with(
            "Git hasn\u{2019}t kept where {branch} has been.",
            &[("branch", branch)],
        ))
        .section(section)
}

/// What a reflog entry says was done, in a few words ("Commit “Fix it”", "Merge of
/// feature"), for Earlier Positions and Undo.
pub fn did(why: &str) -> String {
    let (action, rest) = why.split_once(": ").unwrap_or((why, ""));
    let action = action.trim();
    let rest = rest.trim();
    let first = |s: &str| s.split_whitespace().next().unwrap_or("").to_owned();
    if action == "commit (initial)" {
        tr_with(
            "First commit \u{201C}{subject}\u{201D}",
            &[("subject", rest)],
        )
    } else if action == "commit (amend)" {
        tr_with("Amend of \u{201C}{subject}\u{201D}", &[("subject", rest)])
    } else if action == "commit (merge)" {
        tr_with(
            "Merge commit \u{201C}{subject}\u{201D}",
            &[("subject", rest)],
        )
    } else if action.starts_with("commit") {
        tr_with("Commit \u{201C}{subject}\u{201D}", &[("subject", rest)])
    } else if let Some(name) = action.strip_prefix("merge ") {
        tr_with("Merge of {branch}", &[("branch", name.trim())])
    } else if action.starts_with("pull") {
        tr_in("position", "Pull")
    } else if action.starts_with("rebase") {
        tr_in("position", "Rebase")
    } else if action.starts_with("reset") {
        let to = rest.strip_prefix("moving to ").unwrap_or(rest);
        tr_with(
            "Move to {commit}",
            &[("commit", &crate::compare::label(to))],
        )
    } else if action.starts_with("cherry-pick") {
        tr_with(
            "Cherry-pick of \u{201C}{subject}\u{201D}",
            &[("subject", rest)],
        )
    } else if action.starts_with("revert") {
        tr_with(
            "Revert \u{201C}{subject}\u{201D}",
            &[(
                "subject",
                rest.trim_start_matches("Revert ").trim_matches('"'),
            )],
        )
    } else if action.to_ascii_lowercase().starts_with("branch") {
        // "branch: Created from main", "branch: Reset to main", "Branch: renamed …".
        if rest.starts_with("Created from") {
            tr_with(
                "Made from {commit}",
                &[("commit", &first(rest.trim_start_matches("Created from")))],
            )
        } else {
            tr("Renamed or reset")
        }
    } else if action.starts_with("am") {
        tr("Patches applied")
    } else if action.starts_with("push") || action.starts_with("update by push") {
        tr("Pushed here")
    } else if action.starts_with("fetch") {
        tr("Fetched")
    } else if action.starts_with("clone") {
        tr("Cloned")
    } else {
        // Another program's words, or none: git's own log has them.
        tr("Moved")
    }
}

/// What a reflog entry says moved HEAD away from a commit, in a few words.
fn what_moved(why: &str) -> String {
    let (action, _) = why.split_once(':').unwrap_or((why, ""));
    let action = action.trim();
    if action.starts_with("reset") {
        tr("left by a move or an undo")
    } else if action.starts_with("rebase")
        || action.starts_with("pull") && action.contains("rebase")
    {
        tr("left by a rebase")
    } else if action.starts_with("pull") {
        tr("left by a pull")
    } else if action.starts_with("merge") {
        tr("left by a merge")
    } else if action.starts_with("commit (amend)") {
        tr("replaced by an amend")
    } else if action.starts_with("checkout") {
        tr("left by a checkout")
    } else if ["commit", "cherry-pick", "revert", "am"]
        .iter()
        .any(|made| action.starts_with(made))
    {
        tr("followed by another commit")
    } else {
        tr("left by another command")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_commits_are_the_unreachable_ones_once_each() {
        let out = "b2\u{1f}b\u{1f}Ann\u{1f}20\u{1f}reset: moving to HEAD~1\u{1f}Second\n\
                   a1\u{1f}a\u{1f}Ann\u{1f}30\u{1f}commit: Third\u{1f}Third\n\
                   a1\u{1f}a\u{1f}Ann\u{1f}30\u{1f}commit (amend): Third\u{1f}Third\n\
                   c3\u{1f}c\u{1f}Bo\u{1f}10\u{1f}commit (initial): First\u{1f}First\u{1f}with a unit separator\n";
        let visits = Visit::parse(out);
        assert_eq!(visits.len(), 4);
        assert_eq!(visits[3].subject, "First\u{1f}with a unit separator");
        assert_eq!(oldest(&visits), 10);
        let reachable: std::collections::HashSet<&str> = ["b2", "c3"].into_iter().collect();
        let found = lost(&visits, &reachable);
        assert_eq!(
            found
                .iter()
                .map(|l| l.visit.hash.as_str())
                .collect::<Vec<_>>(),
            ["a1"]
        );
        assert_eq!(what_moved(found[0].left_by), "left by a move or an undo");
        assert_eq!(what_moved("commit (amend): x"), "replaced by an amend");
        // What git wrote in English never shows: what isn't known is said as such.
        for (why, said) in [
            ("commit: Next", "followed by another commit"),
            ("cherry-pick: Next", "followed by another commit"),
            ("merge side: Fast-forward", "left by a merge"),
            ("pull: Fast-forward", "left by a pull"),
            (
                "pull --rebase (start): checkout 0123abc",
                "left by a rebase",
            ),
            ("filter-branch: rewrite", "left by another command"),
        ] {
            assert_eq!(what_moved(why), said, "{why}");
        }
        assert_eq!(did("clone: from github.com:them/it"), "Cloned");
        assert_eq!(
            did("Branch: renamed refs/heads/a to refs/heads/b"),
            "Renamed or reset"
        );
        assert_eq!(did("filter-branch: rewrite"), "Moved");
        assert_eq!(did(""), "Moved");
        assert_eq!(did("commit: Fix it"), "Commit \u{201C}Fix it\u{201D}");
        assert_eq!(did("merge feature/x: Fast-forward"), "Merge of feature/x");
        assert_eq!(did("reset: moving to HEAD~1"), "Move to HEAD~1");
        assert_eq!(
            did("rebase (finish): refs/heads/main onto 0123abc"),
            "Rebase"
        );
        assert_eq!(did("branch: Created from main"), "Made from main");
        assert_eq!(
            did("revert: Revert \"Add x\""),
            "Revert \u{201C}Add x\u{201D}"
        );
        let screen = positions(&visits[..2], "main", true);
        let rows = &screen.sections[0].rows;
        assert_eq!(rows[0].id, "b2");
        assert!(rows[0].actions.iter().all(|a| a.id != "reset-hard"));
        assert!(rows[1].actions.iter().any(|a| a.id == "reset-hard"));
        assert!(
            rows[1]
                .actions
                .iter()
                .any(|a| a.id == "show-screen:compare/a1..main")
        );
    }

    #[test]
    fn moving_offers_three_ways_and_asks_before_discarding() {
        let actions = move_actions("main");
        assert_eq!(
            actions.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["reset-staged", "reset-unstaged", "reset-hard"]
        );
        assert_eq!(actions[2].style, "destructive");
        assert_eq!(
            Keep::from_command("reset-hard").map(Keep::option),
            Some("--hard")
        );
        assert_eq!(Keep::from_command("reset"), None);
    }
}

//! Abort and Continue of what stopped: a merge, a cherry-pick, a revert, a rebase, patches or
//! a bisect. Git takes everything staged back with an operation, and a rebase every change
//! in the work tree: what's the operation's is worked out here, and the rest stays as it was.

use crate::keep::{self, Intended, Staged, Tree, Writes, commit, names, set_of};
use crate::said::{self, Trouble};
use crate::screens::InProgress;
use crate::{
    all_of, came_back, changes_in_conflict, exists, failure, git, git_ok, in_chunks, in_folder,
    plain, repo, settings, unmerged, with_hooks_note,
};
use chita_ext_sdk::{CommandResult, ToolOutput, tr};
use std::collections::HashSet;

/// The branch being rebased, as `git status` says it.
pub fn rebased_branch(status: &str) -> Option<&str> {
    let line = status
        .lines()
        .find_map(|l| l.split_once("rebasing branch '"))?
        .1;
    line.rsplit_once("' on '").map(|(branch, _)| branch)
}

/// The branch, or the commit, a bisect started from, as `git status` says it.
pub fn bisected_from(status: &str) -> Option<&str> {
    status
        .lines()
        .find_map(|l| l.split_once("started from branch '"))?
        .1
        .strip_suffix("'.")
}

/// The commits a series of cherry-picks or reverts still has to go through after the one it
/// stopped at, from git's list of them.
pub fn still_to_pick(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| {
            l.strip_prefix("pick ")
                .or_else(|| l.strip_prefix("revert "))?
                .split(' ')
                .next()
        })
        .skip(1)
        .map(str::to_owned)
        .collect()
}

/// The commits a rebase makes again, in order, as its list (`git-rebase-todo`) has them;
/// `None` when it has more than that in it (merges).
pub fn made_again(list: &str) -> Option<Vec<String>> {
    let mut commits = Vec::new();
    for line in list.lines() {
        let mut words = line.split_whitespace();
        match words.next().unwrap_or_default() {
            "pick" | "p" | "reword" | "r" | "edit" | "e" | "squash" | "s" | "fixup" | "f" => {
                // "fixup -C <commit>": the message alone is taken as well, and changes nothing.
                let commit = words.find(|w| !w.starts_with('-'))?;
                if commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                    commits.push(commit.to_owned());
                }
            }
            "merge" | "m" | "reset" | "t" => return None,
            _ => {}
        }
    }
    Some(commits)
}

/// The same, of the rebase that stopped, from git's own file: read from the repository's top
/// folder only, and in its main work tree.
fn still_made_again() -> Option<Vec<String>> {
    let path = git_ok(&["rev-parse", "--git-path", "rebase-merge/git-rebase-todo"]).ok()?;
    let list = chita_ext_sdk::read_file(path.trim_end_matches(['\n', '\r'])).ok()?;
    made_again(&String::from_utf8_lossy(&list))
}

/// The commit `what`, which stopped in `tree`, started from.
fn started_at(what: InProgress, tree: &Tree) -> Option<String> {
    let kept = |name: &str| tree.commit(name);
    match what {
        InProgress::Rebase => {
            // The branch itself moves only at the end.
            let status = repo::stopped_status().unwrap_or_default();
            rebased_branch(&status)
                .and_then(|b| commit(&format!("refs/heads/{b}")))
                .or_else(|| kept("rebase-merge/orig-head"))
                .or_else(|| kept("rebase-apply/orig-head"))
                .or_else(|| commit("ORIG_HEAD"))
        }
        InProgress::CherryPick | InProgress::Revert => kept("sequencer/head"),
        // Where `git am` goes back to; it keeps no other note of it.
        InProgress::Patches => commit("ORIG_HEAD"),
        InProgress::Merge | InProgress::Bisect => None,
    }
    .or_else(|| commit("HEAD"))
}

// MARK: Abort

/// What the operation that stopped did to the files, worked out again.
#[derive(Debug, Default)]
struct Own {
    /// The paths it changed, and those it left in conflict, resolved since or not.
    changed: HashSet<String>,
    conflicts: HashSet<String>,
    /// Those the index hasn't as it left them, conflicts aside: changed since by the user.
    since: HashSet<String>,
}

impl Own {
    /// A patch goes in whole or not at all, but with the user's `am.threeWay`, where git
    /// merges it: what it left is written down then, the places in conflict marked. A stash
    /// brought back writes there too, and git doesn't take it away: only a tree with a
    /// patch's own marks is gone by. With none, what's staged is all the user's.
    fn of_a_patch() -> Result<Own, Trouble> {
        let Some(tree) = commit("AUTO_MERGE") else {
            return Ok(Own::default());
        };
        let changed = set_of(&["HEAD", &tree, "--"])?;
        let mut conflicts = set_of(&["--diff-filter=U"])?;
        let mut since = set_of(&["--cached", &tree, "--"])?;
        since.retain(|n| changed.contains(n) && !conflicts.contains(n));
        // Resolved since, those marked: in conflict as they were left.
        let mut resolved = Vec::new();
        let mut patched = false;
        for name in conflicts.iter().chain(&since) {
            let Ok(left) = git(&["show", &format!("{tree}:{name}")]) else {
                continue;
            };
            let mut marks = left.stdout.lines().filter(|l| l.starts_with("<<<<<<< "));
            let Some(first) = marks.next() else { continue };
            if !std::iter::once(first)
                .chain(marks)
                .all(|l| l.starts_with("<<<<<<< HEAD"))
            {
                return Ok(Own::default());
            }
            patched = true;
            resolved.push(name.clone());
        }
        if !patched {
            return Ok(Own::default());
        }
        conflicts.extend(resolved);
        since.retain(|n| !conflicts.contains(n));
        Ok(Own {
            changed,
            conflicts,
            since,
        })
    }

    fn of(what: InProgress) -> Result<Own, Trouble> {
        let head = match what {
            InProgress::Merge => "MERGE_HEAD",
            InProgress::CherryPick => "CHERRY_PICK_HEAD",
            InProgress::Revert => "REVERT_HEAD",
            InProgress::Rebase => "REBASE_HEAD",
            InProgress::Patches => return Own::of_a_patch(),
            InProgress::Bisect => return Ok(Own::default()),
        };
        let Some(head) = commit(head) else {
            return Ok(Own::default());
        };
        let (base, theirs) = match what {
            InProgress::Merge => (None, head),
            InProgress::Revert => (Some(head.clone()), crate::parent_or_empty(&head)),
            _ => (Some(crate::parent_or_empty(&head)), head),
        };
        let from = base.as_ref().map(|b| format!("--merge-base={b}"));
        let mut args = vec![
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
        ];
        args.extend(from.as_deref());
        args.extend(["HEAD", &theirs]);
        let out = git(&args)?;
        let (result, changed, conflicts) = if matches!(out.status, 0 | 1) && !out.truncated {
            let mut said = out.stdout.split('\0');
            let result = said.next().unwrap_or_default().to_owned();
            let conflicts = said.take_while(|n| !n.is_empty()).map(str::to_owned);
            let changed = set_of(&["HEAD", &result, "--"])?;
            (result, changed, conflicts.collect())
        } else {
            // A git from before it could: the commit's own version, or what git wrote down of
            // its merge, unless a stash brought back since took its place.
            let changed = match &base {
                Some(base) => set_of(&[base, &theirs, "--"])?,
                None => set_of(&[&format!("HEAD...{theirs}"), "--"])?,
            };
            let result = match commit("AUTO_MERGE") {
                Some(tree) if set_of(&["HEAD", &tree, "--"])?.is_subset(&changed) => tree,
                _ => theirs,
            };
            (result, changed, HashSet::new())
        };
        let mut since = set_of(&["--cached", &result, "--"])?;
        since.retain(|n| changed.contains(n) && !conflicts.contains(n));
        Ok(Own {
            changed,
            conflicts,
            since,
        })
    }
}

/// What's staged of `names`, to stage again as it is whatever the user's settings for diffs
/// (the contents are in the repository: a binary file's line is enough).
fn staged_patch(names: &[String]) -> Result<Vec<u8>, Trouble> {
    let mut patch = Vec::new();
    for chunk in names.chunks(200) {
        let mut args = vec![
            "diff",
            "--full-index",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "-U3",
            "--ignore-submodules=none",
            "--cached",
            "--",
        ];
        args.extend(chunk.iter().map(String::as_str));
        let out = chita_ext_sdk::run_tool_bytes("git", &settings::neutral(&args))?;
        if !out.succeeded() {
            return Err(failure(&out));
        }
        if out.truncated {
            return Err(tr("Too many changes to list them all here.").into());
        }
        patch.extend(out.bytes);
    }
    Ok(patch)
}

/// A stash made of the changes left in the work tree, its commit; `None` with none.
fn put_aside() -> Result<Option<String>, Trouble> {
    let before = commit("refs/stash");
    let out = git(&[
        "stash",
        "push",
        "-q",
        "--message=Changes kept while aborting",
    ])?;
    if !out.succeeded() {
        return Err(failure(&out));
    }
    Ok(commit("refs/stash").filter(|now| Some(now) != before.as_ref()))
}

/// Takes `stash` back into the work tree; what to say when it doesn't come back clean (it's
/// kept then).
fn take_back(stash: &str) -> Option<CommandResult> {
    let place = repo::stashes()
        .into_iter()
        .map(|s| s.id)
        .find(|id| id.ends_with(stash))
        .map(|id| crate::Stash::place(&id).0.to_owned())?;
    match git(&["stash", "pop", "-q", &place]) {
        Ok(out) if out.succeeded() => {
            crate::work::brought_back();
            None
        }
        Ok(out) if unmerged() => Some(changes_in_conflict(&out)),
        Ok(out) => Some(left_in_the_stash(&out)),
        Err(reason) => Some(CommandResult::message(reason)),
    }
}

/// Changes put aside that didn't come back, with nothing in conflict.
pub fn left_in_the_stash(out: &ToolOutput) -> CommandResult {
    CommandResult {
        markdown: true,
        ..CommandResult::alert(
            tr("Some of your changes are in a stash"),
            tr(
                "They don\u{2019}t fit the files as they are now. Take them back from **Stashes**, in **Changes**.",
            ),
        )
        .with_details(
            [out.stderr.trim(), out.stdout.trim()]
                .join("\n")
                .trim()
                .to_owned(),
        )
    }
}

/// The files in conflict that the operation left as the last commit has them (deleted on the
/// other side, or binary) and that have changes: git doesn't write those, so it doesn't stop
/// for what had been edited before, and its abort takes that for its own. A rebase, and a
/// merge that put everything aside, started with none.
fn left_alone(what: InProgress, own: &Own) -> Result<Vec<String>, Trouble> {
    if what == InProgress::Rebase || commit("MERGE_AUTOSTASH").is_some() {
        return Ok(Vec::new());
    }
    let same: Vec<String> = own.conflicts.difference(&own.changed).cloned().collect();
    if same.is_empty() {
        return Ok(same);
    }
    let mut changed = names(&["--ignore-submodules=all", "HEAD", "--"])?;
    let gone = set_of(&["--diff-filter=D", "HEAD", "--"])?;
    changed.retain(|n| same.contains(n) && !gone.contains(n));
    Ok(changed)
}

/// What was staged before the merge that stopped, which git put aside for it
/// (`merge.autoStash`).
pub fn merged_over(what: InProgress) -> Option<Staged> {
    (what == InProgress::Merge)
        .then(|| keep::still_there("MERGE_AUTOSTASH"))
        .flatten()
        .and_then(Staged::of)
}

/// `why` a merge didn't end well, with where the changes put aside for it are: in no list, when
/// git was stopped once the merge was over, before it brought them back.
pub fn with_put_aside(why: Trouble) -> Trouble {
    if keep::commit("MERGE_AUTOSTASH").is_none() || crate::in_progress().is_some() {
        return why;
    }
    match git(&["merge", "--quit"]) {
        Ok(out) if out.succeeded() => why.and(&tr(
            "What you hadn\u{2019}t committed is in a stash. Take it back from **Stashes**, in **Changes**.",
        )),
        _ => why,
    }
}

/// Aborts `what`: what's its own goes, and everything else is as it was, staged or not.
/// Refused with nothing touched when that can't be.
pub fn abort(what: InProgress) -> CommandResult {
    if what == InProgress::Bisect {
        return end_bisect();
    }
    if what == InProgress::Rebase
        && let Some(note) = keep::end_unstarted_rebase(&keep::dropped())
    {
        return note.map_or_else(CommandResult::nothing, CommandResult::message);
    }
    aborted(what).unwrap_or_else(CommandResult::from)
}

fn aborted(what: InProgress) -> Result<CommandResult, Trouble> {
    let tree = Tree::now()?;
    let to = started_at(what, &tree).unwrap_or_else(|| "HEAD".to_owned());
    let _intended = Intended::aside()?;
    let conflicts = set_of(&["--diff-filter=U"])?;
    let own = Own::of(what)?;
    // A submodule is left as it is, whatever commit it's at.
    let edited = set_of(&["--ignore-submodules=all"])?;
    let (theirs, mine): (Vec<String>, Vec<String>) = names(&["--cached"])?
        .into_iter()
        .filter(|n| !conflicts.contains(n))
        .partition(|n| own.changed.contains(n) || own.conflicts.contains(n));
    let mut both: Vec<String> = theirs
        .iter()
        .filter(|n| own.since.contains(*n) || edited.contains(*n))
        .cloned()
        .collect();
    // Where the branch goes back to another version of a file of the user's: added, it would
    // be written over once it's unstaged; edited after it was staged, as it was staged it
    // would be nowhere if that version didn't take it.
    let mut risked = set_of(&["--cached", "--diff-filter=A"])?;
    if what == InProgress::Rebase {
        risked.extend(edited.iter().cloned());
    }
    risked.retain(|n| mine.contains(n));
    if !risked.is_empty() {
        let moved = set_of(&["HEAD", &to, "--"])?;
        both.extend(risked.into_iter().filter(|n| moved.contains(n)));
    }
    // Git stops for these only once it has taken back what was resolved.
    if what == InProgress::Patches && !edited.is_empty() {
        let moved = set_of(&["HEAD", &to, "--"])?;
        let mut found: Vec<String> = edited
            .iter()
            .filter(|n| moved.contains(*n) && !conflicts.contains(*n) && !both.contains(n))
            .cloned()
            .collect();
        found.sort();
        if !found.is_empty() {
            return Err(Trouble::titled(
                tr("Nothing was aborted"),
                format!(
                    "{}\n{}",
                    tr(
                        "The patches change these files too, and you\u{2019}ve edited them since. Keep a copy of your edits, discard them in **Changes**, then abort:",
                    ),
                    said::list(&found)
                ),
                "",
            ));
        }
    }
    let untouched = left_alone(what, &own)?;
    if !untouched.is_empty() {
        let moved = set_of(&["HEAD", &to, "--"])?;
        both.extend(untouched.iter().filter(|n| moved.contains(*n)).cloned());
    }
    if !both.is_empty() {
        return Err(Trouble::titled(
            tr("Nothing was aborted"),
            format!(
                "{}\n{}",
                tr(
                    "Aborting would lose changes in these files. **Unstage** them to keep them as they are now, then abort:",
                ),
                said::list(&both)
            ),
            "",
        ));
    }
    let prefix = repo::prefix()?;
    let in_view =
        |names: &[String]| in_folder(&names.join("\0"), &prefix).ok_or_else(keep::staged_outside);
    let (here, untouched) = (in_view(&mine)?, in_view(&untouched)?);
    let mine: HashSet<String> = mine.into_iter().collect();
    let mut back = Writes::back_to(&to)?;
    if what == InProgress::Rebase {
        // Its own files are taken back before the branch is.
        back = back.and(Writes::back_to("HEAD")?);
    }
    let in_the_way = keep::refused(Ok(back.every().except(&mine)))
        .or_else(|| keep::submodules_in_the_way(&to, true))
        // Its abort is a hard reset, what's changed put aside before.
        .or_else(|| {
            (what == InProgress::Rebase)
                .then(|| keep::aside_refused(None).or_else(keep::unseen_refused))
                .flatten()
        });
    if let Some(refused) = in_the_way {
        return Err(refused.or_headline(tr("Nothing was aborted")));
    }
    let patch = staged_patch(&here)?;
    // What was staged before it, put aside meanwhile; staged again since, as it is now.
    let before = match what {
        InProgress::Rebase => Staged::remembered(&tree, &to),
        _ => merged_over(what),
    }
    .map(|staged| staged.except(&mine));

    // From here on, whatever goes wrong puts back what's staged.
    let again = || {
        let apply = |patch: &[u8]| {
            chita_ext_sdk::run_tool_with_input("git", &["apply", "--cached", "-"], patch)
                .is_ok_and(|out| out.succeeded())
        };
        if patch.is_empty() || apply(&patch) {
            return true;
        }
        // Some of it may be staged still, where taking it out stopped halfway, or as a stash
        // that came back in conflict left it.
        let mut out = here.clone();
        if let Ok(conflicts) = set_of(&["--diff-filter=U", "--relative"]) {
            out.retain(|n| !conflicts.contains(n));
        }
        let _ = in_chunks(&["restore", "--staged"], &out);
        // Each file by itself: one that can't be takes no other with it.
        let files = crate::patch::by_file(&patch);
        files.into_iter().filter(|one| !apply(one)).count() == 0
    };
    if let Err(why) = in_chunks(&["restore", "--staged"], &here) {
        again();
        return Err(why);
    }
    // Out of the conflict, they're as they were: changed, and not staged.
    let mut resolved = !untouched.is_empty();
    if let Err(why) = in_chunks(&["restore", "--staged"], &untouched) {
        again();
        return Err(halfway(why, resolved));
    }
    let mut aside = None;
    if what == InProgress::Rebase && !names(&["--diff-filter=u"])?.is_empty() {
        if !(conflicts.is_empty() && theirs.is_empty()) {
            // Its own taken back first: git makes no stash with files in conflict.
            let out = git(&["reset", "-q", "--merge"])?;
            if !out.succeeded() {
                again();
                return Err(failure(&out));
            }
            resolved = true;
        }
        aside = match put_aside() {
            Ok(aside) => aside,
            Err(why) => {
                again();
                return Err(halfway(why, resolved));
            }
        };
    }
    let held = (what == InProgress::Merge)
        .then(|| keep::still_there("MERGE_AUTOSTASH"))
        .flatten();
    let out = git(&[what.subcommand(), "--abort"]);
    let stopped = match &out {
        Ok(out) if out.succeeded() => None,
        Ok(out) => Some(failure(out)),
        Err(reason) => Some(Trouble::plain(reason.clone())),
    };
    let returned = aside.as_deref().and_then(take_back);
    if let Some(why) = stopped {
        again();
        // What was put aside is nowhere by then: git takes it off its notes first.
        let nowhere = held.filter(|held| {
            keep::commit("MERGE_AUTOSTASH").is_none()
                && keep::commit("refs/stash").as_ref() != Some(held)
        });
        let why = match nowhere {
            Some(held) => why.and(&keep::listed(&held)),
            None => why,
        };
        // Git may have taken it back before it stopped.
        resolved |=
            !conflicts.is_empty() && set_of(&["--diff-filter=U"]).is_ok_and(|left| left.is_empty());
        return Err(halfway(why, resolved));
    }
    let problem = out.ok().and_then(|out| came_back(&out));
    // Changes that didn't come back have what was staged of them in their stash.
    let note = match (&problem, before) {
        (None, Some(before)) => before.back(),
        _ => None,
    };
    if what == InProgress::Rebase {
        Staged::forget(&tree);
    }
    let staged = again();
    Ok(match (problem.or(returned), note) {
        (Some(problem), _) => problem,
        (None, Some(note)) => CommandResult::message(note),
        (None, None) if !staged => CommandResult::message(keep::not_staged_any_more()),
        (None, None) => CommandResult::nothing(),
    })
}

/// An abort that failed after what was resolved was taken back: going on would leave that
/// commit out.
fn halfway(why: Trouble, resolved: bool) -> Trouble {
    if resolved {
        why.and(&tr(
            "It\u{2019}s still in progress, with what you had resolved taken back. Choose **Abort** again: **Continue** would leave that commit out.",
        ))
    } else {
        why
    }
}

/// Ends a bisect where it started, over nothing that isn't git's: checked out first by what
/// stops for it. Commits made meanwhile are left on no branch, and said so.
fn end_bisect() -> CommandResult {
    let Some(status) = repo::stopped_status() else {
        return CommandResult::message(tr("Git couldn\u{2019}t say what\u{2019}s in progress."));
    };
    let mut left = CommandResult::nothing();
    // What was marked keeps its commits until then.
    let marked = all_of(&["for-each-ref", "--format=%(objectname)", "refs/bisect"]);
    if let Some(from) = bisected_from(&status) {
        let whole = format!("refs/heads/{from}");
        let to: &[&str] = if exists(&whole) {
            &["--end-of-options", from]
        } else {
            &["--detach", from]
        };
        match crate::switched(to) {
            Ok(done) if done.out.succeeded() => left = crate::commits_left(&done),
            Ok(done) => return failure(&done.out).into(),
            Err(why) => return why.into(),
        }
    }
    match plain(&["bisect", "reset"]) {
        done if done == CommandResult::nothing() => {
            let marked = marked.unwrap_or_default();
            let mut args = vec!["rev-list", "-n", "1"];
            args.extend(marked.lines());
            args.extend(["--not", "--all", "--"]);
            let on_none = (!marked.is_empty()).then(|| all_of(&args).unwrap_or_default());
            match on_none.as_deref().map(str::trim) {
                Some(commit) if !commit.is_empty() => crate::on_no_branch_any_more(commit),
                _ => left,
            }
        }
        failed => failed,
    }
}

// MARK: Continue

/// Continues `what`, when nothing that isn't git's is where its next commits go.
pub fn go_on(what: InProgress) -> CommandResult {
    if what == InProgress::Bisect {
        return CommandResult::message(tr("A bisect goes on by marking commits good or bad."));
    }
    let rebase = match what {
        InProgress::Rebase => match Tree::now() {
            Ok(tree) => started_at(what, &tree).map(|from| (tree, from)),
            Err(why) => return why.into(),
        },
        _ => None,
    };
    let next = match (&rebase, what) {
        (Some((tree, from)), _) => Writes::rest_of_rebase(
            from,
            still_made_again().as_deref(),
            tree.put_aside().as_deref(),
        ),
        (_, InProgress::CherryPick | InProgress::Revert) => {
            still_picked(what == InProgress::Revert)
        }
        _ => Ok(Writes::default()),
    };
    if let Some(refused) = keep::refused(next.map(Writes::every)) {
        return refused.into();
    }
    let staged = match &rebase {
        Some((tree, from)) => Staged::remembered(tree, from),
        None => merged_over(what),
    };
    let out = match git(&[what.subcommand(), "--continue"]) {
        Ok(out) if out.succeeded() => out,
        Ok(out) => match past_the_empty(what.subcommand(), out) {
            (out, _) if out.succeeded() => out,
            (out, _) => return with_put_aside(stopped_again(what, &out)).into(),
        },
        Err(reason) => return with_put_aside(Trouble::plain(reason)).into(),
    };
    if let Some(problem) = came_back(&out) {
        return problem;
    }
    if let Some(staged) = staged
        && crate::in_progress().is_none()
    {
        let note = staged.back();
        if let Some((tree, _)) = &rebase {
            Staged::forget(tree);
        }
        if let Some(note) = note {
            return CommandResult::message(note);
        }
    }
    with_hooks_note(String::new(), &out)
}

/// Why Continue stopped once more. A series of cherry-picks or reverts that stops for a file
/// in the way (one Chita couldn't foresee) goes past that commit when it continues.
fn stopped_again(what: InProgress, out: &ToolOutput) -> Trouble {
    let why = failure(out);
    let series = matches!(what, InProgress::CherryPick | InProgress::Revert);
    if series && out.stderr.contains("would be overwritten by") {
        return why.and(&tr(
            "**Continue** leaves out the commit it stopped at: choose that one again in **History** afterwards.",
        ));
    }
    why
}

/// What the commits a series of cherry-picks or reverts still has to go through write. Git
/// tells them in a file of its own, read from the repository's top folder only. Another work
/// tree's or a submodule's can't be: whatever any commit the series may have would write,
/// those the branch hasn't for a cherry-pick, those it has for a revert.
fn still_picked(back: bool) -> Result<Writes, Trouble> {
    if Tree::now()?.commit("sequencer/head").is_none() {
        return Ok(Writes::default());
    }
    let path = git_ok(&["rev-parse", "--git-path", "sequencer/todo"])?;
    let path = path.trim_end_matches(['\n', '\r']);
    if path.starts_with("../") && !repo::prefix()?.is_empty() {
        return Err(tr(
            "Open the repository\u{2019}s top folder to continue: more commits are to come.",
        )
        .into());
    }
    match chita_ext_sdk::read_file(path) {
        Ok(list) => Writes::commits(&still_to_pick(&String::from_utf8_lossy(&list)), back),
        Err(_) => Writes::any_picked(back),
    }
}

/// Goes past the commits whose changes are in already, which git stops at for each: the last
/// answer, and how many were passed. Never past a patch, nor past a commit whose changes
/// are in the work tree, not staged.
pub fn past_the_empty(subcommand: &str, mut out: ToolOutput) -> (ToolOutput, usize) {
    let mut passed = 0;
    let head = match subcommand {
        "cherry-pick" => "CHERRY_PICK_HEAD",
        "revert" => "REVERT_HEAD",
        "rebase" => "REBASE_HEAD",
        _ => return (out, passed),
    };
    let skip = format!("git {subcommand} --skip");
    let says =
        |out: &ToolOutput, text: &str| out.stderr.contains(text) || out.stdout.contains(text);
    // Nothing in conflict and nothing staged: nothing was left of it.
    let empty = || {
        let edited = names(&[])?;
        Ok::<bool, Trouble>(
            names(&["--cached"])?.is_empty()
                && (edited.is_empty()
                    || commit(head).is_some_and(|c| {
                        let parent = crate::parent_or_empty(&c);
                        set_of(&[&parent, &c, "--"])
                            .is_ok_and(|its| !edited.iter().any(|n| its.contains(n)))
                    })),
        )
    };
    while !out.succeeded()
        && says(&out, &skip)
        && !says(&out, "would be overwritten by")
        && empty().unwrap_or(false)
        // A rebase goes past one with a hard reset.
        && (subcommand != "rebase"
            || keep::aside_refused(None).or_else(keep::unseen_refused).is_none())
    {
        match git(&[subcommand, "--skip"]) {
            Ok(next) => {
                passed += 1;
                out = next;
            }
            Err(_) => break,
        }
    }
    (out, passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_it_started_is_read_from_what_status_says() {
        let on = "You are currently rebasing branch 'it's on 'top' on 'ab8fdec'.\n";
        assert_eq!(rebased_branch(on), Some("it's on 'top"));
        let editing =
            "You are currently editing a commit while rebasing branch 'o' on 'ab8fdec'.\n";
        assert_eq!(rebased_branch(editing), Some("o"));
        assert_eq!(rebased_branch("You are currently rebasing.\n"), None);
        let bisecting =
            "HEAD detached at bf56b75\nYou are currently bisecting, started from branch 'main'.\n";
        assert_eq!(bisected_from(bisecting), Some("main"));
        assert_eq!(bisected_from("You are currently bisecting.\n"), None);
    }

    #[test]
    fn what_is_still_to_pick_comes_after_the_one_that_stopped() {
        let list = "pick a8be0c9 One\npick b1 Two\nrevert c2 Three\n# a comment\n";
        assert_eq!(still_to_pick(list), ["b1", "c2"]);
        assert!(still_to_pick("").is_empty());
    }
}

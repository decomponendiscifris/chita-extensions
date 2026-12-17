//! The Git extension: built on the same API as every extension (`chita-ext-sdk`). It runs
//! the `git` on this Mac through Chita, in the folder being viewed, and shows what it says:
//! a repository as a place (the header with the branch and the state, the Changes and
//! Branches screens, the diff of what's selected in the Inspector), a column with each
//! item's state, a panel, and commands to commit, fetch, pull, push and keep `.gitignore`.

use chita_ext_sdk::{
    ColumnArgument, ColumnCell, CommandArgument, CommandResult, Context, ContextArgument,
    DiffSource, Panel, PanelArgument, PatchAction, Prompt, Screen, ScreenArgument, ToolOutput, tr,
    tr_with,
};

pub mod abort;
pub mod blame;
pub mod compare;
pub mod conflicts;
pub mod flow;
pub mod forge;
pub mod github;
pub mod history;
pub mod ignore;
pub mod inbox;
pub mod issues;
pub mod keep;
pub mod large;
pub mod lfs;
pub mod nfc;
pub mod patch;
pub mod patched;
mod patches;
pub mod pulls;
pub mod repo;
pub mod rewind;
pub mod rewrite;
pub mod said;
pub mod screens;
pub mod servers;
pub mod settings;
pub mod status;
pub mod templates;
pub mod work;
use flow::{CommitStyle, Conventions, FlowBranch, Kind, PullStyle};
use history::{Commit, Tag, Worktree};
use keep::{Intended, Staged, Writes};
use repo::Problem;
use said::Trouble;
use screens::{
    Branch, DISCARD_EVERYTHING, DISCARD_KEEP_SECONDS, DISCARD_PREFIX, InProgress, STAGED_ROW, Stash,
};
use status::{Mark, Status};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

chita_ext_sdk::extension! {
    strings = include_str!("../extension.json");
    command: run_command,
    cells: column_cells,
    panel: show_panel,
    context: describe_context,
    screen: show_screen,
    later: find_later,
    learn: learn_what,
}

/// Runs git in the viewed folder, its words as they are without the user's own settings for
/// them ([`settings::neutral`]).
fn git(args: &[&str]) -> Result<ToolOutput, String> {
    work::before(args);
    let args = &as_names(args);
    let args: &[&str] = &args.iter().map(|a| &**a).collect::<Vec<_>>();
    let mut out = chita_ext_sdk::run_tool("git", &settings::neutral(args))?;
    work::ran(&out.stderr);
    // All was done, and then the repository's post-checkout hook failed, whose status git ends
    // with; Git LFS's does where Git LFS isn't installed. When git fails it says why.
    if matches!(args.first(), Some(&("switch" | "restore" | "checkout")))
        && matches!(out.status, 1..=127)
        && !["error: ", "fatal: "]
            .iter()
            .any(|said| out.stderr.lines().any(|l| l.starts_with(said)))
    {
        out.status = 0;
    }
    Ok(out)
}

/// `args` with the files after `--` as names alone: one starting with a colon reads as a
/// pathspec's magic. What's meant as that (all of the repository, all but some) stays.
fn as_names<'a>(args: &[&'a str]) -> Vec<Cow<'a, str>> {
    let end = args.iter().position(|a| *a == "--").unwrap_or(args.len());
    let magic = |a: &str| a == ":/" || a.starts_with(":!./") || !a.starts_with(':');
    let named = args.iter().enumerate().map(|(at, arg)| match *arg {
        arg if at > end && !magic(arg) => Cow::Owned(format!("./{arg}")),
        arg => Cow::Borrowed(arg),
    });
    named.collect()
}

/// Git's output when it succeeded, or why not.
fn git_ok(args: &[&str]) -> Result<String, Trouble> {
    match git(args) {
        Ok(out) if out.succeeded() => Ok(out.stdout),
        Ok(out) => Err(failure(&out)),
        Err(reason) => Err(Trouble::plain(reason)),
    }
}

/// The folder's status, and its path below the repository's root ("" at the root), read
/// now (for commands); `None` when it isn't in a repository.
fn repository() -> Option<(Status, String)> {
    repo::snapshot(None, 0)
        .ok()
        .map(|s| (s.status.clone(), s.prefix.clone()))
}

/// The repository's root, from the viewed folder and its prefix below the root.
fn root_of(folder: &str, prefix: &str) -> String {
    let folder = folder.trim_end_matches('/');
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return folder.to_owned();
    }
    // As many folders up as the prefix has, when they're its (the disk may keep their
    // accents decomposed, where git composes them).
    let mut root = folder;
    for _ in prefix.split('/') {
        root = root.rsplit_once('/').map_or("", |(up, _)| up);
    }
    let below = folder[root.len()..].trim_start_matches('/');
    if nfc::nfc(below) == nfc::nfc(prefix) {
        root.to_owned()
    } else {
        folder.to_owned()
    }
}

/// A merge, rebase, cherry-pick, revert, patch series or bisect that stopped, when one did.
fn in_progress() -> Option<InProgress> {
    repo::in_progress()
}

/// Discarded changes older than a week go (done by commands, never while only looking).
/// The stashes left, newest first.
fn expire_discards() -> Vec<Stash> {
    let mut stashes = repo::stashes();
    // The clock, from git: the committer time it would stamp now.
    let now = git_ok(&["var", "GIT_COMMITTER_IDENT"])
        .ok()
        .and_then(|ident| {
            ident
                .split_whitespace()
                .rev()
                .nth(1)
                .and_then(|t| t.parse::<i64>().ok())
        })
        .unwrap_or(0);
    let expired: Vec<String> = stashes
        .iter()
        .filter(|s| s.is_discard() && now > 0 && now - s.time > DISCARD_KEEP_SECONDS)
        .map(|s| s.id.clone())
        .collect();
    if !expired.is_empty() {
        // Highest first: dropping one renumbers the ones after it.
        for id in expired.iter().rev() {
            let _ = git(&["stash", "drop", "-q", Stash::place(id).0]);
        }
        stashes = repo::stashes();
    }
    stashes
}

/// The stash a row stands for, by its place in the list, once it's checked that the same
/// stash is still there (the list renumbers as stashes go).
fn stash_at(id: &str) -> Result<String, String> {
    let (place, hash) = Stash::place(id);
    if hash.is_empty() {
        return Ok(place.to_owned());
    }
    match git_ok(&["rev-parse", "-q", "--verify", place]) {
        Ok(now) if now.trim() == hash => Ok(place.to_owned()),
        _ => Err(tr(
            "The stashes changed meanwhile: look at the list again and choose once more.",
        )),
    }
}

/// The files where the stash at `place` would put its own: anything for the untracked files
/// it took, and those git ignores for the others.
fn stashed_in_the_way(place: &str) -> Result<Vec<String>, Trouble> {
    let mut found = Writes::stashed(place)?.in_the_way()?;
    found.extend(Writes::files(untracked_in(place)?).in_the_way()?);
    found.sort();
    found.dedup();
    Ok(found)
}

/// The untracked files the stash at `place` took, from the root.
fn untracked_in(place: &str) -> Result<Vec<String>, Trouble> {
    let third = format!("{place}^3");
    if keep::commit(&third).is_none() {
        return Ok(Vec::new());
    }
    let args = ["ls-tree", "-r", "--full-tree", "--name-only", "-z", &third];
    Ok(keep::each(&all_of(&args)?))
}

/// The files git has here where the untracked files of the stash at `place` go: one where a
/// folder of theirs goes, or in a folder named as one of them.
fn tracked_in_the_way(place: &str) -> Result<Vec<String>, Trouble> {
    let untracked = &untracked_in(place)?;
    let prefix = repo::prefix()?;
    let asked: HashSet<&str> = untracked
        .iter()
        .flat_map(|n| std::iter::once(n.as_str()).chain(folders_of(n)))
        .collect();
    let here: Vec<String> = asked
        .iter()
        .filter_map(|n| below(n, &prefix).map(str::to_owned))
        .collect();
    let listed = |which: &str| -> Result<Vec<String>, Trouble> {
        let args = ["ls-files", "--full-name", which, "-z"];
        Ok(keep::each(&listed_in_chunks(&args, &here)?))
    };
    let mut there = listed("--cached")?;
    let deleted: HashSet<String> = listed("--deleted")?.into_iter().collect();
    there.retain(|n| !deleted.contains(n));
    Ok(keep::where_written(&there, untracked).0)
}

/// The names a row or section action applies to: every one of `targets` must be in the
/// viewed folder (actions run there); with no targets, the whole folder.
fn chosen(names: &[String], targets: &[String]) -> Result<Vec<String>, String> {
    if targets.is_empty() {
        Ok(vec![".".into()])
    } else if names.is_empty() || names.len() < targets.len() {
        Err(tr(
            "Some of those aren\u{2019}t in this folder. Open the folder they\u{2019}re in to act on them.",
        ))
    } else {
        Ok(names.to_vec())
    }
}

/// Whether the submodule at `name` has work in it that isn't committed there: files changed
/// or new (`git status`'s submodule field, `S.M.` or `S..U`); an error when git can't say.
fn submodule_has_work(name: &str) -> Result<bool, Trouble> {
    git_ok(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--ignore-submodules=none",
        "--untracked-files=normal",
        "--",
        name,
    ])
    .map(|listed| {
        listed.split('\0').any(|record| {
            record.split(' ').nth(2).is_some_and(|sub| {
                sub.starts_with('S') && sub[1..].chars().any(|c| c == 'M' || c == 'U')
            })
        })
    })
}

/// Whether `name`, in conflict, has no version on one side (`stage` 2 for the current, 3
/// for the incoming) in `ls-files -u -z` output, while it has entries there: that side
/// deleted it.
pub fn deleted_on_side(listed: &str, name: &str, stage: char) -> bool {
    let stages: Vec<char> = listed
        .split('\0')
        .filter_map(|entry| {
            let (info, path) = entry.split_once('\t')?;
            (path == name || path.strip_prefix(name).is_some_and(|r| r.starts_with('/')))
                .then(|| info.rsplit(' ').next()?.chars().next())?
        })
        .collect();
    !stages.is_empty() && !stages.contains(&stage)
}

/// Whether `name`, a file or a folder, has files in conflict in `ls-files -u -z` output.
fn in_conflict(listed: &str, name: &str) -> bool {
    listed
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .any(|(_, path)| {
            path.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// Names as `git stash push` takes them: Chita runs it with wildcards off but git's magic
/// on (its own runs from a subfolder need it), so a name starting with a colon would read
/// as magic; from `./` it's the file.
fn stash_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|n| {
            if n.starts_with(':') {
                format!("./{n}")
            } else {
                n.clone()
            }
        })
        .collect()
}

/// The newest stash's commit, if there is one.
fn newest_stash() -> Option<String> {
    git_ok(&["rev-parse", "-q", "--verify", "refs/stash"])
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
}

/// Whether the branch has no commit yet.
fn unborn() -> bool {
    !git(&["rev-parse", "-q", "--verify", "HEAD"]).is_ok_and(|out| out.succeeded())
}

/// What a command that made a commit (or would have run hooks) says when it succeeded:
/// `said`, and the hooks the repository has that Chita didn't run.
fn with_hooks_note(said: String, out: &ToolOutput) -> CommandResult {
    if out.hooks_not_run.is_empty() {
        return if said.is_empty() {
            CommandResult::nothing()
        } else {
            CommandResult::message(said)
        };
    }
    let hooks = said::listed(&out.hooks_not_run);
    let note = tr_with(
        "This repository\u{2019}s hooks didn\u{2019}t run ({hooks}): Allow Programs\u{2026}, in the folder\u{2019}s header, lets them run. Run them from Terminal if they check something.",
        &[("hooks", &hooks)],
    );
    CommandResult::message(if said.is_empty() {
        note
    } else {
        format!("{said}\n\n{note}")
    })
}

/// What a failed commit said (`failure` says what to do when signing it failed).
fn commit_failure(out: &ToolOutput) -> CommandResult {
    failure(out).into()
}

/// The selected items (or a screen's rows) as names relative to the viewed folder, for
/// git's arguments.
fn names(folder: Option<&str>, paths: &[String]) -> Vec<String> {
    let Some(folder) = folder else {
        return Vec::new();
    };
    let folder = folder.trim_end_matches('/');
    let composed = nfc::nfc(folder);
    paths
        .iter()
        .filter_map(|path| {
            // A row's path has the folder as git names it: composed, where the disk may not.
            let name = match path.strip_prefix(folder) {
                Some(rest) => rest.to_owned(),
                None => nfc::nfc(path).strip_prefix(&*composed)?.to_owned(),
            };
            name.strip_prefix('/')
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

/// What a git that didn't succeed said, made readable (`said`); a repository the server
/// can't find says which account git asked with, and how to use another.
fn failure(out: &ToolOutput) -> Trouble {
    let trouble = said::read(&out.stderr, &out.stdout, out.status);
    match trouble.kind.clone() {
        said::Kind::NotFound { url, ssh } => not_found(trouble, url.as_deref(), ssh),
        // What comes after resolving: committing a merge, going on with what stopped, and
        // nothing to commit after changes came back (a stash's).
        said::Kind::Conflicts { .. } => match in_progress() {
            Some(InProgress::Merge) => trouble,
            Some(_) => trouble.conflicts_then(&tr("Resolve them in **Changes**, then choose **Continue**.")),
            None => {
                let trouble = trouble.conflicts_then(&tr(
                    "Resolve them in **Changes** and mark them resolved: no commit is needed.",
                ));
                if trouble.details.contains("stash entry is kept") {
                    trouble.and(&tr("The stash is kept: drop it once you have what you need from it."))
                } else {
                    trouble
                }
            }
        },
        said::Kind::Stopped if index_lock_left() => trouble.and(&tr(
            "Git left `.git/index.lock` behind: delete it once no git is running, or every change after this fails.",
        )),
        said::Kind::Stopped | said::Kind::Other => trouble,
    }
}

/// Whether the repository's index is locked: a git stopped halfway leaves its lock file.
/// Only where Chita lets the extension look (from the repository's top folder).
fn index_lock_left() -> bool {
    let Ok(path) = git_ok(&["rev-parse", "--git-path", "index.lock"]) else {
        return false;
    };
    let path = path.trim();
    let (dir, leaf) = path.rsplit_once('/').unwrap_or((".", path));
    chita_ext_sdk::list_folder(dir).is_ok_and(|entries| entries.iter().any(|e| e.name == leaf))
}

/// The server has no repository there for the account git signed in with: which one that
/// is when git's settings say, and how to sign in as another. With gh signing in for git,
/// that's gh's active account (gh answers for no other).
fn not_found(trouble: Trouble, url: Option<&str>, ssh: bool) -> Trouble {
    if ssh {
        return trouble.and(&tr(
            "The SSH key git used may not have access to it, or it was moved or deleted.",
        ));
    }
    let url = url.unwrap_or_default();
    // The account Chita knows it signs in as, and the menu that changes it.
    if repo::github_https(url)
        && let Ok(accounts) = chita_ext_sdk::accounts()
        && let Some(current) = accounts.iter().find(|a| a.current)
    {
        return trouble
            .and(&tr_with(
                "Git signs in as **{account}** here, which may not have access to it. It may also have been moved or deleted.",
                &[("account", &said::escape(&current.login))],
            ))
            .and(&tr(
                "To use another account, choose it from the account menu in the header.",
            ));
    }
    // Only the settings naming gh are printed (git matches their values), so no helper's
    // own words are read.
    let gh = git_ok(&[
        "config",
        "--get-regexp",
        r"^credential\..*helper$",
        "gh auth git-credential",
    ])
    .is_ok_and(|found| !found.trim().is_empty());
    if gh {
        return trouble
            .and(&tr(
                "Git signs in with gh\u{2019}s active account, which may not have access to it. It may also have been moved or deleted.",
            ))
            .and(&tr("To use another account: `gh auth switch`"));
    }
    let settings =
        git_ok(&["config", "--get-regexp", r"^credential\..*username$"]).unwrap_or_default();
    let why = match said::user_in(url).or_else(|| said::account_for(url, &settings)) {
        Some(account) => tr_with(
            "Git signs in as **{account}**, which may not have access to it. It may also have been moved or deleted.",
            &[("account", &said::escape(&account))],
        ),
        None => tr(
            "The account git signs in with may not have access to it. It may also have been moved or deleted.",
        ),
    };
    trouble.and(&why).and(&tr_with(
        "To use another account for this repository:\n`git config credential.{site}.username <account>`",
        &[("site", &said::site(url))],
    ))
}

/// Runs git with `args` then the names (a few hundred a run); a message when it fails,
/// nothing when it succeeds.
fn act(args: &[&str], names: &[String]) -> CommandResult {
    match in_chunks(args, names) {
        Ok(()) => CommandResult::nothing(),
        Err(why) => why.into(),
    }
}

/// What the ids of a section's actions on every one of its files end in.
pub const ALL: &str = "-all";

/// Stages, unstages or marks resolved every file of a section of Changes with more than it
/// lists.
fn act_on_all(what: &str) -> CommandResult {
    let Some((status, prefix)) = repository() else {
        return CommandResult::message(tr("This folder isn\u{2019}t in a repository."));
    };
    let of = |wanted: &dyn Fn(&status::Change) -> bool| -> Vec<String> {
        status
            .changes
            .iter()
            .filter(|c| wanted(c))
            .filter_map(|c| c.path.strip_prefix(prefix.as_str()))
            .map(|name| name.trim_end_matches('/').to_owned())
            .collect()
    };
    let conflicts = of(&|c| c.kind == status::Kind::Unmerged);
    let args: &[&str] = match what {
        // Forced: a file changed since it was staged stays as it is all the same.
        "unstage-all" if unborn() => &["rm", "--cached", "-r", "-q", "-f"],
        "unstage-all" => &["restore", "--staged"],
        _ => &["add"],
    };
    let names = match what {
        "resolve-all" => conflicts,
        // The whole folder at once; with conflicts in it, all but them: staging one marks
        // it resolved.
        _ if conflicts.is_empty() => vec![".".to_owned()],
        "stage-all" => of(&|c| c.unstaged_code().is_some() || c.kind == status::Kind::Untracked),
        _ => {
            let mut staged = of(&|c| c.staged_code().is_some());
            staged.extend(renamed_from(&staged));
            staged
        }
    };
    act(args, &names)
}

/// Runs git with `args` (no names); a message when it fails, nothing when it succeeds.
fn plain(args: &[&str]) -> CommandResult {
    match git(args) {
        Ok(out) if out.succeeded() => came_back(&out).unwrap_or_else(CommandResult::nothing),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// A cherry-pick or a revert of `count` commits, past those whose changes are in already:
/// git stops at each, with nothing to resolve.
fn picked(command: &str, args: &[&str], count: usize) -> CommandResult {
    let out = match git(args) {
        Ok(out) => out,
        Err(reason) => return CommandResult::message(reason),
    };
    let (out, passed) = abort::past_the_empty(command, out);
    let none = passed == count
        // A single revert leaves nothing in progress.
        || (!out.succeeded()
            && [
                "nothing to commit",
                "nothing added to commit",
                "no changes added to commit",
            ]
            .iter()
            .any(|said| out.stdout.contains(said))
            && in_progress().is_none());
    if none {
        return CommandResult::alert(
            tr("Nothing to bring in"),
            tr("This branch already has those changes."),
        );
    }
    if out.succeeded() {
        came_back(&out).unwrap_or_else(CommandResult::nothing)
    } else {
        failure(&out).into()
    }
}

/// Has `switch` stop where a file git ignores is in the way, as it does for other untracked
/// files; without it, git writes over them.
const KEEP_IGNORED: &str = "--no-overwrite-ignore";

/// What a checkout said, and the commit left by it when it's on no branch.
pub struct Switched {
    pub out: ToolOutput,
    left: Option<String>,
}

/// `git switch` with `args`, the last of them where it goes, which writes over nothing that
/// isn't git's.
pub fn switched(args: &[&str]) -> Result<Switched, Trouble> {
    // Made with no branch checked out, commits stay on none.
    let alone = git_ok(&["rev-parse", "--symbolic-full-name", "HEAD"])
        .is_ok_and(|on| on.trim() == "HEAD")
        .then(|| keep::commit("HEAD"))
        .flatten();
    let out = switched_from(args)?;
    let left = alone.filter(|commit| {
        let on_none = ["rev-list", "-n", "1", commit, "--not", "--all", "--"];
        out.succeeded() && git_ok(&on_none).is_ok_and(|found| !found.trim().is_empty())
    });
    Ok(Switched { out, left })
}

/// The branch `name` of a server, whole, for one that isn't here: the only one, or among
/// several the one the user's settings say, else `origin`'s.
fn on_server(name: &str) -> Option<String> {
    let refs: Vec<String> = remote_names()
        .iter()
        .map(|server| format!("refs/remotes/{server}/{name}"))
        .collect();
    if refs.is_empty() {
        return None;
    }
    let mut args = vec!["for-each-ref", "--format=%(refname)"];
    args.extend(refs.iter().map(String::as_str));
    let listed = git_ok(&args).ok()?;
    let found: Vec<&str> = listed
        .lines()
        .filter(|line| refs.iter().any(|r| r == line))
        .collect();
    let preferred = repo::Config::read()
        .get("checkout.defaultremote")
        .unwrap_or("origin")
        .to_owned();
    let preferred = format!("refs/remotes/{preferred}/{name}");
    found
        .iter()
        .find(|r| **r == preferred)
        .or(found.first())
        .map(|r| (*r).to_owned())
}

/// Checks out the branch `name`, made from the server's when it's only there.
fn switched_to(name: &str) -> Result<Switched, Trouble> {
    match on_server(name).filter(|_| !exists(&format!("refs/heads/{name}"))) {
        Some(server) => switched(&["--track", "-c", name, &server]),
        None => switched(&["--end-of-options", name]),
    }
}

fn switched_from(args: &[&str]) -> Result<ToolOutput, Trouble> {
    let to = args.last().copied().unwrap_or("HEAD");
    // Alone it's a branch's, whatever else has its name; git makes one that's only on a
    // server.
    let to = if args.iter().any(|a| matches!(*a, "-c" | "--detach")) {
        to.to_owned()
    } else {
        let here = format!("refs/heads/{to}");
        if exists(&here) {
            here
        } else {
            on_server(to).unwrap_or(here)
        }
    };
    if let Some(refused) = keep::submodules_in_the_way(&to, false) {
        return Err(refused);
    }
    let sparse = keep::is_sparse();
    let refused = match if sparse {
        // It stops for nothing then.
        Writes::between("HEAD", &to)
    } else {
        Writes::from_the_index(&to)
    } {
        Ok(writes) if sparse => writes.refused(),
        Ok(writes) => writes.refused_beyond_git(),
        // With no commit yet, or none of that name: git says.
        Err(_) if unborn() || keep::commit(&to).is_none() => None,
        Err(why) => Some(why),
    };
    if let Some(refused) = refused {
        return Err(refused);
    }
    let out = git(&[&["switch", KEEP_IGNORED], args].concat())?;
    // Some settings count on some branches only.
    keep::another_command();
    // It stops for an ignored file that's the same there too: nothing of that one would go.
    if !out.succeeded() && out.stderr.contains("untracked working tree files") && !unborn() {
        let named = said::overwritten(&out.stderr);
        let (left, same) = Writes::between("HEAD", &to)?.compared()?;
        if left.is_empty() && !named.is_empty() && named.iter().all(|n| same.contains(n)) {
            return Ok(git(&[&["switch"], args].concat())?);
        }
    }
    Ok(out)
}

/// What's said once HEAD is elsewhere: commits made on no branch are left there.
fn commits_left(switched: &Switched) -> CommandResult {
    if let Some(commit) = &switched.left {
        return on_no_branch_any_more(commit);
    }
    // Git goes on where it can't write a file, and ends well.
    said::not_written(&switched.out.stderr, true)
        .map_or_else(CommandResult::nothing, CommandResult::from)
}

/// `commit`: the last of those left.
pub fn on_no_branch_any_more(commit: &str) -> CommandResult {
    CommandResult {
        markdown: true,
        ..CommandResult::alert(
            tr("The commits you left are on no branch"),
            // They were HEAD's alone.
            if keep::unrecorded_of(None) {
                tr_with(
                    "This repository keeps no record of them (`core.logAllRefUpdates`). To keep them, run `git branch name {commit}` in Terminal, with a name of your choice.",
                    &[("commit", commit.get(..12).unwrap_or(commit))],
                )
            } else {
                tr("Find them in **Lost Commits**, to make a branch of them.")
            },
        )
    }
}

/// [`switched`], and what to say.
pub fn switch(args: &[&str]) -> CommandResult {
    match switched(args) {
        Ok(done) if done.out.succeeded() => commits_left(&done),
        Ok(done) => failure(&done.out).into(),
        Err(why) => why.into(),
    }
}

/// `git merge` with `args`, then `name`, unless a file git ignores is where it would write.
pub fn merge(args: &[&str], name: &str) -> Result<ToolOutput, Trouble> {
    if let Some(refused) = keep::merge_refused(args, name) {
        return Err(refused);
    }
    safely(|| git(&[&["merge"], args, &["--end-of-options", name]].concat()))
}

/// A merge (`run`): git puts what isn't committed aside for one it then refuses, and where
/// it can't bring all of it back, that's done here.
fn safely(run: impl FnOnce() -> Result<ToolOutput, String>) -> Result<ToolOutput, Trouble> {
    let before = keep::Before::now();
    let out = run()?;
    if out.succeeded() {
        return Ok(out);
    }
    match before.back() {
        Some(note) => Err(failure(&out).and(&note)),
        None => Ok(out),
    }
}

/// Whether the stash at `place` has a file staged and changed again after: what was staged
/// of it is in the stash alone.
fn staged_then_edited(place: &str) -> bool {
    let (base, index) = (format!("{place}^1"), format!("{place}^2"));
    keep::set_of(&[&base, &index])
        .and_then(|staged| Ok(!staged.is_disjoint(&keep::set_of(&[&index, place])?)))
        .unwrap_or(false)
}

/// Takes back the stash at `place`, which then goes; one with a file staged and changed
/// again after, with what was staged staged, or it stays.
fn stash_pop(place: &str) -> CommandResult {
    if !staged_then_edited(place) {
        if let Some(refused) = index_refused() {
            return refused;
        }
        return plain(&["stash", "pop", place]);
    }
    if let Some(refused) = reset_refused() {
        return refused;
    }
    match git(&["stash", "pop", "--index", place]) {
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        Ok(out) if out.stderr.contains("without --index") => {
            match plain(&["stash", "apply", place]) {
                done if done == CommandResult::nothing() => CommandResult::message(tr(
                    "The stash is kept: drop it once you have what you need from it.",
                )),
                failed => failed,
            }
        }
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// The same, where the user has git do it for every stash (`stash.index`).
fn index_refused() -> Option<CommandResult> {
    (keep::setting("stash.index") == Some(true))
        .then(reset_refused)
        .flatten()
}

/// Why a stash can't come back with what was staged of it: git empties the index first, what's
/// staged now with it, and forgets a merge whose conflicts are resolved.
fn reset_refused() -> Option<CommandResult> {
    if let Some(stopped) = in_progress().filter(|w| *w != InProgress::Bisect) {
        return Some(CommandResult::message(stopped.in_the_way()));
    }
    match keep::names(&["--cached"]) {
        Ok(staged) if staged.is_empty() => None,
        Ok(staged) => Some(said::commit_or_stash(&staged).into()),
        Err(why) => Some(why.into()),
    }
}

/// A branch `name` made where the stash at `place` was, with its changes; the stash goes.
fn stash_branch(name: &str, place: &str) -> CommandResult {
    if let Some(refused) = reset_refused() {
        return refused;
    }
    let base = format!("{place}^1");
    let found = Writes::between("HEAD", &base).and_then(|writes| {
        let mut found = writes.in_the_way()?;
        found.extend(stashed_in_the_way(place)?);
        found.sort();
        found.dedup();
        Ok(found)
    });
    match found {
        Ok(files) if files.is_empty() => {}
        Ok(files) => return said::untracked_in_the_way(&files, "").into(),
        Err(why) => return why.into(),
    }
    match keep::submodules_in_the_way(&base, false) {
        Some(refused) => refused.into(),
        // As `stash branch` does, which stops halfway where a post-checkout hook fails.
        None => match switched(&["-c", name, &base]) {
            Ok(to) if to.out.succeeded() => match plain(&["stash", "pop", "--index", place]) {
                done if done == CommandResult::nothing() => commits_left(&to),
                failed => failed,
            },
            Ok(to) => failure(&to.out).into(),
            Err(why) => why.into(),
        },
    }
}

/// What's said with a commit, a tag or a stash, as git is given it: in one word with its
/// option, so that nothing the user writes (`-fix`, `--`) reads as an option of its own.
fn saying(message: &str) -> String {
    format!("--message={message}")
}

/// Runs git with `args` then the names; its output, or a message when there is none.
fn show(args: &[&str], names: &[String], nothing: String) -> CommandResult {
    let mut all: Vec<&str> = args.to_vec();
    all.push("--");
    all.extend(names.iter().map(String::as_str));
    match git(&all) {
        Ok(out) if out.succeeded() => {
            if out.stdout.trim().is_empty() {
                CommandResult::message(nothing)
            } else {
                CommandResult::output(out.stdout)
            }
        }
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Fetch, pull or push, with the repository's own remotes (the rules allow no URL): nothing
/// when it went well (the header shows what changed), what the server said to read, and
/// when it didn't work, why.
fn reach(args: &[&str]) -> CommandResult {
    if args.first() == Some(&"push")
        && let Some(stopped) = send_large_files(args)
    {
        return stopped;
    }
    reach_now(args)
}

/// [`reach`], large files sent already.
fn reach_now(args: &[&str]) -> CommandResult {
    match git(args) {
        Ok(out) if out.succeeded() => reach_said(&out),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Pull. What it brings is fetched first: git would write over files it ignores where a
/// commit has one of the same name, and says nothing.
/// `agreed`: to what the question said it leaves out.
fn pull(agreed: bool) -> CommandResult {
    const NOW: [&str; 2] = ["pull", "--no-stat"];
    let config = repo::Config::read();
    let branch = checked_out_now().unwrap_or_default();
    let own = |key: &str| config.get(&format!("branch.{branch}.{key}"));
    if own("merge").is_none() {
        // It follows nothing, which git says; or has no commit yet to compare with.
        return reach(&NOW);
    }
    let (said, found) = match fetched(&[]) {
        Ok(fetched) => fetched,
        Err(why) => return why.into(),
    };
    // What's followed may be kept nowhere here (a server's branch left out of what's
    // fetched, an address for a server): the fetch says what it found.
    let theirs = (found == "FETCH_HEAD")
        .then(|| keep::commit("@{upstream}"))
        .flatten()
        .or_else(|| keep::commit(&found));
    let Some(theirs) = theirs else {
        return reach(&NOW);
    };
    if is_ancestor(&theirs, "HEAD") {
        return reach_said(&said);
    }
    let mut now = NOW.to_vec();
    // Submodules whose commits can't be had stay where they are, and that's said.
    let mut left = None;
    if keep::takes_submodules_along() {
        match history::way_of_pull(&theirs) {
            history::Way::Clear => {}
            history::Way::Blocked(why) => return why.into(),
            history::Way::Unknown(why) => {
                now.push("--no-recurse-submodules");
                left = Some(why);
            }
        }
    }
    let ended = |out: &ToolOutput| match left {
        Some(why) if came_back(out).is_none() => CommandResult::from(why),
        _ => reach_said(out),
    };
    // The branch's own setting counts before the one for all.
    let style = PullStyle::parse(
        own("rebase")
            .or_else(|| config.get("pull.rebase"))
            .unwrap_or_default(),
        config.get("pull.ff").unwrap_or_default(),
    );
    if style == PullStyle::Merge {
        // As Conventions says it does. Told nothing, git refuses once the two have gone apart.
        now.push("--no-rebase");
    }
    if style != PullStyle::Rebase {
        return match keep::merge_refused(&[], &theirs) {
            Some(refused) => refused.into(),
            None => match safely(|| git(&now)) {
                Ok(out) if out.succeeded() => ended(&out),
                Ok(out) => failure(&out).into(),
                Err(why) => why.into(),
            },
        };
    }
    if !agreed {
        let asked = match taken_off(&branch, &theirs) {
            Ok(commits) if commits.is_empty() => merges_left_out(&theirs, tr("Pull")),
            Ok(commits) => Ok(Some(Prompt::confirm(
                tr("Leave Commits of Yours Out?"),
                format!(
                    "{}\n{}\n\n{}",
                    tr(
                        "These were on the server and were taken off it. Pull leaves them out here too:"
                    ),
                    said::list_plain(&commits),
                    tr("To keep them, make a branch here first."),
                ),
                tr("Pull"),
            ))),
            Err(why) => Err(why),
        };
        match asked {
            Ok(None) => {}
            Ok(Some(prompt)) => return CommandResult::prompt(prompt.destructive()),
            Err(why) => return why.into(),
        }
    }
    match rebasing(Writes::rebase(&theirs), || Ok(git(&now)?)) {
        Ok((out, done)) if done == CommandResult::nothing() => ended(&out),
        Ok((_, done)) => done,
        Err(why) => why.into(),
    }
}

/// The user's commits on `branch` that a rebasing pull to `theirs` would leave out: the branch
/// followed had them once, and git takes what was taken off it for gone (`--fork-point`).
/// Those brought in again some other way aren't among them.
fn taken_off(branch: &str, theirs: &str) -> Result<Vec<String>, Trouble> {
    let whole = format!("refs/heads/{branch}");
    let followed = all_of(&["for-each-ref", "--format=%(upstream)", &whole])?;
    let followed = followed.trim();
    if followed.is_empty() || !exists(followed) {
        return Ok(Vec::new());
    }
    let once = all_of(&["log", "-g", "-n", "1000", "--format=%H", followed, "--"])?;
    let own = format!("{theirs}...HEAD");
    let mut args = vec![
        "log",
        "--cherry-pick",
        "--right-only",
        "--no-merges",
        "--format=%H%x1f%h %s%x1f%ae%x1f%ce",
        &own,
    ];
    let all = all_of(&[&args[..], &["--"]].concat())?;
    if all.trim().is_empty() {
        return Ok(Vec::new());
    }
    args.push("--not");
    args.extend(once.lines());
    args.push("--");
    let stay = all_of(&args)?;
    let stay: HashSet<&str> = stay.lines().collect();
    let me = git_ok(&["config", "--get", "user.email"]).unwrap_or_default();
    let mine = |who: &str| me.trim().is_empty() || who.eq_ignore_ascii_case(me.trim());
    Ok(all
        .lines()
        .filter(|line| !stay.contains(line))
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\u{1f}').collect();
            let [_, said, author, committer] = parts.as_slice() else {
                return None;
            };
            (mine(author) || mine(committer)).then(|| (*said).to_owned())
        })
        .collect())
}

/// The most merges looked into: with more, the others are taken to have changes of their own.
const MERGES: usize = 50;

/// Asks before the commits `onto` hasn't are made again on it, when merges among them have
/// changes no other commit has: a rebase goes through the others alone. `None` when nothing
/// would go.
fn merges_left_out(onto: &str, action: String) -> Result<Option<Prompt>, Trouble> {
    let range = format!("{onto}..HEAD");
    let listed = all_of(&[
        "log",
        "--merges",
        "--format=%H%x1f%P%x1f%h %s",
        &range,
        "--",
    ])?;
    let mut found = Vec::new();
    for (at, line) in listed.lines().enumerate() {
        let parts: Vec<&str> = line.splitn(3, '\u{1f}').collect();
        let [hash, parents, said] = parts.as_slice() else {
            continue;
        };
        let parents: Vec<&str> = parents.split(' ').collect();
        // Made again by git alone, it comes out the same when nothing was changed in it.
        let same = at < MERGES
            && parents.len() == 2
            && match git(&[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                parents[0],
                parents[1],
            ]) {
                Ok(out) if out.status == 0 => {
                    keep::names(&[out.stdout.trim(), hash, "--"])?.is_empty()
                }
                _ => false,
            };
        if !same {
            found.push((*said).to_owned());
        }
    }
    Ok((!found.is_empty()).then(|| {
        Prompt::confirm(
            tr("Leave Out Changes Made in Merges?"),
            format!(
                "{}\n{}\n\n{}",
                tr("These merges have changes of their own (a conflict resolved, an edit), which a rebase leaves out:"),
                said::list_plain(&found),
                tr("Undo Last Change takes it back afterwards."),
            ),
            action,
        )
        .destructive()
    }))
}

/// A rebase (`run`), unless what it `writes` goes where something isn't git's. What isn't
/// committed is put aside by git meanwhile, when it's asked to or the user's settings say so,
/// and comes back unstaged: what was staged is staged again, now or when a rebase that
/// stopped ends. Git's output and what to tell the user, if anything; or why it didn't go
/// through.
fn rebasing(
    writes: Result<Writes, Trouble>,
    run: impl FnOnce() -> Result<ToolOutput, Trouble>,
) -> Result<(ToolOutput, CommandResult), Trouble> {
    // Git forgets a merge or a pick that's resolved and not committed, and goes on.
    if let Some(stopped) = in_progress().filter(|w| *w != InProgress::Bisect) {
        return Err(stopped.in_the_way().into());
    }
    let mut intended = Intended::aside()?;
    let along = || keep::takes_submodules_along().then(keep::left_in_submodules);
    if let Some(refused) = keep::refused(writes)
        .or_else(|| keep::aside_refused(Some(&intended)))
        .or_else(|| along().flatten())
    {
        return Err(refused);
    }
    let staged = Staged::now()?;
    if let Some(modules) = staged.as_ref().and_then(Staged::only_submodules) {
        return Err(said::commit_or_stash(modules));
    }
    let from = keep::commit("HEAD").unwrap_or_default();
    let stashed = newest_stash();
    let dropped = match &staged {
        Some(_) => keep::dropped(),
        None => HashSet::new(),
    };
    let failed = match run() {
        // Told to say little, git doesn't say that what was put aside didn't come back: it's
        // in a stash then.
        Ok(out) if out.succeeded() && newest_stash() != stashed => {
            let mut said = if unmerged() {
                changes_in_conflict(&out)
            } else {
                abort::left_in_the_stash(&out)
            };
            if staged.is_some()
                && let Some(message) = &mut said.message
            {
                message.push_str("\n\n");
                message.push_str(&keep::not_staged_any_more());
            }
            return Ok((out, said));
        }
        Ok(out) if out.succeeded() => {
            let done = staged
                .and_then(Staged::back)
                .map_or_else(CommandResult::nothing, CommandResult::message);
            return Ok((out, done));
        }
        Ok(out) => failure(&out),
        Err(why) => why,
    };
    if let Some(note) = keep::end_unstarted_rebase(&dropped) {
        // Back as it was, what was staged too.
        return Err(failed.and(&note.unwrap_or_default()));
    }
    if in_progress() == Some(InProgress::Rebase) {
        // Continue and Abort go by what's here now.
        intended.leave();
        Staged::until_it_ends(staged.as_ref(), &from);
        return Err(failed);
    }
    // A file git never takes for unchanged (its line endings, say) stops a rebase once the
    // rest is put aside, and has that stay in a stash.
    if let Some(made) = newest_stash().filter(|now| Some(now) != stashed.as_ref()) {
        let note = keep::back_from(&made, Some(&made), &dropped);
        return Err(failed.and(&note.unwrap_or_default()));
    }
    // It didn't start, or went back: what was put aside is back, unstaged.
    if let Some(staged) = staged.filter(|_| !unmerged()) {
        let _ = staged.back();
    }
    Err(failed)
}

/// The commits of the worktree at `path` (as git names it) that nothing else has: made with no
/// branch checked out there, where git keeps no trace of them once it's removed.
fn commits_only_in(path: &str) -> Result<Vec<String>, Trouble> {
    let listed = all_of(&["worktree", "list", "--porcelain"])?;
    let there = history::Worktree::parse(&listed)
        .into_iter()
        .find(|w| w.path == path && w.branch.is_empty());
    match there {
        // No commit yet, or a branch that keeps them.
        None => Ok(Vec::new()),
        // Gone already.
        Some(w) if keep::still_there(&w.head).is_none() => Ok(Vec::new()),
        Some(w) if w.head.bytes().all(|b| b == b'0') => Ok(Vec::new()),
        Some(w) => {
            let args = [
                "log",
                "--format=%h %s",
                &w.head,
                "--not",
                "--glob=refs/*",
                "--",
            ];
            Ok(all_of(&args)?.lines().map(str::to_owned).collect())
        }
    }
}

/// Whether changes are put aside in a worktree.
enum PutAside {
    No,
    Yes,
    /// In one at the same commit, with no branch checked out: which isn't known.
    Perhaps,
}

/// Whether a rebase or a merge that stopped in the worktree at `path` (as git names it) has
/// changes put aside, which go with the worktree.
fn put_aside_in(path: &str) -> Result<PutAside, Trouble> {
    if git_ok(&["rev-parse", "--show-toplevel"])?.trim_end_matches('\n') == path {
        return Ok(if has_put_aside(keep::Tree::now()?.own()) {
            PutAside::Yes
        } else {
            PutAside::No
        });
    }
    let worktrees = all_of(&["worktree", "list", "--porcelain"])?;
    let worktrees = history::Worktree::parse(&worktrees);
    let Some(there) = worktrees.into_iter().find(|w| w.path == path) else {
        return Ok(PutAside::No);
    };
    // Itself, with no branch checked out.
    let branch = |own: &str| {
        let on = git_ok(&["rev-parse", "--symbolic-full-name", &format!("{own}HEAD")]).ok()?;
        on.trim().strip_prefix("refs/heads/").map(str::to_owned)
    };
    // Those at the same commit, or at one that isn't there, when that's all there is to
    // tell them by.
    let kept = worktrees_kept()?;
    let may_be: Vec<&(String, String)> = kept
        .iter()
        .filter(|(own, head)| {
            head.is_empty()
                || *head == there.head && branch(own).unwrap_or_default() == there.branch
        })
        .collect();
    Ok(if !may_be.iter().any(|(own, _)| has_put_aside(own)) {
        PutAside::No
    } else if may_be.len() == 1 {
        PutAside::Yes
    } else {
        PutAside::Perhaps
    })
}

/// Where git keeps what's each worktree's own, for its files to be found by name
/// (`worktrees/one/`; nothing for the main one, from itself), and the commit it's at (nothing for one
/// git hasn't). Git names them after
/// the folder each was made in, in its own way, and keeps the name when that moves.
fn worktrees_kept() -> Result<Vec<(String, String)>, Trouble> {
    let mut found: Vec<(String, String)> = Vec::new();
    let own = keep::Tree::now()?.own().to_owned();
    found.extend(keep::commit("HEAD").map(|head| (own, head)));
    let mut args = vec![
        "log".to_owned(),
        "--no-walk".into(),
        "--format=%S %H".into(),
    ];
    loop {
        // One for each commit: the others at the same one are said next.
        let mut now: Vec<&str> = args.iter().map(String::as_str).collect();
        now.extend(["--exclude=refs/*", "--exclude=HEAD", "--all", "--"]);
        let before = found.len();
        let out = git(&now)?;
        // One at a commit that isn't there stops the list: without it, then.
        if !out.succeeded()
            && let Some(name) = out
                .stderr
                .lines()
                .find_map(|l| l.strip_prefix("fatal: bad object "))
            && let Some(own) = name.strip_suffix("HEAD")
            && found.iter().all(|(known, _)| known != own)
        {
            args.push(format!("--exclude={name}"));
            found.push((own.to_owned(), String::new()));
            continue;
        }
        if !out.succeeded() || out.truncated {
            return Err(failure(&out));
        }
        for line in out.stdout.lines() {
            if let Some((name, head)) = line.split_once(' ')
                && let Some(own) = name.strip_suffix("HEAD").filter(|own| !own.is_empty())
                && found.iter().all(|(known, _)| known != own)
            {
                args.push(format!("--exclude={name}"));
                found.push((own.to_owned(), head.to_owned()));
            }
        }
        if found.len() == before {
            return Ok(found);
        }
    }
}

/// Whether changes are put aside for what stopped in the worktree whose own files are in
/// `own` ([`worktrees_kept`]).
fn has_put_aside(own: &str) -> bool {
    const KEPT: [&str; 3] = [
        "MERGE_AUTOSTASH",
        "rebase-merge/autostash",
        "rebase-apply/autostash",
    ];
    KEPT.iter()
        .any(|name| keep::commit(&format!("{own}{name}")).is_some())
}

/// The branch checked out made again on `name`.
fn rebase_onto(name: &str) -> Result<(ToolOutput, CommandResult), Trouble> {
    rebasing(Writes::rebase(name), || {
        Ok(git(&["rebase", "--autostash", "--end-of-options", name])?)
    })
}

/// Moves the branch checked out to `to`, what isn't committed left as it is, staged or not;
/// git stops, and moves nothing, for a file that would change and has changes.
pub fn moved_to(to: &str) -> Result<CommandResult, Trouble> {
    let _intended = Intended::aside()?;
    if let Some(refused) = Writes::between("HEAD", to)?
        .every()
        .refused()
        .or_else(|| keep::submodules_in_the_way(to, false))
        .or_else(|| keep::left_in_submodules_at(to))
    {
        return Err(refused);
    }
    let staged = Staged::now()?;
    match git(&["reset", "-q", "--keep", to])? {
        out if out.succeeded() => Ok(staged
            .and_then(Staged::back)
            .map_or_else(CommandResult::nothing, CommandResult::message)),
        out => Err(failure(&out)),
    }
}

/// Fetches what `from` says (a server and what of it; nothing, what the branch follows):
/// git's words, and the commit found, for `rev-parse`. From that fetch's own answer:
/// `FETCH_HEAD` may be another fetch's by the time it's read.
pub fn fetched(from: &[&str]) -> Result<(ToolOutput, String), Trouble> {
    let whole = |out: ToolOutput| {
        if out.succeeded() {
            Ok(out)
        } else {
            Err(failure(&out))
        }
    };
    let mut args = vec!["fetch", "--porcelain"];
    if !from.is_empty() {
        args.push("--no-recurse-submodules");
    }
    args.extend(from);
    let out = git(&args)?;
    // Git before 2.41 doesn't know the option.
    if !out.succeeded() && out.stderr.contains("unknown option") {
        let out = whole(git(&[&["fetch"], from].concat())?)?;
        return Ok((out, "FETCH_HEAD".to_owned()));
    }
    let out = whole(out)?;
    // "* <old> <new> FETCH_HEAD", a mark first.
    let new = out.stdout.lines().find_map(|line| {
        let mut words = line.get(2..)?.split(' ').skip(1);
        let new = words.next()?;
        (words.next() == Some("FETCH_HEAD")).then(|| new.to_owned())
    });
    Ok((out, new.unwrap_or_else(|| "FETCH_HEAD".to_owned())))
}

/// What the server said to read after a fetch, pull or push that went well (a link to open
/// a pull request), and the hooks the repository has that Chita didn't run.
fn reach_said(out: &ToolOutput) -> CommandResult {
    if let Some(conflicts) = came_back(out) {
        return conflicts;
    }
    let server = said::server_notes(&out.stderr);
    if server.is_empty() {
        return with_hooks_note(String::new(), out);
    }
    let note = with_hooks_note(server, out);
    CommandResult {
        headline: Some(tr("The server says")),
        markdown: true,
        ..note
    }
}

/// What to say when a rebase, a pull or a merge went well, but the changes it had put aside
/// (`--autostash`, or the user's own setting) came back in conflict, or not at all: git ends
/// well all the same, and keeps them in the stash too. Its words for it change with its
/// version, so the index says.
fn came_back(out: &ToolOutput) -> Option<CommandResult> {
    let says = |what: &str| out.stderr.contains(what) || out.stdout.contains(what);
    // Git ends well, with that in its details, for changes it deleted with all that nothing
    // refers to (`git gc`, two weeks after it put them aside).
    if says("is not a stash-like commit") {
        return Some(
            CommandResult::alert(
                tr("The changes put aside aren\u{2019}t there any more"),
                tr("They were deleted while the repository was tidied up outside Chita, and couldn\u{2019}t be brought back."),
            )
            .with_details(out.stderr.trim().to_owned()),
        );
    }
    if !says("autostash") {
        None
    } else if unmerged() {
        Some(changes_in_conflict(out))
    } else if says("safe in the stash") {
        Some(abort::left_in_the_stash(out))
    } else {
        // Back, but unstaged: what was staged is in the stash git made for them.
        let made = out.stdout.lines().chain(out.stderr.lines());
        let stash = made
            .filter_map(|l| l.strip_prefix("Created autostash: "))
            .next();
        stash
            .and_then(keep::commit)
            .and_then(Staged::of)
            .and_then(Staged::back)
            .map(CommandResult::message)
    }
}

/// Whether files are in conflict, wherever in the repository, or that can't be told.
fn unmerged() -> bool {
    !git_ok(&["diff", "--name-only", "--diff-filter=U", "-z"]).is_ok_and(|listed| listed.is_empty())
}

fn changes_in_conflict(out: &ToolOutput) -> CommandResult {
    CommandResult {
        markdown: true,
        ..CommandResult::alert(
            tr("Your changes came back with conflicts"),
            format!(
                "{}\n\n{}",
                tr("Resolve them in **Changes** and mark them resolved: no commit is needed."),
                tr("The stash is kept: drop it once you have what you need from it."),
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

// MARK: Commands

/// The items a command applies to: a screen's rows when it came from one, else the
/// selection.
fn targets(argument: &CommandArgument) -> Vec<String> {
    if argument.rows.is_empty() {
        argument.selection.clone()
    } else {
        // A staged row of Changes stands for its file.
        argument
            .rows
            .iter()
            .map(|row| row.strip_prefix(STAGED_ROW).unwrap_or(row).to_owned())
            .collect()
    }
}

/// A name the user typed (a branch, a tag), as git may take it: never something that
/// reads as an option, nor what a ref name can't hold.
pub(crate) fn plain_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(tr("A name is needed."));
    }
    if name.starts_with('-')
        || name.contains("..")
        || name.contains(char::is_whitespace)
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.contains("@{")
    {
        return Err(tr_with(
            "\u{201C}{name}\u{201D} isn\u{2019}t a name git takes: no spaces, no leading dash, none of ~ ^ : ? * [ \\ or \u{201C}..\u{201D}.",
            &[("name", name)],
        ));
    }
    Ok(name)
}

pub fn run_command(argument: CommandArgument) -> CommandResult {
    keep::another_command();
    work::another_command();
    work::after(carry_out(argument))
}

fn carry_out(argument: CommandArgument) -> CommandResult {
    if let Some(result) = inbox::command(&argument) {
        repo::forget();
        return result;
    }
    if let Some(result) = issues::command(&argument) {
        if !issues::only_looks(&argument.command) {
            repo::forget();
        }
        return result;
    }
    if let Some(result) = pulls::command(&argument) {
        if !pulls::only_looks(&argument.command) {
            repo::forget();
        }
        return result;
    }
    // A command changes the repository: nothing read before is good after it. What the
    // Inspector asks for only looks.
    if !matches!(
        argument.command.as_str(),
        "diff" | "commit-show" | "file-version" | "branch-log" | "commit-check"
    ) {
        repo::forget();
    }
    let folder = argument.folder.as_deref();
    let targets = targets(&argument);
    let names = names(folder, &targets);
    // What's left empty is no answer, but where one may be left out.
    let optional = matches!(
        argument.command.as_str(),
        "stash-save" | "stash-selected" | "stash-staged" | "stash-keep-staged" | "worktree-lock"
    );
    let input = argument
        .input
        .as_deref()
        .map(str::trim)
        .filter(|t| optional || !t.is_empty());
    match argument.command.as_str() {
        // Every row of a section, also those Changes doesn't list ([`screens::CHANGES_FIRST`]).
        all @ ("stage-all" | "resolve-all" | "unstage-all") => act_on_all(all),
        "discard-all" => discard(&[], &[]),
        "stage" | "resolve" => match chosen(&names, &targets) {
            Ok(names) => act(&["add"], &names),
            Err(why) => CommandResult::message(why),
        },
        // A whole side of each file, then staged: resolved.
        side @ ("conflict-file-current" | "conflict-file-incoming") => match chosen(&names, &targets) {
            Ok(names) => {
                let current = side == "conflict-file-current";
                // A side that deleted the file has no version of it: kept, it goes.
                let mut args = vec!["ls-files", "-u", "-z", "--"];
                args.extend(names.iter().map(String::as_str));
                let listed = match git_ok(&args) {
                    Ok(listed) => listed,
                    Err(trouble) => return trouble.into(),
                };
                // Resolved meanwhile: git would write the staged version over what's there.
                if let Some(settled) = names.iter().find(|n| *n != "." && !in_conflict(&listed, n)) {
                    return CommandResult::message(tr_with(
                        "{file} isn\u{2019}t in conflict any more: nothing was changed.",
                        &[("file", settled)],
                    ));
                }
                let (gone, kept): (Vec<String>, Vec<String>) = names
                    .iter()
                    .cloned()
                    .partition(|name| deleted_on_side(&listed, name, if current { '2' } else { '3' }));
                if !gone.is_empty() {
                    let done = act(&["rm", "-q", "-r"], &gone);
                    if done != CommandResult::nothing() {
                        return done;
                    }
                }
                if kept.is_empty() {
                    return CommandResult::nothing();
                }
                let mut args = vec!["checkout", if current { "--ours" } else { "--theirs" }, "--"];
                args.extend(kept.iter().map(String::as_str));
                match git(&args) {
                    Ok(out) if out.succeeded() => act(&["add"], &kept),
                    Ok(out) => failure(&out).into(),
                    Err(reason) => CommandResult::message(reason),
                }
            }
            Err(why) => CommandResult::message(why),
        },
        "conflict-sides" => match (conflict_line(&argument.rows), conflict_text(&argument.item)) {
            (Some(line), Ok(text)) => match conflict_places(folder, &argument.item, &text).iter().flatten().find(|c| c.line == line) {
                Some(place) => CommandResult::posts("", conflicts::sides(place)),
                None => CommandResult::nothing(),
            },
            _ => CommandResult::nothing(),
        },
        "conflict-resolved" => match crate::names(folder, std::slice::from_ref(&argument.item)).as_slice() {
            [] => CommandResult::message(tr(
                "Some of those aren\u{2019}t in this folder. Open the folder they\u{2019}re in to act on them.",
            )),
            names => match act(&["add"], names) {
                done if done == CommandResult::nothing() => CommandResult::screen("changes"),
                failed => failed,
            },
        },
        command if conflicts::Choice::from_command(command).is_some() => settle_conflict(
            folder,
            &argument.item,
            &argument.rows,
            conflicts::Choice::from_command(command).unwrap_or(conflicts::Choice::Current),
        ),
        "unstage" => match chosen(&names, &targets) {
            // Before the first commit there's no HEAD to go back to: out of the index.
            Ok(names) if unborn() => act(&["rm", "--cached", "-r", "-q", "-f"], &names),
            // A staged rename goes whole: its old name's removal too.
            Ok(mut names) => {
                names.extend(renamed_from(&names));
                act(&["restore", "--staged"], &names)
            }
            Err(why) => CommandResult::message(why),
        },
        "discard" => discard(&names, &targets),
        // Every untracked file here, put away as Discard does (Undo Discard brings them back).
        "clean-untracked" => {
            let untracked = |more: &[&str]| -> Result<Vec<String>, Trouble> {
                let args = [&["ls-files", "-z", "--others", "--exclude-standard"][..], more, &["--", "."]];
                let listed = all_of(&args.concat())?;
                Ok(listed.split('\0').filter(|n| !n.is_empty()).map(str::to_owned).collect())
            };
            let found = match untracked(&[]) {
                Ok(found) => found,
                Err(trouble) => return trouble.into(),
            };
            if found.is_empty() {
                return CommandResult::message(tr("No untracked files here."));
            }
            if input != Some("yes") {
                return CommandResult::prompt(
                    Prompt::confirm(
                        tr("Remove Untracked Files?"),
                        tr_with(
                            "{files}: put away as Discard puts changes away, so Undo Discard brings them back for a week.",
                            &[("files", &files_said(&found))],
                        ),
                        tr("Remove"),
                    )
                    .destructive(),
                );
            }
            // A folder with nothing else in it goes by its name: thousands of files in one
            // are more names than git takes.
            match untracked(&["--directory", "--no-empty-directory"]) {
                // None is listed for a folder that took a tracked file's place.
                Ok(names) if names.is_empty() => discard_as(&discarded(&found), &found),
                Ok(names) => discard_as(&discarded(&found), &names),
                Err(trouble) => trouble.into(),
            }
        }
        // What .gitignore leaves out, deleted for good: build output and the like.
        "clean-ignored" => {
            let listed = match git_ok(&["clean", "-n", "-d", "-X", "--", "."]) {
                Ok(listed) => listed,
                Err(trouble) => return trouble.into(),
            };
            let found: Vec<String> = listed
                .lines()
                .filter_map(|l| l.strip_prefix("Would remove "))
                .map(str::to_owned)
                .collect();
            if found.is_empty() {
                return CommandResult::message(tr("No ignored files here."));
            }
            if input != Some("yes") {
                return CommandResult::prompt(
                    Prompt::confirm(
                        tr("Remove Ignored Files?"),
                        tr_with(
                            "{files}: what .gitignore leaves out. They\u{2019}re deleted, not put away.",
                            &[("files", &files_said(&found))],
                        ),
                        tr("Remove"),
                    )
                    .destructive(),
                );
            }
            plain(&["clean", "-f", "-d", "-X", "--", "."])
        }
        "undo-discard" => undo_discard(),
        "commit" => commit(input),
        // The commit box asks as the user types: what the convention says, or nothing.
        "commit-check" => match input.and_then(|text| commit_style().check(text)) {
            Some(problem) => CommandResult::message(problem),
            None => CommandResult::nothing(),
        },
        "identity-name" => identity("user.name", input, "commit"),
        "identity-email" => identity("user.email", input, "commit"),
        "amend" => amend(None, input),
        // The question's answer: for the commit it showed the message of.
        of if of.starts_with("amend:") => amend(Some(&of["amend:".len()..]), input),
        "commit-with" => commit_with(&argument.fields),
        "continue" | "abort" => match in_progress() {
            Some(what) if argument.command == "continue" => abort::go_on(what),
            Some(what) => abort::abort(what),
            None => CommandResult::message(tr("Nothing is in progress.")),
        },
        // What's resolved would leave a merge with nothing in it, and git says it's done.
        "stash-save" | "stash-selected" | "stash-staged" | "stash-keep-staged"
            if let Some(stopped) = in_progress().filter(|w| *w != InProgress::Bisect) =>
        {
            CommandResult::message(stopped.in_the_way())
        }
        "stash-save" => match input {
            None => CommandResult::prompt(
                Prompt::line(
                    tr("Stash"),
                    tr("Puts every change away, to bring back later."),
                    tr("Stash"),
                )
                .placeholder(tr("What it is (optional)"))
                .optional(),
            ),
            Some(message) => stash(&["-u", &saying(message)], &[".".to_owned()]),
        },
        // Part of the changes put away: the files chosen, what's staged alone, or all but
        // what's staged (which stays staged, to commit).
        kind @ ("stash-selected" | "stash-staged" | "stash-keep-staged") => {
            let (title, message) = match kind {
                "stash-selected" => (tr("Stash Selected"), tr("Puts the changes to the selected files away, to bring back later.")),
                "stash-staged" => (tr("Stash What\u{2019}s Staged"), tr("Puts what\u{2019}s staged away; the rest stays.")),
                _ => (tr("Stash All but What\u{2019}s Staged"), tr("Puts every change away but what\u{2019}s staged, which stays to commit.")),
            };
            let Some(note) = input else {
                return CommandResult::prompt(
                    Prompt::line(title, message, tr("Stash"))
                        .placeholder(tr("What it is (optional)"))
                        .optional(),
                );
            };
            match kind {
                "stash-selected" => match chosen(&names, &targets) {
                    Ok(names) if !targets.is_empty() => stash(&["-u", &saying(note)], &names),
                    Ok(_) => CommandResult::message(tr("Select the files to stash first.")),
                    Err(why) => CommandResult::message(why),
                },
                // Git takes everything staged, whatever folder it's told: never when
                // something staged is outside the one viewed, or can't be looked for.
                "stash-staged" => match repo::refs(folder, 0).map(|refs| repo::staged_outside(&refs.prefix)) {
                    Ok(Ok(outside)) if outside.is_empty() => stash_staged(note),
                    Ok(Ok(_)) => CommandResult::message(tr(
                        "Something staged is outside this folder, and git would stash it too. Open the repository\u{2019}s top folder, or unstage it first.",
                    )),
                    Ok(Err(why)) => why.into(),
                    Err(_) => CommandResult::message(tr("This folder isn\u{2019}t in a repository.")),
                },
                _ => {
                    let all = [".".to_owned()];
                    match put_away(note, &all) {
                        Ok(true) => CommandResult::nothing(),
                        Ok(false) => unchanged(&all),
                        Err(why) => why.into(),
                    }
                }
            }
        }
        "stash-branch" => {
            let Some(id) = targets.first() else {
                return CommandResult::message(tr("Choose a stash first."));
            };
            let place = match stash_at(id) {
                Ok(place) => place,
                Err(why) => return CommandResult::message(why),
            };
            match input {
                None => CommandResult::prompt(
                    Prompt::line(
                        tr("New Branch from Stash"),
                        tr("Made from the commit the stash was made on, checked out, with the stash\u{2019}s changes back in it; the stash goes."),
                        tr("Create"),
                    )
                    .placeholder("feature/name"),
                ),
                Some(name) => match plain_name(name) {
                    Ok(name) => stash_branch(name, &place),
                    Err(why) => CommandResult::message(why),
                },
            }
        }
        "stash-pop" | "stash-apply" | "stash-drop" => {
            let Some(id) = targets.first() else {
                return CommandResult::message(tr("Choose a stash first."));
            };
            let place = match stash_at(id) {
                Ok(place) => place,
                Err(why) => return CommandResult::message(why),
            };
            let verb = &argument.command["stash-".len()..];
            if verb == "drop" {
                return plain(&["stash", "drop", "-q", &place]);
            }
            // Checked before: git would bring back the rest first, then stop.
            match tracked_in_the_way(&place) {
                Ok(files) if files.is_empty() => {}
                Ok(files) => return said::in_the_way(tr("Files are in the way"), &files, "").into(),
                Err(why) => return why.into(),
            }
            match stashed_in_the_way(&place) {
                Ok(files) if files.is_empty() && verb == "pop" => stash_pop(&place),
                Ok(files) if files.is_empty() => {
                    index_refused().unwrap_or_else(|| plain(&["stash", verb, &place]))
                }
                Ok(files) => said::untracked_in_the_way(&files, "").into(),
                Err(why) => why.into(),
            }
        }
        // Names that came from git (a branch, a tag) follow `--end-of-options`: one called
        // `-D` or `--orphan` is a name, never an option.
        "checkout" => match targets.first().and_then(|id| id.split_once(':')) {
            Some(("remote", name)) => {
                let local = server_branch(name).map_or_else(|| name.to_owned(), |(_, b)| b);
                if exists(&format!("refs/heads/{local}")) {
                    switch(&["--end-of-options", &local])
                } else {
                    // Made from the one chosen: another server may have one of the same name.
                    switch(&["--track", "-c", &local, &format!("refs/remotes/{name}")])
                }
            }
            // Whole: a branch may have the same name.
            Some(("tag", name)) => switch(&["--detach", &format!("refs/tags/{name}")]),
            Some((_, name)) => switch(&["--end-of-options", name]),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "new-branch" => match input {
            None => CommandResult::prompt(
                Prompt::line(
                    tr("New Branch"),
                    tr("Made from the current commit, and checked out."),
                    tr("Create"),
                )
                .placeholder("feature/name"),
            ),
            Some(name) => match plain_name(name) {
                Ok(name) => plain(&["switch", "-c", name]),
                Err(why) => CommandResult::message(why),
            },
        },
        "branch-from" => match (targets.first().and_then(|id| id.split_once(':')), input) {
            (Some((_, from)), None) => CommandResult::prompt(
                Prompt::line(
                    tr("New Branch"),
                    tr_with("Made from {branch}, and checked out.", &[("branch", from)]),
                    tr("Create"),
                )
                .placeholder("feature/name"),
            ),
            // Its own branch: it doesn't follow the one it's made from.
            (Some((_, from)), Some(name)) => match plain_name(name) {
                Ok(name) => switch(&["--no-track", "-c", name, "--end-of-options", &branch_ref(from)]),
                Err(why) => CommandResult::message(why),
            },
            (None, _) => CommandResult::message(tr("Choose a branch first.")),
        },
        "rename-branch" => match (targets.first().and_then(|id| id.strip_prefix("local:")), input) {
            (Some(name), None) => {
                let mut prompt = Prompt::line(
                    tr("Rename Branch"),
                    tr("On this Mac; on the server it keeps its name."),
                    tr("Rename"),
                );
                prompt.initial = name.to_owned();
                CommandResult::prompt(prompt)
            }
            (Some(name), Some(new)) => match plain_name(new) {
                Ok(new) => plain(&["branch", "-m", "--end-of-options", name, new]),
                Err(why) => CommandResult::message(why),
            },
            (None, _) => CommandResult::message(tr("Choose a branch first.")),
        },
        "delete-remote-branch" => match targets
            .first()
            .and_then(|id| id.strip_prefix("remote:"))
            .and_then(server_branch)
        {
            Some((remote, name)) => reach(&["push", "--delete", &remote, &format!("refs/heads/{name}")]),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "delete-branch" => match targets.first().and_then(|id| id.strip_prefix("local:")) {
            // Typed to delete it with commits that are nowhere else.
            Some(name) if input == Some(name) => plain(&["branch", "-D", "--end-of-options", name]),
            Some(_) if input.is_some() => {
                CommandResult::message(tr("That isn\u{2019}t the branch\u{2019}s name: nothing was deleted."))
            }
            Some(name) => match git(&["branch", "-d", "--end-of-options", name]) {
                Ok(out) if out.succeeded() => CommandResult::nothing(),
                Ok(out) if out.stderr.contains("not fully merged") => {
                    let alone = !git_ok(&[
                        "rev-list",
                        "-n",
                        "1",
                        &format!("refs/heads/{name}"),
                        "--not",
                        &format!("--exclude={name}"),
                        "--branches",
                        "--remotes",
                        "--tags",
                    ])
                    .is_ok_and(|alone| alone.trim().is_empty());
                    CommandResult::prompt(
                        Prompt::line(
                            tr_with("{branch} has unmerged commits", &[("branch", name)]),
                            if alone {
                                tr("They\u{2019}re in no other branch: deleting it loses them. To delete it anyway, type its name.")
                            } else {
                                tr("They\u{2019}re in another branch or a tag too, so they stay. To delete it, type its name.")
                            },
                            tr("Delete"),
                        )
                        .placeholder(name),
                    )
                }
                Ok(out) => failure(&out).into(),
                Err(reason) => CommandResult::message(reason),
            },
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "merge" => match targets.first().and_then(|id| id.split_once(':')) {
            Some((_, name)) => {
                let name = branch_ref(name);
                match conflicts_ahead(input, &[("HEAD", &name, None)], tr("Merge with Conflicts?"), tr("Merge")) {
                    Some(asked) => asked,
                    None => match merge(&["--no-edit", "--no-stat"], &name) {
                        Ok(out) if out.succeeded() => came_back(&out).unwrap_or_else(CommandResult::nothing),
                        Ok(out) => failure(&out).into(),
                        Err(refused) => refused.into(),
                    },
                }
            }
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "merge-with" => match targets.first().and_then(|id| id.split_once(':')) {
            Some((_, name)) => merge_with(name, argument.fields.get("how").map(String::as_str)),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "diff" => diff(folder, argument.revision, &targets, side(&argument.rows)),
        "diff-whitespace" | "diff-context" => {
            let now = diff_options(folder, 0);
            let (key, value) = if argument.command == "diff-whitespace" {
                ("chita.diffWhitespace", if now.whitespace { "false" } else { "true" })
            } else {
                ("chita.diffContext", if now.context { "less" } else { "more" })
            };
            plain(&["config", "--local", key, value])
        }
        "open-compare" => match targets.first() {
            Some(target) => open_compare(folder, target, side(&argument.rows) == Side::Staged),
            None => CommandResult::message(tr("Choose a changed file first.")),
        },
        "open-merge" => match targets.first() {
            Some(target) => open_merge(folder, target),
            None => CommandResult::message(tr("Choose a conflicted file first.")),
        },
        // Part of a file, from the diff beside Changes. The patch keeps its last newline.
        "stage-patch" => apply_patch(argument.input.as_deref().filter(|p| !p.trim().is_empty()), true, false),
        "unstage-patch" => apply_patch(argument.input.as_deref().filter(|p| !p.trim().is_empty()), true, true),
        "discard-patch" => apply_patch(argument.input.as_deref().filter(|p| !p.trim().is_empty()), false, true),
        "commit-show" => match targets.first().map(|id| id.split('\u{1f}').next().unwrap_or(id)) {
            Some(hash) if hash.bytes().all(|b| b == b'0') => CommandResult::nothing(),
            Some(hash) => match git(&[
                &["show", "--stat", "--patch"][..],
                &diff_options(folder, argument.revision).flags(),
                &["--format=%h %s%n%an <%ae> \u{00B7} %cd%n%x1f%G?%x1f%GS%x1f%GK%n%n%b%x1e%N", hash],
            ]
            .concat())
            {
                Ok(out) if out.succeeded() => {
                    let parent = format!("{hash}^");
                    let text = with_note(&with_signature(&out.stdout));
                    let shown = CommandResult::diff(hash.chars().take(7).collect::<String>(), cut_note(text.clone(), out.truncated));
                    with_sources(shown, &text, Whole::Commit(&parent), Whole::Commit(hash), false)
                }
                Ok(out) => failure(&out).into(),
                Err(reason) => CommandResult::message(reason),
            },
            None => CommandResult::nothing(),
        },
        "checkout-commit" => match targets.first() {
            Some(hash) => switch(&["--detach", hash]),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "branch-here" => match (targets.first(), input) {
            (Some(_), None) => CommandResult::prompt(
                Prompt::line(tr("New Branch Here"), tr("Made from this commit, and checked out."), tr("Create"))
                    .placeholder("feature/name"),
            ),
            (Some(hash), Some(name)) => match plain_name(name) {
                Ok(name) => switch(&["-c", name, hash]),
                Err(why) => CommandResult::message(why),
            },
            (None, _) => CommandResult::message(tr("Choose a commit first.")),
        },
        // One or several, oldest first (as they were made); a merge's changes are those
        // its first parent didn't have.
        "cherry-pick" | "revert" => match in_order(&targets) {
            Ok(hashes) if hashes.is_empty() => CommandResult::message(tr("Choose a commit first.")),
            Ok(mut hashes) => {
                // Each commit's change brought onto what's checked out now (a revert's taken
                // back): what conflicts there, not what conflicts after the others.
                let parents: Vec<String> = hashes.iter().map(|h| parent_or_empty(h)).collect();
                let of_merges: HashSet<String> = hashes.iter().filter(|h| is_merge(h)).cloned().collect();
                let merges: Vec<(&str, &str, Option<&str>)> = hashes
                    .iter()
                    .zip(&parents)
                    .filter(|(h, _)| !of_merges.contains(*h))
                    .map(|(h, p)| {
                        if argument.command == "revert" {
                            ("HEAD", p.as_str(), Some(h.as_str()))
                        } else {
                            ("HEAD", h.as_str(), Some(p.as_str()))
                        }
                    })
                    .collect();
                let (title, action) = if argument.command == "revert" {
                    (tr("Revert with Conflicts?"), tr("Revert"))
                } else {
                    (tr("Cherry-Pick with Conflicts?"), tr("Cherry-Pick"))
                };
                if let Some(asked) = conflicts_ahead(input, &merges, title, action) {
                    return asked;
                }
                if argument.command == "revert" {
                    // Undone newest first, so each undoes what's on top.
                    hashes.reverse();
                }
                let writes = match Writes::commits(&hashes, argument.command == "revert") {
                    Ok(writes) => writes,
                    Err(why) => return why.into(),
                };
                let refused = keep::refused_for(writes.in_the_way()).or_else(|| {
                    in_progress()
                        .is_none_or(|w| w == InProgress::Bisect)
                        .then(|| keep::pick_refused(&hashes, &writes))
                        .flatten()
                });
                if let Some(refused) = refused {
                    return refused.into();
                }
                let mut args = vec![argument.command.as_str()];
                if argument.command == "revert" {
                    args.push("--no-edit");
                }
                if !of_merges.is_empty() {
                    args.extend(["-m", "1"]);
                }
                args.push("--end-of-options");
                args.extend(hashes.iter().map(String::as_str));
                picked(&argument.command, &args, hashes.len())
            }
            Err(trouble) => trouble.into(),
        },
        "combine-selected" => rewrite_several(&targets, true, argument.input.as_deref()),
        "tag-new" | "tag-here" => {
            let at = if argument.command == "tag-here" { targets.first().map(String::as_str) } else { None };
            new_tag(at, &argument.fields)
        }
        "tag-delete" => match targets.first().and_then(|id| id.strip_prefix("tag:")) {
            Some(name) => plain(&["tag", "-d", "--end-of-options", name]),
            None => CommandResult::message(tr("Choose a tag first.")),
        },
        "worktree-add" => match input.or_else(|| argument.fields.get("branch").map(String::as_str)) {
            None => CommandResult::prompt(
                Prompt::line(
                    tr("New Worktree"),
                    tr("A branch checked out in a folder of its own, next to this repository. A branch that doesn\u{2019}t exist is made."),
                    tr("Create"),
                )
                .field(chita_ext_sdk::Field::text("branch", tr("Branch"), "").placeholder("feature/name"))
                .field(
                    chita_ext_sdk::Field::text("place", tr("Folder"), "")
                        .placeholder(tr("<repository>-<branch> (optional)")),
                ),
            ),
            Some(branch) => {
                let branch = match plain_name(branch) {
                    Ok(branch) => branch,
                    Err(why) => return CommandResult::message(why),
                };
                // Next to the repository, which is next to the viewed folder only at its top.
                if repository().is_some_and(|(_, prefix)| !prefix.is_empty()) {
                    return CommandResult::message(tr(
                        "Open the repository\u{2019}s top folder to add a worktree: it goes next to it.",
                    ));
                }
                let folder = argument.folder.as_deref().unwrap_or("");
                let name = folder.trim_end_matches('/').rsplit('/').next().unwrap_or("repo");
                let leaf = branch.replace('/', "-");
                let place = argument.fields.get("place").map(|p| p.trim()).unwrap_or("");
                let path = if place.is_empty() {
                    format!("../{name}-{leaf}")
                } else if let Some(why) = folder_name_problem(place) {
                    return CommandResult::message(why);
                } else {
                    format!("../{place}")
                };
                // One only on a server: made from it, following it.
                let on_server = std::iter::once(push_remote())
                    .chain(remote_names())
                    .map(|remote| format!("{remote}/{branch}"))
                    .find(|remote| exists(&format!("refs/remotes/{remote}")));
                if exists(&format!("refs/heads/{branch}")) {
                    plain(&["worktree", "add", &path, branch])
                } else if let Some(remote) = on_server {
                    plain(&["worktree", "add", "--track", "-b", branch, &path, &remote])
                } else {
                    plain(&["worktree", "add", "-b", branch, &path])
                }
            }
        },
        what @ ("worktree-remove" | "worktree-lock" | "worktree-unlock" | "worktree-move") => {
            let Some(path) = targets.first() else {
                return CommandResult::message(tr("Choose a worktree first."));
            };
            // Git's paths are resolved (/private/tmp for /tmp, links followed): so is the top
            // folder it names, which the viewed folder is when it's the top.
            let top = git_ok(&["rev-parse", "--show-toplevel", "--show-prefix"]).ok().and_then(|out| {
                let mut lines = out.lines();
                let top = lines.next()?.to_owned();
                lines.next().unwrap_or("").is_empty().then_some(top)
            });
            let Some(relative) = worktree_relative(argument.folder.as_deref().unwrap_or(""), path, top.as_deref()) else {
                return CommandResult::message(tr(
                    "That worktree isn\u{2019}t next to this repository; change it from Terminal.",
                ));
            };
            match (what, input) {
                ("worktree-remove", _) => {
                    let put_aside = match put_aside_in(path) {
                        Ok(put_aside) => put_aside,
                        Err(why) => return why.into(),
                    };
                    let why = match put_aside {
                        PutAside::No => None,
                        PutAside::Yes => Some((
                            tr("Changes are put aside there"),
                            tr("A rebase or a merge stopped in that worktree, and git keeps the changes it put aside for it there alone. Open the worktree and choose **Continue** or **Abort** first."),
                        )),
                        PutAside::Perhaps => Some((
                            tr("Changes may be put aside there"),
                            tr("A rebase or a merge stopped in this worktree or in another at the same commit, and the changes git put aside for it go with the worktree. Choose **Continue** or **Abort** where it stopped first."),
                        )),
                    };
                    if let Some((headline, text)) = why {
                        return CommandResult {
                            markdown: true,
                            ..CommandResult::alert(headline, text)
                        };
                    }
                    if input != Some("yes") {
                        match commits_only_in(path) {
                            Ok(commits) if commits.is_empty() => {}
                            Ok(commits) => {
                                return CommandResult::prompt(
                                    Prompt::confirm(
                                        tr("Lose the Commits Made There?"),
                                        format!(
                                            "{}\n{}\n\n{}",
                                            tr("These are on no branch, and go with the worktree:"),
                                            said::list_plain(&commits),
                                            tr("To keep them, open the worktree and make a branch there first."),
                                        ),
                                        tr("Remove"),
                                    )
                                    .destructive(),
                                );
                            }
                            Err(why) => return why.into(),
                        }
                    }
                    plain(&["worktree", "remove", &relative])
                }
                ("worktree-unlock", _) => plain(&["worktree", "unlock", &relative]),
                ("worktree-lock", None) => CommandResult::prompt(
                    Prompt::line(
                        tr("Lock Worktree"),
                        tr("A locked worktree is kept even while its folder is away, on a disk that isn\u{2019}t connected, and can\u{2019}t be removed until unlocked."),
                        tr("Lock"),
                    )
                    .placeholder(tr("Why (optional)"))
                    .optional(),
                ),
                ("worktree-lock", Some(why)) if why.trim().is_empty() => plain(&["worktree", "lock", &relative]),
                ("worktree-lock", Some(why)) => {
                    plain(&["worktree", "lock", &format!("--reason={}", why.trim()), &relative])
                }
                (_, None) => CommandResult::prompt(
                    Prompt::line(
                        tr("Move Worktree"),
                        tr("Its folder gets this name, in the same place."),
                        tr("Move"),
                    )
                    .placeholder(relative.rsplit('/').next().unwrap_or(&relative)),
                ),
                (_, Some(name)) => {
                    let name = name.trim();
                    if let Some(why) = folder_name_problem(name) {
                        return CommandResult::message(why);
                    }
                    let to = match relative.rsplit_once('/') {
                        Some((parent, _)) => format!("{parent}/{name}"),
                        None => name.to_owned(),
                    };
                    plain(&["worktree", "move", &relative, &to])
                }
            }
        }
        "worktree-prune" => {
            if input != Some("yes") {
                let missing: Vec<String> = match all_of(&["worktree", "list", "--porcelain"]) {
                    Ok(listed) => history::Worktree::parse(&listed),
                    Err(why) => return why.into(),
                }
                .into_iter()
                .filter(|w| w.prunable)
                .map(|w| w.path)
                .collect();
                if !missing.is_empty() {
                    return CommandResult::prompt(
                        Prompt::confirm(
                            tr("Forget Missing Worktrees?"),
                            format!(
                                "{}\n{}\n\n{}",
                                tr("These folders aren\u{2019}t there any more:"),
                                said::list_plain(&missing),
                                tr("One that was only moved stops being a worktree. What\u{2019}s staged there, changes put aside for a rebase or a merge that stopped, commits on no branch and the commits in its submodules can\u{2019}t be brought back. Put it back first to keep them."),
                            ),
                            tr("Forget"),
                        )
                        .destructive(),
                    );
                }
            }
            plain(&["worktree", "prune"])
        }
        "submodule-add" => match input.map(str::trim) {
            None => CommandResult::prompt(
                Prompt::line(
                    tr("Add Submodule"),
                    tr("Another repository kept inside this one, at a commit of its own. The folder to put it in, from here; Chita asks for its address next."),
                    tr("Continue"),
                )
                .placeholder("lib/name"),
            ),
            Some(path) => match chita_ext_sdk::add_submodule(path.trim_end_matches('/')) {
                Ok(out) if out.succeeded() => CommandResult::nothing(),
                Ok(out) => failure(&out).into(),
                Err(reason) if reason == "cancelled" => CommandResult::nothing(),
                Err(reason) => CommandResult::message(reason),
            },
        },
        // Its folder goes; work not committed in it (changed or new files) is asked about first.
        "submodule-remove" => match names.first() {
            Some(name) => {
                // Git would stop for it once the folder is empty.
                match keep::names(&[]) {
                    Ok(edited) if edited.iter().any(|n| n == ".gitmodules") => {
                        return Trouble::titled(
                            tr("`.gitmodules` has changes that aren\u{2019}t staged"),
                            tr("Stage or discard them first: removing a submodule changes that file."),
                            "",
                        )
                        .into();
                    }
                    Ok(_) => {}
                    Err(why) => return why.into(),
                }
                let work = input != Some("yes")
                    && match submodule_has_work(name) {
                        Ok(work) => work,
                        Err(why) => return why.into(),
                    };
                let here_alone = match input {
                    Some("yes") => Vec::new(),
                    _ => history::not_pushed(name),
                };
                if !here_alone.is_empty() {
                    let mut text = vec![format!(
                        "{}\n{}",
                        tr_with(
                            "These commits in \u{201C}{name}\u{201D} aren\u{2019}t on its server:",
                            &[("name", name)],
                        ),
                        said::list_plain(&here_alone),
                    )];
                    if work {
                        text.push(tr("It also has changes that aren\u{2019}t committed. They\u{2019}re deleted with its folder."));
                    }
                    text.push(tr("To keep them, open the submodule and push them first."));
                    return CommandResult::prompt(
                        Prompt::confirm(
                            tr("Remove Submodule with Unpushed Commits?"),
                            text.join("\n\n"),
                            tr("Remove"),
                        )
                        .destructive(),
                    );
                }
                if !work && input != Some("yes") {
                    return CommandResult::prompt(
                        Prompt::confirm(
                            tr("Remove Submodule?"),
                            tr_with(
                                "The folder \u{201C}{name}\u{201D} is deleted with everything in it, also files git ignores or doesn\u{2019}t list.",
                                &[("name", name)],
                            ),
                            tr("Remove"),
                        )
                        .destructive(),
                    );
                }
                if work {
                    return CommandResult::prompt(
                        Prompt::confirm(
                            tr("Remove Submodule with Uncommitted Changes?"),
                            tr_with(
                                "\u{201C}{name}\u{201D} has changes that aren\u{2019}t committed in it. They\u{2019}re deleted with its folder.",
                                &[("name", name)],
                            ),
                            tr("Remove"),
                        )
                        .destructive(),
                    );
                }
                match git(&["submodule", "deinit", "-f", "--", name]) {
                    Ok(out) if out.succeeded() => {
                        let done = plain(&["rm", "-q", "-f", "--", name]);
                        // `.gitmodules` goes with the last one.
                        if done == CommandResult::nothing() {
                            work::meant();
                        }
                        done
                    }
                    Ok(out) => failure(&out).into(),
                    Err(reason) => CommandResult::message(reason),
                }
            }
            None => CommandResult::message(tr("Choose a submodule first.")),
        },
        "submodule-sync" => plain(&["submodule", "sync", "--recursive"]),
        "fetch-unshallow" => reach(&["fetch", "--unshallow"]),
        "branch-log" => match targets.first().and_then(|id| id.split_once(':')) {
            Some((_, name)) => {
                match git_ok(&["log", "--format=%h  %cs  %s  (%an)", "-n", "40", "--end-of-options", &branch_ref(name), "--"]) {
                    Ok(text) if text.trim().is_empty() => CommandResult::message(tr("No commits.")),
                    Ok(text) => CommandResult {
                        output: Some(text),
                        title: Some(name.to_owned()),
                        ..Default::default()
                    },
                    Err(reason) => reason.into(),
                }
            }
            None => CommandResult::nothing(),
        },
        "changes" => {
            // Everything since the last commit, staged or not; before the first commit,
            // what's staged.
            let flags = diff_options(folder, 0).diff_flags();
            let since = if unborn() { "--cached" } else { "HEAD" };
            show(
                &[&["diff"][..], &flags, &[since]].concat(),
                &names,
                tr("No changes."),
            )
        }
        "history" => show(&["log", "--oneline", "-n", "50"], &names, tr("No commits yet.")),
        // Every server the repository names, and their branches deleted there gone here too.
        "fetch" => reach(&["fetch", "--all", "--prune"]),
        // Chita's own, every so often: what it fetched shows in the header, nothing else.
        "fetch-quietly" => {
            // Nothing here reads FETCH_HEAD after it, and a pull the user runs meanwhile does.
            let _ = git(&["fetch", "--all", "--prune", "--quiet", "--no-write-fetch-head"]);
            CommandResult::nothing()
        }
        every if every.starts_with("fetch-every-") => {
            let minutes = &every["fetch-every-".len()..];
            if !FETCH_EVERY.contains(&minutes.parse().unwrap_or(u32::MAX)) {
                return CommandResult::message(tr("That isn\u{2019}t one of the choices."));
            }
            match git_ok(&["config", "--local", "chita.fetchEvery", minutes]) {
                Ok(_) => CommandResult::nothing(),
                Err(reason) => reason.into(),
            }
        }
        // Without the summary of what changed, which nobody reads here: with many files it
        // took as long as the pull itself.
        "pull" => pull(input == Some("yes")),
        "push" => push(),
        // Only over what was last fetched (someone else's push since stops it), and only when
        // that was brought in here first.
        "force-push" => reach(&["push", "--force-with-lease", "--force-if-includes"]),
        "push-to" => push_to(&argument),
        "push-tags" => reach(&["push", &push_remote(), "--tags"]),
        "lfs-pull" => download_large_files(None),
        "lfs-pull-selected" => {
            let Some((_, prefix)) = repository() else {
                return CommandResult::message(tr("This folder isn\u{2019}t in a repository."));
            };
            if names.is_empty() {
                return CommandResult::message(tr("Select a file first."));
            }
            let from_root: Vec<String> = names.iter().map(|n| format!("{prefix}{n}")).collect();
            match lfs::include(&from_root) {
                Ok(include) => download_large_files(Some(&include)),
                Err(name) => CommandResult::message(tr_with(
                    "Git LFS can\u{2019}t download {name} alone: its name has a comma or a wildcard. Download all the large files instead.",
                    &[("name", &name)],
                )),
            }
        }
        "lfs-help" => {
            let state = repo::snapshot(None, 0)
                .map(|r| large::trouble(&r))
                .unwrap_or_default();
            CommandResult {
                markdown: true,
                ..CommandResult::message(state.help())
            }
        }
        "lfs-track" => keep_with_lfs(&names),
        // Locked on the server for the user, or unlocked: one file at a time, as Git LFS
        // takes them.
        what @ ("lfs-lock" | "lfs-unlock") => {
            if names.is_empty() {
                // Git LFS takes them from the folder it's in.
                return CommandResult::message(if targets.is_empty() {
                    tr("Select a file first.")
                } else {
                    tr("Open the repository\u{2019}s top folder first")
                });
            }
            let sub = if what == "lfs-lock" { "lock" } else { "unlock" };
            for name in &names {
                match git(&["lfs", sub, name]) {
                    Ok(out) if out.succeeded() => {}
                    Ok(out) => return failure(&out).into(),
                    Err(reason) => return CommandResult::message(reason),
                }
            }
            CommandResult::nothing()
        }
        "rebase" => match targets.first().and_then(|id| id.split_once(':')) {
            // Changes not committed are put aside meanwhile; the branch's changes all at
            // once onto the other say what conflicts on the way.
            Some((_, name)) => {
                let name = branch_ref(name);
                let asked = if input == Some("yes") {
                    None
                } else {
                    match merges_left_out(&name, tr("Rebase")) {
                        Ok(asked) => asked.map(CommandResult::prompt),
                        Err(why) => return why.into(),
                    }
                };
                let conflicts = || conflicts_ahead(input, &[(&name, "HEAD", None)], tr("Rebase with Conflicts?"), tr("Rebase"));
                match asked.or_else(conflicts) {
                    Some(asked) => asked,
                    None => match rebase_onto(&name) {
                        Ok((_, done)) => done,
                        Err(why) => why.into(),
                    },
                }
            }
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        // The file's versions, on their screen (the selection stays the file).
        "file-history" => {
            if names.is_empty() {
                return CommandResult::message(tr("Select a file first."));
            }
            CommandResult::screen("file")
        }
        "clone" => match clone_options(&argument) {
            None => clone_question(),
            Some(Err(why)) => CommandResult::message(why),
            // The clone shows up in the folder: no message, which would keep the form open.
            Some(Ok(choices)) => match chita_ext_sdk::clone_repository_as(&choices) {
                Ok(out) if out.succeeded() => CommandResult::nothing(),
                Ok(out) => failure(&out).into(),
                Err(reason) if reason == "cancelled" => CommandResult::nothing(),
                Err(reason) => CommandResult::message(reason),
            },
        },
        "init" => {
            if repository().is_some() {
                return CommandResult::message(tr("This folder is in a repository already."));
            }
            match git(&["init", "-q", "-b", "main"]) {
                Ok(out) if out.succeeded() => CommandResult::message(tr("Repository created, on the branch main.")),
                Ok(out) => failure(&out).into(),
                Err(reason) => CommandResult::message(reason),
            }
        }
        "submodule-update" => {
            if input != Some("yes")
                && let Some(name) = match history::on_no_branch(None, &names) {
                    Ok(found) => found,
                    Err(why) => return why.into(),
                }
            {
                return CommandResult::prompt(
                    Prompt::confirm(
                        tr_with("Leave the Commits in {name}?", &[("name", &name)]),
                        tr("It\u{2019}s at a commit no branch points to. Unless a branch holds it already, make one there first: Update goes back to the commit recorded here."),
                        tr("Update"),
                    )
                    .destructive(),
                );
            }
            if let Some(refused) = history::in_the_way_of_update(None, &names) {
                return refused.into();
            }
            let mut args = vec!["submodule", "update", "--init", "--recursive"];
            let names = match history::with_addresses(names) {
                Ok(names) => names,
                Err(why) => return why.into(),
            };
            if !names.is_empty() {
                args.push("--");
                args.extend(names.iter().map(String::as_str));
            }
            match git(&args) {
                // It goes past files it can't write, and says it went well.
                Ok(out) if out.succeeded() => said::not_written(&out.stderr, true)
                    .map_or_else(CommandResult::nothing, CommandResult::from),
                Ok(out) => failure(&out).into(),
                Err(reason) => CommandResult::message(reason),
            }
        }
        "track-moves" => {
            track_moves(folder, &argument.moves);
            CommandResult::nothing()
        }
        "flow-setup" => flow_setup(),
        "flow-start-feature" | "flow-start-release" | "flow-start-hotfix" => {
            let kind = match argument.command.as_str() {
                "flow-start-feature" => Kind::Feature,
                "flow-start-release" => Kind::Release,
                _ => Kind::Hotfix,
            };
            match input {
                None => CommandResult::prompt(
                    Prompt::line(
                        match kind {
                            Kind::Feature => tr("Start a feature"),
                            Kind::Release => tr("Start a release"),
                            Kind::Hotfix => tr("Start a hotfix"),
                        },
                        tr_with(
                            "A branch from {branch}, checked out.",
                            &[("branch", kind.base(&conventions()))],
                        ),
                        tr("Start"),
                    )
                    .placeholder(match kind {
                        Kind::Feature => tr("name"),
                        Kind::Release | Kind::Hotfix => "1.2.0".to_owned(),
                    }),
                ),
                Some(name) => match plain_name(name) {
                    Ok(name) => flow_start(kind, name),
                    Err(why) => CommandResult::message(why),
                },
            }
        }
        "flow-finish" => match targets.first().and_then(|id| id.strip_prefix("local:")) {
            Some(name) => flow_finish(name),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        // The title's menu: the branch you're on.
        "flow-finish-current" => match current_branch() {
            Some(name) => flow_finish(&name),
            None => CommandResult::message(tr("Not on a branch.")),
        },
        "flow-publish-current" => match current_branch() {
            Some(name) => reach(&["push", "-u", &push_remote(), &name]),
            None => CommandResult::message(tr("Not on a branch.")),
        },
        account if account.starts_with("use-account:") => {
            match chita_ext_sdk::use_account(&account["use-account:".len()..]) {
                Ok(()) => CommandResult::nothing(),
                Err(reason) => CommandResult::alert(
                    tr("Couldn\u{2019}t change the account"),
                    said::escape(&reason),
                ),
            }
        }
        update if update.starts_with("update-from:") => {
            update_from(&update["update-from:".len()..], input == Some("yes"))
        }
        "flow-publish" => match targets.first().and_then(|id| id.strip_prefix("local:")) {
            Some(name) => reach(&["push", "-u", &push_remote(), name]),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "flow-pull-merge" | "flow-pull-rebase" | "flow-pull-ff" => {
            let (rebase, ff) = match argument.command.as_str() {
                "flow-pull-rebase" => ("true", ""),
                "flow-pull-ff" => ("false", "only"),
                _ => ("false", ""),
            };
            let set = |key: &str, value: &str| -> Result<(), Trouble> {
                if value.is_empty() {
                    // Unsetting a key that isn't there is fine too.
                    let _ = git(&["config", "--local", "--unset", key]);
                    Ok(())
                } else {
                    git_ok(&["config", "--local", key, value]).map(|_| ())
                }
            };
            match set("pull.rebase", rebase).and_then(|()| set("pull.ff", ff)) {
                Ok(()) => CommandResult::nothing(),
                Err(reason) => reason.into(),
            }
        }
        "file-version" => match targets.first().and_then(|id| Version::of(id)) {
            Some(v) => match version_bytes(&v) {
                Ok((bytes, cut)) => {
                    let title = tr_with("{file} at {commit}", &[("file", &v.name), ("commit", &v.short())]);
                    if is_picture(&v.name) && !cut {
                        return CommandResult {
                            title: Some(title.clone()),
                            ..Default::default()
                        }
                        .with_picture(chita_ext_sdk::Picture::new(title, &bytes));
                    }
                    if bytes.contains(&0) {
                        return CommandResult::message(tr_with(
                            "{file} at {commit}: a binary file of {count} bytes. Save a Copy of This Version to open it.",
                            &[("file", &v.name), ("commit", &v.short()), ("count", &bytes.len().to_string())],
                        ));
                    }
                    CommandResult {
                        output: Some(cut_note(String::from_utf8_lossy(&bytes).into_owned(), cut)),
                        title: Some(title),
                        ..Default::default()
                    }
                }
                Err(reason) => reason.into(),
            },
            None => CommandResult::nothing(),
        },
        "file-restore" => match targets.first().and_then(|id| Version::of(id)) {
            Some(v) => {
                // What's there now is kept first, as Discard keeps things; if it can't be
                // kept, nothing is restored over it.
                let keep = format!("{DISCARD_PREFIX}{} before restoring {}", v.name, v.short());
                if let Some(refused) = keep::in_another_repository(&with_prefix(&v.name)) {
                    return refused.into();
                }
                // Undo Discard couldn't tell then what the restore left.
                match another_kind_at(&v.name) {
                    Ok(None) => {}
                    Ok(Some(there)) => return said::in_the_way(tr("Files are in the way"), &[there], "").into(),
                    Err(why) => return why.into(),
                }
                // Another name at that commit: its contents, written under today's.
                let renamed = match v.renamed().then(|| version_file(&v)) {
                    Some(Ok((_, true))) => {
                        return CommandResult::message(tr("That version is too large to restore from here."));
                    }
                    Some(Ok((bytes, false))) => Some(bytes),
                    Some(Err(why)) => return why.into(),
                    None => None,
                };
                let now = chita_ext_sdk::read_file(&v.name).ok();
                let kept = put_away_restoring(&keep, &v);
                let (put_away, refused) = match kept {
                    Ok(true) => (true, None),
                    Ok(false) => (false, keep::unkept(&v.name)),
                    Err(why) => (false, Some(why)),
                };
                if let Some(why) = refused {
                    return why
                        .and(&tr("Nothing was restored: what\u{2019}s there now couldn\u{2019}t be kept first."))
                        .into();
                }
                let done = if let Some(bytes) = renamed {
                    chita_ext_sdk::write_file(&v.name, &bytes).map_err(Trouble::plain)
                } else {
                    match git(&["restore", &format!("--source={}", v.hash), "--", &v.name]) {
                        Ok(out) if out.succeeded() => Ok(()),
                        Ok(out) => Err(failure(&out)),
                        Err(reason) => Err(Trouble::plain(reason)),
                    }
                };
                let Err(why) = done else {
                    return CommandResult::nothing();
                };
                // Git took the file away before it found it couldn't write the other one.
                if let Some(bytes) = now
                    && !chita_ext_sdk::read_file(&v.name).is_ok_and(|there| there == bytes)
                {
                    // As git has it first: written over, it stays executable.
                    let _ = git(&["restore", "--", &v.name]);
                    let _ = chita_ext_sdk::write_file(&v.name, &bytes);
                }
                if put_away {
                    // What was staged of it is only there.
                    why.and(&tr("What you hadn\u{2019}t committed is in a stash. Take it back from **Stashes**, in **Changes**."))
                        .into()
                } else {
                    why.into()
                }
            }
            None => CommandResult::message(tr("Choose a version first.")),
        },
        "file-restore-copy" => match targets.first().and_then(|id| Version::of(id)) {
            Some(v) => match version_file(&v) {
                Ok((_, true)) => CommandResult::message(tr("That version is too large to copy from here.")),
                Ok((bytes, false)) => {
                    let (stem, ext) = match v.name.rsplit_once('.') {
                        Some((s, e)) if !s.is_empty() && !s.ends_with('/') => (s.to_owned(), format!(".{e}")),
                        _ => (v.name.clone(), String::new()),
                    };
                    let copy = match free_name(&bytes, |n| match n {
                        1 => format!("{stem} ({}){ext}", v.short()),
                        n => format!("{stem} ({}) {n}{ext}", v.short()),
                    }) {
                        Ok(copy) => copy,
                        Err(reason) => return CommandResult::message(reason),
                    };
                    match chita_ext_sdk::write_file(&copy, &bytes) {
                        Ok(()) => CommandResult::message(tr_with("Saved as {file}.", &[("file", &copy)])),
                        Err(reason) => CommandResult::message(reason),
                    }
                }
                Err(reason) => reason.into(),
            },
            None => CommandResult::message(tr("Choose a version first.")),
        },
        "flow-style-plain" | "flow-style-imperative" | "flow-style-conventional" => {
            let style = &argument.command["flow-style-".len()..];
            match git_ok(&["config", "--local", "chita.commits", style]) {
                Ok(_) => CommandResult::nothing(),
                Err(reason) => reason.into(),
            }
        }
        "ignore" => ignore(&names, &targets, ".gitignore"),
        // The repository's own list, in its `.git` at the top: from there only (in a
        // subfolder, or a linked worktree, it's out of the folder's reach).
        "ignore-local" => match repository() {
            Some((_, prefix)) if prefix.is_empty() => match chita_ext_sdk::list_folder(".git") {
                Ok(_) => ignore(&names, &targets, ".git/info/exclude"),
                Err(_) => CommandResult::message(tr("This is a linked worktree: ignore on this Mac only from the repository\u{2019}s main folder.")),
            },
            Some(_) => CommandResult::message(tr("Open the repository\u{2019}s top folder to ignore on this Mac only.")),
            None => CommandResult::message(tr("This folder isn\u{2019}t in a repository.")),
        },
        "ignore-ext" => {
            let lines: Vec<String> = names
                .iter()
                .filter_map(|n| ignore::pattern_for_kind(n))
                .collect();
            if lines.is_empty() {
                return CommandResult::message(tr("The selected items have no extension to ignore."));
            }
            add_ignore_lines(".gitignore", &lines)
        }
        "untrack" => {
            match in_chunks(&["rm", "-r", "--cached", "-q"], &names) {
                Ok(()) => ignore(&names, &targets, ".gitignore"),
                Err(why) => why.into(),
            }
        }
        "edit-ignore" => match input {
            None => {
                let current = match bytes_of(".gitignore").map(String::from_utf8) {
                    Ok(Ok(current)) => current,
                    Ok(Err(_)) => {
                        return CommandResult::message(tr_with(
                            "{file} isn\u{2019}t UTF-8 text: change it in another app, which keeps it as it is.",
                            &[("file", ".gitignore")],
                        ));
                    }
                    Err(reason) => return CommandResult::message(reason),
                };
                EDITED.set(Some((folder.map(str::to_owned), current.clone())));
                let mut prompt = Prompt::line(
                    ".gitignore",
                    tr("One pattern per line: a name, /name for this folder only, name/ for a folder, *.ext for a kind of file, # for a note. Insert Template adds one at the end."),
                    tr("Save"),
                )
                .editor(current);
                for (title, text) in templates::TEMPLATES {
                    prompt = prompt.insert(templates::title(title), *text);
                }
                CommandResult::prompt(prompt)
            }
            Some(_) => {
                let text = argument.input.unwrap_or_default();
                let mut text = if text.ends_with('\n') {
                    text
                } else {
                    format!("{text}\n")
                };
                // Lines another app added while it was being edited.
                if let Some((_, shown)) = EDITED.with_borrow(Clone::clone).filter(|(there, _)| there.as_deref() == folder)
                {
                    match bytes_of(".gitignore") {
                        Ok(now) => text.push_str(&ignore::added_since(&shown, &String::from_utf8_lossy(&now), &text)),
                        Err(reason) => return CommandResult::message(reason),
                    }
                }
                match chita_ext_sdk::write_file(".gitignore", text.as_bytes()) {
                    Ok(()) => CommandResult::nothing(),
                    Err(reason) => CommandResult::message(reason),
                }
            }
        },
        "undo-commit" => undo_commit(),
        "reset-staged" | "reset-unstaged" | "reset-hard" => match (targets.first(), rewind::Keep::from_command(&argument.command)) {
            (Some(hash), Some(keep)) => reset_to(hash, keep),
            _ => CommandResult::message(tr("Choose a commit first.")),
        },
        "search" => search_prompt(&argument),
        "compare-pick" => compare_pick(&argument.fields),
        "compare-two" => match in_order(&targets) {
            Ok(two) if two.len() == 2 => CommandResult::screen(format!("compare/{}..{}", two[1], two[0])),
            Ok(_) => CommandResult::message(tr("Choose two commits to compare.")),
            Err(trouble) => trouble.into(),
        },
        "history-all" | "history-current" => plain(&[
            "config",
            "--local",
            "chita.historyScope",
            if argument.command == "history-all" { "all" } else { "current" },
        ]),
        "blame-copies" => {
            let on = repository_config(folder, argument.revision, "chita.blamecopies").as_deref() == Some("true");
            plain(&["config", "--local", "chita.blameCopies", if on { "false" } else { "true" }])
        }
        "undo-last" => undo_last(),
        command if command.starts_with("undo-to:") => {
            let mut parts = command["undo-to:".len()..].splitn(3, ':');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(now), Some(before), Some(branch)) if input == Some("yes") => {
                    undo_to(now, before, branch)
                }
                _ => CommandResult::nothing(),
            }
        }
        "bisect-from" => match targets.first() {
            Some(hash) => bisect_step(&["bisect", "start", "HEAD", hash], &["HEAD", "--not", hash]),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "bisect-good" => bisect_step(&["bisect", "good"], &["--bisect", "HEAD"]),
        // Once there's a bad one it starts, where it hadn't yet.
        "bisect-bad" => bisect_step(&["bisect", "bad"], &["--bisect", "HEAD"]),
        "bisect-skip" => bisect_step(&["bisect", "skip"], &["--bisect", "HEAD"]),
        "tag-push" | "tag-delete-remote" => match targets.first().and_then(|id| id.strip_prefix("tag:")) {
            Some(name) => {
                let tag = format!("refs/tags/{name}");
                let remote = push_remote();
                if argument.command == "tag-push" {
                    reach(&["push", &remote, &tag])
                } else {
                    reach(&["push", "--delete", &remote, &tag])
                }
            }
            None => CommandResult::message(tr("Choose a tag first.")),
        },
        "follow" => follow(
            targets.first().and_then(|id| id.strip_prefix("local:")),
            argument.fields.get("upstream").map(String::as_str).filter(|u| !u.is_empty()),
        ),
        "unfollow" => match targets.first().and_then(|id| id.strip_prefix("local:")) {
            Some(name) => plain(&["branch", "--unset-upstream", "--end-of-options", name]),
            None => CommandResult::message(tr("Choose a branch first.")),
        },
        "patch-save" => match in_order(&targets) {
            Ok(hashes) if hashes.is_empty() => CommandResult::message(tr("Choose a commit first.")),
            Ok(hashes) => save_patches(&hashes),
            Err(why) => why.into(),
        },
        // As pasted (a patch's last line needs its newline), not trimmed as other input is.
        "patch-paste" => match argument.input.as_deref() {
            Some(text) if !text.trim().is_empty() => {
                let mut text = text.trim_start_matches(['\n', '\r']).to_owned();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                apply_patch_bytes(text.as_bytes())
            }
            _ => CommandResult::nothing(),
        },
        "blame" => match names.first() {
            Some(name) => {
                let prefix = repository().map(|(_, p)| p).unwrap_or_default();
                CommandResult::screen(format!("blame/{}", blame::item(&format!("{prefix}{name}"), None)))
            }
            None => CommandResult::message(tr("Choose a file first.")),
        },
        "compare-diff-theirs" | "compare-diff-ours" => {
            let other = argument.item.as_str();
            if other.is_empty() {
                return CommandResult::nothing();
            }
            let (one, two) = compare::pair(other);
            let ranges = compare::ranges(&branch_ref(one), &branch_ref(two));
            let (range, title) = if argument.command == "compare-diff-theirs" {
                (&ranges[2], compare::label(one))
            } else if two == "HEAD" {
                (&ranges[3], checked_out_now().unwrap_or_else(|| "HEAD".to_owned()))
            } else {
                (&ranges[3], compare::label(two))
            };
            let flags = diff_options(folder, argument.revision).diff_flags();
            match git(&[&["diff", "--stat", "--patch"][..], &flags, &["--end-of-options", range]].concat()) {
                Ok(out) if out.succeeded() => CommandResult::diff(
                    tr_with("What {branch} Changed", &[("branch", &title)]),
                    cut_note(out.stdout, out.truncated),
                ),
                Ok(out) => failure(&out).into(),
                Err(reason) => CommandResult::message(reason),
            }
        }
        "remove-commit" if targets.len() > 1 => rewrite_several(&targets, false, None),
        "edit-message" | "combine-previous" | "move-earlier" | "move-later" | "remove-commit" => {
            match (targets.first(), rewrite::Edit::from_command(&argument.command)) {
                (Some(hash), Some(edit)) => rewrite_commit(hash, edit, input),
                _ => CommandResult::message(tr("Choose a commit first.")),
            }
        }
        "sign-on" | "sign-off" => {
            let on = if argument.command == "sign-on" { "true" } else { "false" };
            match plain(&["config", "commit.gpgsign", on]) {
                done if done == CommandResult::nothing() => plain(&["config", "tag.gpgsign", on]),
                failed => failed,
            }
        }
        "server-add" => match argument.fields.get("name") {
            None => CommandResult::prompt(
                Prompt::line(tr("Add Server to Repository"), tr("Chita asks for its address next."), tr("Continue")).field(
                    chita_ext_sdk::Field::text(
                        "name",
                        tr("Name"),
                        if servers_now().is_empty() { "origin" } else { "upstream" },
                    ),
                ),
            ),
            Some(name) => match plain_name(name) {
                Ok(name) => set_server(name, true),
                Err(why) => CommandResult::message(why),
            },
        },
        "server-url" => match targets.first().and_then(|id| id.strip_prefix("server:")) {
            Some(name) => set_server(name, false),
            None => CommandResult::message(tr("Choose a server first.")),
        },
        "server-rename" => match (
            targets.first().and_then(|id| id.strip_prefix("server:")),
            argument.fields.get("name").map(String::as_str),
        ) {
            (Some(name), None) => CommandResult::prompt(
                Prompt::line(
                    tr_with("Rename {server}", &[("server", name)]),
                    tr("Its branches here are renamed with it."),
                    tr("Rename"),
                )
                .field(chita_ext_sdk::Field::text("name", tr("Name"), name)),
            ),
            (Some(old), Some(new)) => match plain_name(new) {
                Ok(new) => match rename_server(old, new) {
                    Ok(()) => CommandResult::nothing(),
                    Err(why) => why.into(),
                },
                Err(why) => CommandResult::message(why),
            },
            (None, _) => CommandResult::message(tr("Choose a server first.")),
        },
        "server-remove" => match targets.first().and_then(|id| id.strip_prefix("server:")) {
            Some(name) => plain(&["remote", "remove", "--", name]),
            None => CommandResult::message(tr("Choose a server first.")),
        },
        "patch-apply" => apply_patch_file(argument.fields.get("file").map(String::as_str)),
        "maintenance" => tidy_up(input.is_some()),
        "sparse-folders" => sparse_prompt(),
        "sparse-set" => sparse_set(argument.input.as_deref().unwrap_or(""), false),
        // The question's answer, with the folders it was about.
        command if command.starts_with("sparse-set:") && input == Some("yes") => {
            sparse_set(&command["sparse-set:".len()..], true)
        }
        "backfill" => reach(&["backfill"]),
        "history-fixup" => match targets.first() {
            Some(hash) => fixup_staged(hash),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "note-edit" => match targets.first() {
            Some(hash) => note_prompt(hash),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "note-set" => match targets.first() {
            Some(hash) => note_set(hash, argument.input.as_deref().unwrap_or("")),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "archive-zip" => match targets.first() {
            Some(target) => export_zip(folder.unwrap_or_default(), target),
            None => CommandResult::message(tr("Choose a commit first.")),
        },
        "rerere-on" | "rerere-off" => plain(&[
            "config",
            "rerere.enabled",
            if argument.command == "rerere-on" { "true" } else { "false" },
        ]),
        other => CommandResult::message(tr_with(
            "The Git extension has no command {command}.",
            &[("command", other)],
        )),
    }
}

/// Edits an older commit of the branch checked out: one rebase, with the list of what to
/// do written here. A commit on the server isn't edited (the branch would no longer match
/// it); one a merge came after isn't either (the rebase would flatten the merge).
fn rewrite_commit(hash: &str, edit: rewrite::Edit, input: Option<&str>) -> CommandResult {
    if checked_out_now().is_none() {
        return CommandResult::message(tr(
            "Check out a branch first: Chita edits the commits of the branch checked out.",
        ));
    }
    // The commits are made again, and what stopped forgotten.
    if let Some(stopped) = in_progress() {
        return CommandResult::message(stopped.in_the_way());
    }
    let editable = editable_commits();
    let parent = git_ok(&["rev-parse", "-q", "--verify", &format!("{hash}^")])
        .ok()
        .map(|p| p.trim().to_owned());
    let touched = if edit.reaches_parent() {
        parent.clone()
    } else {
        Some(hash.to_owned())
    };
    let Some(touched) = touched.filter(|t| editable.contains(t)) else {
        return CommandResult::message(tr(
            "That commit is on the server, or comes before a merge: it stays as it is.",
        ));
    };
    if !editable.contains(hash) {
        return CommandResult::message(tr(
            "That commit is on the server, or comes before a merge: it stays as it is.",
        ));
    }
    let base = git_ok(&["rev-parse", "-q", "--verify", &format!("{touched}^")])
        .ok()
        .map(|b| b.trim().to_owned());
    let listed = match &base {
        Some(base) => git_ok(&[
            "rev-list",
            "--reverse",
            "--parents",
            &format!("{base}..HEAD"),
        ]),
        None => git_ok(&["rev-list", "--reverse", "--parents", "HEAD"]),
    };
    let Some(commits) = listed.ok().as_deref().and_then(rewrite::linear) else {
        return CommandResult::message(tr(
            "That commit is on the server, or comes before a merge: it stays as it is.",
        ));
    };
    // The message for the commit to have, from the user or both commits'.
    let message = match edit {
        rewrite::Edit::Reword => match input {
            None => {
                let now = git_ok(&["log", "-1", "--format=%B", hash]).unwrap_or_default();
                return CommandResult::prompt(
                    Prompt::line(
                        tr("Edit Message"),
                        tr("The commit keeps its changes; the commits after it are made again on it."),
                        tr("Save"),
                    )
                    .editor(now.trim_end()),
                );
            }
            Some(text) if text.trim().is_empty() => {
                return CommandResult::message(tr("A commit needs a message."));
            }
            Some(text) => Some(text.trim().to_owned()),
        },
        rewrite::Edit::Combine => {
            let before = parent.as_deref().unwrap_or_default();
            let first = git_ok(&["log", "-1", "--format=%B", before]).unwrap_or_default();
            let second = git_ok(&["log", "-1", "--format=%B", hash]).unwrap_or_default();
            Some(format!("{}\n\n{}", first.trim(), second.trim()))
        }
        _ => None,
    };
    rebase_list(base.as_deref(), &commits, message.as_deref(), |made| {
        rewrite::todo(&commits, hash, edit, made)
    })
}

/// `hashes` (commits), oldest first; refused when one isn't a commit. By when they were
/// made, and where that's the same second, one made on the other comes after it.
fn in_order(hashes: &[String]) -> Result<Vec<String>, Trouble> {
    if hashes.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "rev-list",
        "--no-walk=sorted",
        "--format=%H %ct",
        "--end-of-options",
    ];
    args.extend(hashes.iter().map(String::as_str));
    let listed = git_ok(&args)?;
    let mut sorted: Vec<(String, i64)> = listed
        .lines()
        .filter(|l| !l.starts_with("commit "))
        .filter_map(|l| {
            let (hash, time) = l.trim().split_once(' ')?;
            Some((hash.to_owned(), time.parse().ok()?))
        })
        .collect();
    sorted.reverse();
    // Insertion sort: a commit goes after any of the same second it was made on.
    let mut done: Vec<(String, i64)> = Vec::with_capacity(sorted.len());
    for item in sorted {
        let mut at = done.len();
        while at > 0 && done[at - 1].1 == item.1 && is_ancestor(&item.0, &done[at - 1].0) {
            at -= 1;
        }
        done.insert(at, item);
    }
    Ok(done.into_iter().map(|(h, _)| h).collect())
}

/// Whether `a` is among the commits `b` was made on (all of `a`'s are in `b`'s history).
fn is_ancestor(a: &str, b: &str) -> bool {
    git_ok(&["rev-list", "--count", a, "--not", b, "--"]).is_ok_and(|n| n.trim() == "0")
}

/// Whether a commit has more than one parent.
fn is_merge(hash: &str) -> bool {
    git(&["rev-parse", "-q", "--verify", &format!("{hash}^2")]).is_ok_and(|o| o.succeeded())
}

/// Several commits of the branch made one (at the oldest's place, with the message the user
/// gives, starting from all of theirs) or taken out: one rebase, as [`rewrite_commit`].
fn rewrite_several(hashes: &[String], combine: bool, input: Option<&str>) -> CommandResult {
    if checked_out_now().is_none() {
        return CommandResult::message(tr(
            "Check out a branch first: Chita edits the commits of the branch checked out.",
        ));
    }
    // The commits are made again, and what stopped forgotten.
    if let Some(stopped) = in_progress() {
        return CommandResult::message(stopped.in_the_way());
    }
    let editable = editable_commits();
    let refused = || {
        CommandResult::message(tr(
            "Some of those commits are on the server, or come before a merge: they stay as they are.",
        ))
    };
    let chosen = match in_order(hashes) {
        Ok(chosen) => chosen,
        Err(trouble) => return trouble.into(),
    };
    if chosen.len() < 2 && combine {
        return CommandResult::message(tr("Choose two commits or more to combine."));
    }
    if chosen.is_empty() || !chosen.iter().all(|h| editable.contains(h)) {
        return refused();
    }
    let base = git_ok(&["rev-parse", "-q", "--verify", &format!("{}^", chosen[0])])
        .ok()
        .map(|b| b.trim().to_owned());
    let listed = match &base {
        Some(base) => git_ok(&[
            "rev-list",
            "--reverse",
            "--parents",
            &format!("{base}..HEAD"),
        ]),
        None => git_ok(&["rev-list", "--reverse", "--parents", "HEAD"]),
    };
    let Some(commits) = listed.ok().as_deref().and_then(rewrite::linear) else {
        return refused();
    };
    let message = if combine {
        let message = match input {
            None => {
                let all: Vec<String> = chosen
                    .iter()
                    .map(|h| {
                        git_ok(&["log", "-1", "--format=%B", h])
                            .unwrap_or_default()
                            .trim()
                            .to_owned()
                    })
                    .collect();
                return CommandResult::prompt(
                    Prompt::line(
                        tr("Combine into One"),
                        tr("The commits become one, where the oldest of them is, with this message; the commits after are made again on it."),
                        tr("Combine"),
                    )
                    .editor(all.join("\n\n")),
                );
            }
            Some(text) if text.trim().is_empty() => {
                return CommandResult::message(tr("A commit needs a message."));
            }
            Some(text) => text.trim().to_owned(),
        };
        Some(message)
    } else {
        None
    };
    rebase_list(base.as_deref(), &commits, message.as_deref(), |made| {
        rewrite::todo_several(&commits, &chosen, made)
    })
}

/// Runs a rebase of the branch from `base` (`None`: from its first commit), where `commits`
/// follow, with the list `todo` makes: given the commit that holds `message`, if one is to
/// have another. Stopped at a conflict, it waits for Continue or Abort.
fn rebase_list(
    base: Option<&str>,
    commits: &[String],
    message: Option<&str>,
    todo: impl Fn(Option<&str>) -> Option<String>,
) -> CommandResult {
    let planned = todo(message.map(|_| "made")).unwrap_or_default();
    // Git starts from the last one that stays as it is.
    let start = rewrite::untouched(commits, &planned);
    let again: Vec<String> = abort::made_again(&planned).unwrap_or_default();
    let left = start.and_then(|s| again.iter().position(|c| c == s));
    let again = &again[left.map_or(0, |at| at + 1)..];
    let writes = Writes::rebase_listed(start.map(String::as_str).or(base), again);
    let done = rebasing(writes, || {
        let made = message.map(message_commit).transpose()?;
        let todo = todo(made.as_deref()).ok_or_else(|| {
            tr("That commit is on the server, or comes before a merge: it stays as it is.")
        })?;
        let args = [
            "rebase",
            "-q",
            "-i",
            "--autostash",
            base.unwrap_or("--root"),
        ];
        work::before(&args);
        let out = chita_ext_sdk::run_tool_with_input("git", &args, todo.as_bytes())?;
        work::ran(&out.stderr);
        Ok(out)
    });
    match done {
        Ok((_, done)) => done,
        // The header says so, with Continue and Abort.
        Err(_) if in_progress() == Some(InProgress::Rebase) && unmerged() => {
            CommandResult::nothing()
        }
        Err(why) => why.into(),
    }
}

/// A commit with `text` as its message and no changes, for a rebase to give it to another
/// commit: made on the branch, which goes back at once, so a rebase aborted leaves nothing
/// of it and the branch's last change is the rebase. The repository's hooks run on it, as
/// on any commit; one that adds files to it would have them in the other commit too, so
/// it's made again without, with the message the hooks left.
fn message_commit(text: &str) -> Result<String, Trouble> {
    let before = git_ok(&["rev-parse", "HEAD"])?.trim().to_owned();
    let make = |args: &[&str]| -> Result<(String, bool), Trouble> {
        match git(&[&["commit", "-q", "--allow-empty", "--only"][..], args].concat()) {
            Ok(out) if out.succeeded() => {}
            Ok(out) => return Err(failure(&out)),
            Err(reason) => return Err(reason.into()),
        }
        let made = git_ok(&[
            "rev-parse",
            "HEAD",
            "HEAD~1",
            "HEAD^{tree}",
            "HEAD~1^{tree}",
        ]);
        let back = || git_ok(&["reset", "-q", "--soft", &before]);
        // Once more: another program may have had the repository for a moment.
        back().or_else(|_| back()).map_err(|why| {
            why.and(&tr(
                "An empty commit was left on the branch: take it back with **Undo Last Commit**.",
            ))
        })?;
        let made = made?;
        let mut made = made.lines();
        let commit = made.next().unwrap_or_default().to_owned();
        if made.next() != Some(&before) {
            return Err(tr(
                "A hook of this repository makes commits of its own: change the message from Terminal.",
            )
            .into());
        }
        Ok((commit, made.next() == made.next()))
    };
    let (commit, empty) = make(&[&saying(text)])?;
    if empty {
        return Ok(commit);
    }
    let text = git_ok(&["log", "-1", "--format=%B", &commit])?;
    match make(&["--no-verify", &saying(text.trim_end())])? {
        (commit, true) => Ok(commit),
        _ => Err(tr(
            "A hook of this repository adds files to every commit: change the message from Terminal.",
        )
        .into()),
    }
}

/// The commits of the branch checked out that can be edited: those no server branch has
/// (the upstream's, nor any other fetched, which a branch without an upstream or with one
/// deleted on the server may have been pushed to), newest first, up to the first merge.
pub fn editable_commits() -> std::collections::HashSet<String> {
    read_editable().unwrap_or_default()
}

fn read_editable() -> Result<HashSet<String>, Trouble> {
    let listed = git_ok(&[
        "rev-list",
        "--parents",
        "-n",
        "500",
        "HEAD",
        "--not",
        "--remotes",
        "@{upstream}",
    ])
    .or_else(|_| {
        git_ok(&[
            "rev-list",
            "--parents",
            "-n",
            "500",
            "HEAD",
            "--not",
            "--remotes",
        ])
    })?;
    Ok(listed
        .lines()
        .map(|line| line.split(' ').collect::<Vec<_>>())
        .take_while(|words| words.len() <= 2)
        .filter_map(|words| words.first().map(|w| (*w).to_owned()))
        .collect())
}

/// Whether commits are signed here, and the way to change it: only with a signing key set
/// (git's own settings say which, and how).
fn signing_row(config: &repo::Config) -> chita_ext_sdk::ScreenRow {
    let key = config.get("user.signingkey").unwrap_or_default().trim();
    let on = config
        .get("commit.gpgsign")
        .is_some_and(|v| v.trim() == "true");
    if key.is_empty() {
        return chita_ext_sdk::ScreenRow::new("signing", tr("Commits Aren\u{2019}t Signed"))
            .subtitle(tr("Set a signing key in git first (user.signingkey); then Chita can sign each commit."))
            .symbol("signature", "gray");
    }
    let ssh = config.get("gpg.format").is_some_and(|v| v.trim() == "ssh");
    let shown = if ssh {
        // A key's file, or the key itself: its end says which.
        key.rsplit(['/', ' ']).next().unwrap_or(key).to_owned()
    } else {
        key.to_owned()
    };
    let row = chita_ext_sdk::ScreenRow::new(
        "signing",
        if on {
            tr("Commits Are Signed")
        } else {
            tr("Commits Aren\u{2019}t Signed")
        },
    )
    .subtitle(if ssh {
        tr_with("With the SSH key {key}.", &[("key", &shown)])
    } else {
        tr_with("With the GPG key {key}.", &[("key", &shown)])
    })
    .symbol("signature", if on { "green" } else { "gray" });
    if on {
        row.action(
            chita_ext_sdk::Action::new("sign-off", tr("Don\u{2019}t Sign")).symbol("xmark.circle"),
        )
    } else {
        row.action(
            chita_ext_sdk::Action::new("sign-on", tr("Sign Commits and Tags")).symbol("signature"),
        )
    }
}

/// What a commit's signature says, in words; nothing when it has none.
fn signature_line(code: &str, signer: &str, key: &str) -> Option<String> {
    let who = if signer.is_empty() { key } else { signer };
    let who = &[("who", who)];
    Some(match code {
        "G" => tr_with("Signed by {who}: a good signature.", who),
        "U" => tr_with(
            "Signed by {who}: a good signature, from a key not marked as trusted.",
            who,
        ),
        "X" | "Y" => tr_with("Signed by {who}, with a key that has expired.", who),
        "R" => tr_with("Signed by {who}, with a key that was revoked.", who),
        "B" => tr("The signature doesn\u{2019}t match: the commit changed after it was signed."),
        "E" => tr("Signed, but this Mac can\u{2019}t check it: the key isn\u{2019}t here."),
        _ => return None,
    })
}

/// `git show`'s text with its signature line (`\u{1f}code\u{1f}signer\u{1f}key`) in words,
/// or gone when the commit isn't signed.
fn with_signature(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = false;
    for line in text.split_inclusive('\n') {
        if !done && let Some(rest) = line.strip_prefix('\u{1f}') {
            done = true;
            let parts: Vec<&str> = rest.trim_end_matches('\n').split('\u{1f}').collect();
            if let [code, signer, key, ..] = parts.as_slice()
                && let Some(said) = signature_line(code, signer, key)
            {
                out.push_str(&said);
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
    }
    out
}

/// The servers of the repository, read from git.
fn servers_now() -> Vec<servers::Server> {
    git_ok(&["remote", "-v"])
        .map(|out| servers::Server::parse(&out))
        .unwrap_or_default()
}

/// Has Chita ask for a server's address, then adds it or changes it.
fn set_server(name: &str, add: bool) -> CommandResult {
    match chita_ext_sdk::set_remote(name, add) {
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        Ok(out) => failure(&out).into(),
        Err(reason) if reason == "cancelled" => CommandResult::nothing(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// How much of the repository Clone brings, once asked: the whole history or only the
/// latest commit, every branch or only the server's own. None until asked.
fn clone_options(
    argument: &CommandArgument,
) -> Option<Result<chita_ext_sdk::CloneChoices, String>> {
    let history = argument.fields.get("history")?;
    let histories = clone_histories();
    let on = |id: &str| argument.fields.get(id).is_some_and(|v| v == "true");
    let branch = argument
        .fields
        .get("branch")
        .map(|b| b.trim())
        .unwrap_or("");
    if !branch.is_empty() && plain_name(branch).is_err() {
        return Some(Err(tr_with(
            "{name} isn\u{2019}t a branch\u{2019}s name.",
            &[("name", branch)],
        )));
    }
    Some(Ok(chita_ext_sdk::CloneChoices {
        depth: (*history == histories[1]).then_some(1),
        files_when_needed: *history == histories[2],
        single_branch: on("single"),
        branch: (!branch.is_empty()).then(|| branch.to_owned()),
        submodules: on("submodules"),
    }))
}

fn clone_histories() -> [String; 3] {
    [
        tr("All of it"),
        tr("Only the latest commit"),
        tr("All of it, files downloaded when needed"),
    ]
}

/// A worktree's path (as git lists it) as the broker takes it: next to the repository
/// (`../name`) or inside it, from the viewed folder; `top` is the repository's top folder
/// as git names it (resolved, as its worktree paths are, which the viewed folder may not
/// be), when that's the viewed folder. `None` when it's elsewhere.
pub fn worktree_relative(folder: &str, path: &str, top: Option<&str>) -> Option<String> {
    let folder = folder.trim_end_matches('/');
    let path = path.trim_end_matches('/');
    let top = top.map(|t| t.trim_end_matches('/'));
    let parent = |p: &str| {
        p.rsplit_once('/')
            .map(|(p, _)| p.to_owned())
            .unwrap_or_default()
    };
    let leaf = path.rsplit('/').next().unwrap_or(path);
    let inside = std::iter::once(folder)
        .chain(top)
        .find_map(|f| path.strip_prefix(&format!("{f}/")));
    if let Some(inside) = inside {
        Some(inside.to_owned())
    } else if !leaf.is_empty()
        && std::iter::once(folder)
            .chain(top)
            .any(|f| parent(f) == parent(path))
    {
        Some(format!("../{leaf}"))
    } else {
        None
    }
}

/// Why `name` can't be a worktree's folder name, next to the repository.
fn folder_name_problem(name: &str) -> Option<String> {
    (name.is_empty()
        || name.starts_with('.')
        || name.starts_with('-')
        || name.contains('/')
        || name.chars().any(char::is_control))
    .then(|| tr("A folder\u{2019}s name, without slashes, not starting with a dot or a dash."))
}

/// A commit's first parent, or for the first commit the empty tree: what its changes are
/// made against, for `merge-tree`.
fn parent_or_empty(hash: &str) -> String {
    let parent = format!("{hash}^");
    if git_ok(&[
        "rev-parse",
        "-q",
        "--verify",
        &format!("{parent}^{{commit}}"),
    ])
    .is_ok()
    {
        return parent;
    }
    empty_tree()
}

/// The tree with nothing in it.
fn empty_tree() -> String {
    let format = git_ok(&["rev-parse", "--show-object-format"]).unwrap_or_default();
    if format.trim() == "sha256" {
        "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321".into()
    } else {
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904".into()
    }
}

/// The files a merge of `theirs` into `ours` (from `base`, else where they parted) would
/// leave in conflict, worked out by git without touching the work tree (`merge-tree`);
/// `None` when none would, or git couldn't say.
fn would_conflict(ours: &str, theirs: &str, base: Option<&str>) -> Option<Vec<String>> {
    let base = base.map(|b| format!("--merge-base={b}"));
    let mut args = vec![
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
    ];
    if let Some(base) = &base {
        args.push(base);
    }
    args.extend([ours, theirs]);
    let out = git(&args).ok()?;
    // 1: conflicts, listed after the tree; 0: none; anything else, git couldn't tell.
    if out.status != 1 {
        return None;
    }
    let files: Vec<String> = out
        .stdout
        .split('\0')
        .skip(1)
        .take_while(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    (!files.is_empty()).then_some(files)
}

/// Files named, up to three, then how many more: "a.txt, b/, c.txt and 4 more".
fn files_said(files: &[String]) -> String {
    let named: Vec<&str> = files.iter().take(3).map(String::as_str).collect();
    and_more(&named, files.len().saturating_sub(3))
}

/// The names, then how many more there are.
fn and_more(named: &[&str], more: usize) -> String {
    let files = said::listed(named);
    match more {
        0 => files,
        1 => tr_with("{files} and 1 more", &[("files", &files)]),
        more => tr_with(
            "{files} and {count} more",
            &[("files", &files), ("count", &more.to_string())],
        ),
    }
}

/// "a.txt and b.txt were changed on both sides…", the files named up to three.
fn conflicts_said(files: &[String]) -> String {
    let mut named: Vec<&str> = files
        .iter()
        .take(3)
        .map(|f| f.rsplit('/').next().unwrap_or(f))
        .collect();
    named.dedup();
    let files = and_more(&named, files.len().saturating_sub(3));
    tr_with(
        "{files}: changed on both sides, so you\u{2019}ll choose what to keep.",
        &[("files", &files)],
    )
}

/// Asks first when any of `merges` (ours, theirs, base) would conflict, unless the answer
/// is in (`input` "yes"): the question, or `None` to go on.
fn conflicts_ahead(
    input: Option<&str>,
    merges: &[(&str, &str, Option<&str>)],
    title: String,
    action: String,
) -> Option<CommandResult> {
    if input == Some("yes") {
        return None;
    }
    let mut files: Vec<String> = Vec::new();
    for (ours, theirs, base) in merges {
        for file in would_conflict(ours, theirs, *base).unwrap_or_default() {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    (!files.is_empty())
        .then(|| CommandResult::prompt(Prompt::confirm(title, conflicts_said(&files), action)))
}

/// The question Clone asks first.
fn clone_question() -> CommandResult {
    let histories = clone_histories();
    CommandResult::prompt(
        Prompt::line(
            tr("Clone Repository"),
            tr("Chita asks for the address next."),
            tr("Continue"),
        )
        .field(chita_ext_sdk::Field::choice(
            "history",
            tr("History"),
            histories.to_vec(),
            histories[0].clone(),
        ))
        .field(
            chita_ext_sdk::Field::text("branch", tr("Branch"), "")
                .placeholder(tr("The server\u{2019}s own (optional)")),
        )
        .field(chita_ext_sdk::Field::toggle(
            "single",
            tr("Only that branch"),
            false,
        ))
        .field(chita_ext_sdk::Field::toggle(
            "submodules",
            tr("With its submodules"),
            false,
        )),
    )
}

/// The screen choosing what to keep where git couldn't merge a file.
pub const CONFLICT: &str = "conflict";

/// A file with conflict markers, as text.
fn conflict_text(path: &str) -> Result<String, String> {
    let bytes = chita_ext_sdk::read_file(path)?;
    let binary = bytes.contains(&0);
    let text = String::from_utf8(bytes).ok().filter(|_| !binary);
    text.ok_or_else(|| {
        tr("This file isn\u{2019}t text: keep one side of it whole, Current or Incoming.")
    })
}

/// The places to choose in `text`, the file at `path`: both its sides tell them apart where
/// a line of the file itself looks like git's.
fn conflict_places(
    folder: Option<&str>,
    path: &str,
    text: &str,
) -> Option<Vec<conflicts::Conflict>> {
    conflicts::find(text, &|| conflict_sides(folder, path))
}

/// What to say of a file in conflict with no places marked: `text` is what it holds.
fn nothing_marked(folder: Option<&str>, path: &str, text: &str) -> String {
    let name = names(folder, &[path.to_owned()]).pop().unwrap_or_default();
    let listed = git_ok(&["ls-files", "-u", "-z", "--", &name]).unwrap_or_default();
    if in_conflict(&listed, &name) {
        if ['2', '3']
            .iter()
            .any(|side| deleted_on_side(&listed, &name, *side))
        {
            return tr(
                "Only one side has this file. Keep one side whole, Current or Incoming, in Changes.",
            );
        }
        if conflict_sides(folder, path).is_some_and(|[ours, _]| ours == text) {
            return tr(
                "This file is as the current side has it, and Mark Resolved keeps it so. For the other side, choose Keep Incoming Version in Changes.",
            );
        }
    }
    tr("Nothing is left to choose in this file: Mark Resolved stages it.")
}

/// The versions of both sides of a file in conflict, when they're text.
fn conflict_sides(folder: Option<&str>, path: &str) -> Option<[String; 2]> {
    let name = names(folder, &[path.to_owned()]).pop()?;
    let side = |n: u8| {
        let (bytes, cut) = bytes_said(&["show", &format!(":{n}:./{name}")]).ok()?;
        String::from_utf8(bytes).ok().filter(|_| !cut)
    };
    Some([side(2)?, side(3)?])
}

/// The screen of the places to choose in `path`.
fn conflict_screen(folder: Option<&str>, path: &str) -> Screen {
    let name = path.rsplit('/').next().unwrap_or(path);
    match conflict_text(path) {
        Ok(text) => match conflict_places(folder, path, &text) {
            Some(places) => {
                let none = if places.is_empty() { nothing_marked(folder, path, &text) } else { String::new() };
                conflicts::screen(name, &places, none)
            }
            None => Screen::new().empty(tr(
                "The conflict markers in this file don\u{2019}t pair up, or a line of it looks like one. Edit it by hand, or keep one side whole, Current or Incoming, in Changes.",
            )),
        },
        Err(why) => Screen::new().empty(why),
    }
}

/// The place a row is about: its line.
fn conflict_line(rows: &[String]) -> Option<usize> {
    rows.iter()
        .find_map(|r| r.strip_prefix("conflict:")?.parse().ok())
}

/// Keeps one side (or both) at the place chosen in `path`, written back to the file.
fn settle_conflict(
    folder: Option<&str>,
    path: &str,
    rows: &[String],
    choice: conflicts::Choice,
) -> CommandResult {
    let Some(line) = conflict_line(rows) else {
        return CommandResult::message(tr("Choose a place first."));
    };
    let text = match conflict_text(path) {
        Ok(text) => text,
        Err(why) => return CommandResult::message(why),
    };
    match conflicts::settle(&text, line, choice, &|| conflict_sides(folder, path)) {
        Some(settled) => match chita_ext_sdk::write_file(path, settled.as_bytes()) {
            Ok(()) => CommandResult::nothing(),
            Err(why) => CommandResult::message(why),
        },
        None => CommandResult::message(tr(
            "That place isn\u{2019}t in the file any more: it changed meanwhile.",
        )),
    }
}

/// The branch checked out now, read from git.
fn checked_out_now() -> Option<String> {
    // Whole, then shortened here: git's own short names say more when a tag has the same.
    git_ok(&["rev-parse", "--symbolic-full-name", "HEAD"])
        .ok()
        .and_then(|b| b.trim().strip_prefix("refs/heads/").map(str::to_owned))
        .filter(|b| !b.is_empty())
}

/// A path from the top of the repository, as git takes it from the viewed folder
/// (`prefix`, ending in a slash, is where that folder is in the repository).
fn from_here(path: &str, prefix: &str) -> String {
    match path.strip_prefix(prefix) {
        Some(inside) if !prefix.is_empty() => inside.to_owned(),
        _ => format!("{}{path}", "../".repeat(prefix.matches('/').count())),
    }
}

/// Takes the last commit back, its changes kept staged, as long as it isn't on the server
/// yet (there, Revert is the way: taking it back here would need a force push).
fn undo_commit() -> CommandResult {
    // The commit would go into the next of what stopped.
    if let Some(stopped) = in_progress().filter(|w| *w != InProgress::Bisect) {
        return CommandResult::message(stopped.in_the_way());
    }
    let Some((status, _)) = repository() else {
        return CommandResult::message(tr("This folder isn\u{2019}t in a repository."));
    };
    let Some(branch) = status.branch.filter(|b| !b.initial) else {
        return CommandResult::message(tr("No commits yet."));
    };
    // On the server when a server branch has it: the upstream (unless it's gone there), or
    // any other fetched.
    let on_server = (branch.upstream.is_some() && !branch.gone && branch.ahead == 0)
        || git_ok(&["rev-list", "-n", "1", "HEAD", "--not", "--remotes"])
            .is_ok_and(|unpushed| unpushed.trim().is_empty());
    if on_server {
        return CommandResult::alert(
            tr("The last commit is on the server"),
            tr(
                "Others may have it already. To take it back, use **Revert** in **History**: it adds a commit that undoes it.",
            ),
        );
    }
    let has_parent =
        git(&["rev-parse", "-q", "--verify", "HEAD~1"]).is_ok_and(|out| out.succeeded());
    if !has_parent {
        return CommandResult::message(tr(
            "This is the first commit: there\u{2019}s nothing before it to go back to.",
        ));
    }
    plain(&["reset", "--soft", "HEAD~1"])
}

/// Moves the branch checked out (or HEAD, detached) to `hash`, keeping the changes since
/// staged, unstaged, or not at all (put away first, for Undo Discard).
fn reset_to(hash: &str, keep: rewind::Keep) -> CommandResult {
    // Git would end it without a word.
    if let Some(stopped) = in_progress() {
        return CommandResult::message(stopped.in_the_way());
    }
    if keep == rewind::Keep::Nothing {
        // Everything is put away, so from the top only: from a subfolder only what's in it
        // would be, and moving the branch changes the whole work tree.
        if repository().is_some_and(|(_, prefix)| !prefix.is_empty()) {
            return CommandResult::message(tr(
                "Open the repository\u{2019}s top folder to move the branch discarding changes.",
            ));
        }
        let short: String = hash.chars().take(7).collect();
        // In English in the repository, like Discard's; shown in the user's language.
        let message = format!("{DISCARD_PREFIX}{DISCARD_EVERYTHING} before moving to {short}");
        if let Some(refused) = keep::submodules_in_the_way(hash, true)
            .or_else(|| keep::left_in_submodules_at(hash))
            .or_else(|| keep::hard_reset_refused(hash))
        {
            return refused.into();
        }
        let kept = match put_away_for(&message, hash) {
            Ok(kept) => kept,
            Err(why) => {
                return why
                    .and(&tr(
                        "Nothing was moved: what isn\u{2019}t committed couldn\u{2019}t be kept first.",
                    ))
                    .into();
            }
        };
        let moved = plain(&["reset", "-q", keep.option(), hash]);
        if kept && moved != CommandResult::nothing() {
            // Nowhere new: everything goes back where it was.
            let back = undo_discard();
            if back != CommandResult::nothing() {
                return back;
            }
        }
        return moved;
    }
    if keep == rewind::Keep::Staged {
        return plain(&["reset", "-q", keep.option(), hash]);
    }
    // As it was staged, what was edited since is in the index alone.
    let staged = Intended::aside().and_then(|_intended| Staged::now());
    let staged = match staged {
        Ok(staged) => staged,
        Err(why) => return why.into(),
    };
    match plain(&["reset", "-q", keep.option(), hash]) {
        done if done == CommandResult::nothing() => staged
            .and_then(Staged::unstaged)
            .map_or(done, CommandResult::message),
        failed => failed,
    }
}

/// Puts everything not committed away in a stash called `message`, staged or not, with the
/// files git ignores that the commit `to` has too: going there writes over them. Whether
/// there was anything.
fn put_away_for(message: &str, to: &str) -> Result<bool, Trouble> {
    let mut ignored = Writes::between("HEAD", to)?.in_the_way()?;
    // Those the commit checked out has go with the rest, tracked or not any more.
    let dropped: HashSet<String> = dropped_in_place(&[".".to_owned()])?.into_iter().collect();
    ignored.retain(|n| !dropped.contains(n));
    let message = saying(message);
    if ignored.is_empty() {
        return put_away_whole(&["-u", &message], &[".".to_owned()], false);
    }
    // For the whole folder git would take everything it ignores.
    let mut all = changed_by_name()?;
    all.extend(ignored);
    all.sort();
    all.dedup();
    put_away_whole(&["--all", &message], &all, false)
}

/// Everything changed in the viewed folder, staged or not, and its new files, each by its name.
/// Not what's neither in the index nor on disk (a deletion staged): git wouldn't find it, and
/// a stash has the whole index.
fn changed_by_name() -> Result<Vec<String>, Trouble> {
    let changed = |more: &[&str]| keep::names(&[&["--relative"], more].concat());
    let mut all = changed(&["HEAD", "--"])?;
    all.extend(changed(&["--cached"])?);
    let here: HashSet<String> = changed(&["--diff-filter=d", "HEAD", "--"])?
        .into_iter()
        .collect();
    let indexed = listed_in_chunks(&["ls-files", "-z", "--cached"], &all)?;
    let indexed: HashSet<&str> = indexed.split('\0').collect();
    all.retain(|n| here.contains(n) || indexed.contains(n.as_str()));
    all.sort();
    all.dedup();
    all.extend(keep::each(&all_of(&[
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
    ])?));
    Ok(all)
}

/// Search Commits: what to look for and where, then the screen of what matches.
fn search_prompt(argument: &CommandArgument) -> CommandResult {
    const KINDS: [&str; 5] = ["message", "author", "code", "lines", "path"];
    let kinds = [
        tr("Messages"),
        tr("Authors"),
        tr("Code Added or Removed"),
        tr("Changed Lines Matching"),
        tr("File or Folder"),
    ];
    let every = tr("All Branches");
    let fields = &argument.fields;
    if fields.is_empty() {
        let mut branches = vec![every.clone()];
        branches.extend(local_branches());
        return CommandResult::prompt(
            Prompt::line(
                tr("Search Commits"),
                tr("Messages and authors match words in them, in any case; Code Added or Removed finds the commits that added or removed the text; Changed Lines Matching, those whose changed lines match it; File or Folder, those that changed it. Leave Find empty to see a branch\u{2019}s commits, or those between two dates."),
                tr("Search"),
            )
            .field(chita_ext_sdk::Field::text("query", tr("Find"), ""))
            .field(chita_ext_sdk::Field::choice("in", tr("In"), kinds.to_vec(), kinds[0].clone()))
            .field(chita_ext_sdk::Field::choice("branch", tr("Branch"), branches, every.clone()))
            .field(chita_ext_sdk::Field::text("since", tr("Since"), "").placeholder(tr("2 weeks ago, 2026-01-31 (optional)")))
            .field(chita_ext_sdk::Field::text("until", tr("Until"), "").placeholder(tr("yesterday (optional)")))
            .field(chita_ext_sdk::Field::toggle("pattern", tr("Find is a regular expression"), false)),
        );
    }
    let get = |id: &str| {
        fields
            .get(id)
            .map(|v| v.trim().to_owned())
            .unwrap_or_default()
    };
    let kind = fields
        .get("in")
        .and_then(|k| {
            kinds
                .iter()
                .position(|t| t == k)
                .or_else(|| KINDS.iter().position(|i| i == k))
        })
        .map_or("message", |i| KINDS[i]);
    let branch = get("branch");
    let search = history::Search {
        kind: kind.to_owned(),
        what: get("query"),
        branch: if branch == every {
            String::new()
        } else {
            branch
        },
        since: get("since"),
        until: get("until"),
        pattern: get("pattern") == "true",
    };
    if search.is_empty() {
        return CommandResult::message(tr("Type what to find, or choose a branch or dates."));
    }
    if !search.branch.is_empty() && !local_branches().contains(&search.branch) {
        return CommandResult::message(tr_with(
            "There\u{2019}s no branch {branch}.",
            &[("branch", &search.branch)],
        ));
    }
    if [&search.since, &search.until]
        .iter()
        .any(|d| d.starts_with('-') || d.contains('\u{1f}'))
        || search.what.contains('\u{1f}')
    {
        return CommandResult::message(tr(
            "Git can\u{2019}t read those dates. Try 2026-01-31 or \u{201C}2 weeks ago\u{201D}.",
        ));
    }
    CommandResult::screen(format!("search/{}", search.item()))
}

/// The repository's own branches, by name.
fn local_branches() -> Vec<String> {
    git_ok(&["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Compare…: two branches or tags chosen in a form, then the screen comparing them.
fn compare_pick(fields: &std::collections::BTreeMap<String, String>) -> CommandResult {
    let mut names = local_branches();
    names.extend(
        git_ok(&[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:lstrip=2)",
            "refs/tags",
            "refs/remotes",
        ])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.ends_with("/HEAD") && n.contains(|c: char| c != '/'))
        .map(str::to_owned),
    );
    names.dedup();
    let (Some(one), Some(two)) = (fields.get("one"), fields.get("two")) else {
        if names.len() < 2 {
            return CommandResult::message(tr(
                "There\u{2019}s only one branch: nothing to compare it with.",
            ));
        }
        let current = checked_out_now()
            .filter(|c| names.contains(c))
            .unwrap_or_else(|| names[0].clone());
        let upstream = followed_by("")
            .map(|(remote, branch)| format!("{remote}/{branch}"))
            .filter(|u| names.contains(u) && *u != current);
        let other = upstream
            .or_else(|| {
                ["main", "master", "develop"]
                    .iter()
                    .map(|n| (*n).to_owned())
                    .find(|n| names.contains(n) && *n != current)
            })
            .unwrap_or_else(|| {
                names
                    .iter()
                    .find(|n| **n != current)
                    .cloned()
                    .unwrap_or_default()
            });
        return CommandResult::prompt(
            Prompt::line(
                tr("Compare"),
                tr("The commits only one of them has, and what each changed since they parted."),
                tr("Compare"),
            )
            .field(chita_ext_sdk::Field::choice(
                "one",
                tr("Compare"),
                names.clone(),
                current,
            ))
            .field(chita_ext_sdk::Field::choice(
                "two",
                tr("With"),
                names,
                other,
            )),
        );
    };
    if one == two {
        return CommandResult::message(tr("Choose two different ones to compare."));
    }
    if !names.contains(one) || !names.contains(two) {
        return CommandResult::message(tr("Choose a branch or a tag the repository has."));
    }
    CommandResult::screen(format!("compare/{one}..{two}"))
}

/// Undo Last Change to the branch checked out: what its reflog says moved it last, asked
/// about with it named, then (as `undo-to:<now>:<before>:<branch>`) taken back with `reset --keep`.
fn undo_last() -> CommandResult {
    let Some(branch) = checked_out_now() else {
        return CommandResult::message(tr("Check out a branch first."));
    };
    if let Some(stopped) = in_progress() {
        return CommandResult::message(stopped.in_the_way());
    }
    let visits = git_ok(&[
        "log",
        "-g",
        "-n",
        "2",
        "--format=%H%x1f%h%x1f%an%x1f%ct%x1f%gs%x1f%s",
        &format!("refs/heads/{branch}"),
    ])
    .map(|out| rewind::Visit::parse(&out))
    .unwrap_or_default();
    let [now, before] = visits.as_slice() else {
        return CommandResult::message(tr_with(
            "Git hasn\u{2019}t kept where {branch} was before: there\u{2019}s nothing to undo.",
            &[("branch", &branch)],
        ));
    };
    let mut message = tr_with(
        "{branch} goes back to {commit}, where it was before. What you haven\u{2019}t committed stays.",
        &[("branch", &branch), ("commit", &before.short)],
    );
    let pushed = git_ok(&[
        "rev-list",
        "--count",
        &now.hash,
        "--not",
        "@{upstream}",
        "--",
    ])
    .is_ok_and(|n| n.trim() == "0")
        && !is_ancestor(&now.hash, &before.hash);
    if pushed {
        message = format!(
            "{message} {}",
            tr("The server has it already: pushing afterwards needs Force Push.")
        );
    }
    let change = tr_with(
        "Last change: {change}",
        &[("change", &rewind::did(&now.why))],
    );
    CommandResult::prompt(
        Prompt::confirm(
            tr_with("Undo the last change to {branch}?", &[("branch", &branch)]),
            format!("{change}\n\n{message}"),
            tr("Undo"),
        )
        .next(format!("undo-to:{}:{}:{branch}", now.hash, before.hash)),
    )
}

/// `branch` moved back to `before`, if it's checked out and still at `now`. What's staged
/// stays so: git moves only where it isn't what the change touched, so it goes back as it
/// was.
fn undo_to(now: &str, before: &str, branch: &str) -> CommandResult {
    let head = git_ok(&["rev-parse", "HEAD"]).unwrap_or_default();
    if head.trim() != now || checked_out_now().as_deref() != Some(branch) {
        return CommandResult::message(tr(
            "The branch changed since: choose Undo Last Change again.",
        ));
    }
    if !before.bytes().all(|b| b.is_ascii_hexdigit()) || before.len() < 7 {
        return CommandResult::nothing();
    }
    match moved_to(before) {
        Ok(done) => done,
        // A file the change touched has changes of its own: git takes nothing back.
        Err(why) if why.details.contains("not uptodate") => CommandResult::alert(
            tr("Nothing was undone"),
            tr("Files that change touched have changes you haven\u{2019}t committed: commit or stash them first."),
        )
        .with_details(why.details),
        Err(why) => why.into(),
    }
}

/// The commit a bisect ended on, when git's answer names it: "<hash> is the first bad
/// commit", quoted ("first 'bad' commit") since git 2.48, or with the terms the bisect was
/// started with.
pub fn first_bad(stdout: &str) -> Option<&str> {
    let first = stdout.lines().next()?;
    let (hash, rest) = first.split_once(' ')?;
    let term = rest
        .strip_prefix("is the first ")?
        .strip_suffix(" commit")?;
    let plain = term.trim_matches('\'');
    (!plain.is_empty()
        && !plain.contains(' ')
        && hash.len() >= 7
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(hash)
}

/// A step of a bisect: git checks out the next commit to try, any of `range` (as `git log`
/// takes it), or names the first bad one.
fn bisect_step(args: &[&str], range: &[&str]) -> CommandResult {
    // Wherever they are: git may go back over what isn't committed in them.
    let refused = match Writes::any_of(range) {
        Ok(writes) => writes
            .refused()
            .or_else(|| keep::submodules_in_the_way("HEAD", true)),
        Err(why) => Some(why),
    };
    if let Some(refused) = refused {
        return refused.into();
    }
    match git(args) {
        Ok(out) if out.succeeded() => match first_bad(&out.stdout) {
            Some(hash) => {
                let subject = git_ok(&["log", "-1", "--format=%s", hash]).unwrap_or_default();
                let short: String = hash.chars().take(7).collect();
                let mut found = CommandResult::alert(
                    tr("Found the commit that broke it"),
                    tr_with(
                        "`{commit}` {subject}. Select it in **History** to see what it changed, then **End Bisect**.",
                        &[
                            ("commit", &short),
                            ("subject", &said::escape(subject.trim())),
                        ],
                    ),
                );
                found.markdown = true;
                found
            }
            None => CommandResult::nothing(),
        },
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// The remote pushes go to, as git picks it: the branch's own push remote or the
/// repository's (`branch.<name>.pushRemote`, `remote.pushDefault`, a fork's), else the one
/// the branch checked out follows, else `origin`, else the first there is.
fn push_remote() -> String {
    let names = remote_names();
    let named = |key: &str| {
        git_ok(&["config", "--get", key])
            .ok()
            .map(|r| r.trim().to_owned())
            .filter(|r| names.contains(r))
    };
    let own = current_branch().and_then(|b| named(&format!("branch.{b}.pushRemote")));
    if let Some(remote) = own.or_else(|| named("remote.pushDefault")) {
        return remote;
    }
    if let Some((remote, _)) = followed_by("") {
        return remote;
    }
    if names.iter().any(|n| n == "origin") || names.is_empty() {
        "origin".to_owned()
    } else {
        names[0].clone()
    }
}

/// Whether a ref is there, by its whole name.
fn exists(name: &str) -> bool {
    git(&["rev-parse", "-q", "--verify", name]).is_ok_and(|out| out.succeeded())
}

/// A server's branch ("team/x/feature/a") as the server's name and the branch's: a server's
/// name may hold slashes too, so it's the longest of those there are that it starts with.
fn server_branch(name: &str) -> Option<(String, String)> {
    remote_names()
        .into_iter()
        .filter_map(|remote| {
            let branch = name.strip_prefix(&remote)?.strip_prefix('/')?.to_owned();
            (!branch.is_empty()).then_some((remote, branch))
        })
        .max_by_key(|(remote, _)| remote.len())
}

/// The server's branch `branch` follows ("" for the one checked out): the server's name and
/// the branch's there.
fn followed_by(branch: &str) -> Option<(String, String)> {
    let followed = git_ok(&[
        "rev-parse",
        "--symbolic-full-name",
        &format!("{branch}@{{upstream}}"),
    ])
    .ok()?;
    server_branch(followed.trim().strip_prefix("refs/remotes/")?)
}

/// A branch's name for a command that takes any commit's: the whole one when a tag has the
/// same, which git would take instead.
fn branch_ref(name: &str) -> String {
    if !exists(&format!("refs/tags/{name}")) {
        return name.to_owned();
    }
    ["refs/heads/", "refs/remotes/"]
        .iter()
        .map(|place| format!("{place}{name}"))
        .find(|whole| exists(whole))
        .unwrap_or_else(|| name.to_owned())
}

/// Which server branch a branch follows (pulls from, pushes to), chosen from those there are.
fn follow(branch: Option<&str>, chosen: Option<&str>) -> CommandResult {
    let Some(branch) = branch else {
        return CommandResult::message(tr("Choose a branch first."));
    };
    if let Some(upstream) = chosen {
        return plain(&[
            "branch",
            &format!("--set-upstream-to=refs/remotes/{upstream}"),
            "--end-of-options",
            branch,
        ]);
    }
    let remote = git_ok(&[
        "for-each-ref",
        "--format=%(refname:lstrip=2)",
        "refs/remotes",
    ])
    .unwrap_or_default();
    let mut choices: Vec<String> = remote
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty() && !r.ends_with("/HEAD") && r.contains('/'))
        .map(str::to_owned)
        .collect();
    if choices.is_empty() {
        return CommandResult::message(tr(
            "The server has no branches here yet: fetch first, or push the branch.",
        ));
    }
    // The one of the same name first.
    choices.sort_by_key(|c| c.split_once('/').map(|(_, n)| n) != Some(branch));
    CommandResult::prompt(
        Prompt::line(
            tr_with("Server Branch for {branch}", &[("branch", branch)]),
            tr("Pull brings in its commits, and Push sends yours there."),
            tr("Follow"),
        )
        .field(chita_ext_sdk::Field::choice(
            "upstream",
            tr("Server branch"),
            choices.clone(),
            choices[0].clone(),
        )),
    )
}

/// Commits (oldest first) saved in the folder as patch files, as `git format-patch` writes
/// them: numbered, and for several `[PATCH 2/3]` in each subject, so `git am` takes them
/// in order.
fn save_patches(hashes: &[String]) -> CommandResult {
    if hashes.iter().any(|h| is_merge(h)) {
        return CommandResult::message(tr(
            "A merge has no patch of its own: save the commits it brought in instead.",
        ));
    }
    let count = hashes.len();
    let mut names = Vec::new();
    for (index, hash) in hashes.iter().enumerate() {
        // Byte for byte: the files' text may not be UTF-8.
        let args = settings::neutral(&[
            "log",
            "-1",
            "--format=email",
            "--stat",
            "--patch",
            "--binary",
            "--full-index",
            hash,
        ]);
        let bytes = match chita_ext_sdk::run_tool_bytes("git", &args) {
            Ok(out) if out.succeeded() && out.truncated => {
                return CommandResult::message(tr(
                    "That commit is too large to save as a patch from here.",
                ));
            }
            Ok(out) if out.succeeded() => out.bytes,
            Ok(out) => return failure(&out).into(),
            Err(reason) => return CommandResult::message(reason),
        };
        let bytes = if count > 1 {
            patches::numbered(&bytes, index + 1, count)
        } else {
            bytes
        };
        let subject = git_ok(&["log", "-1", "--format=%s", hash]).unwrap_or_default();
        let name = patches::file_name(index + 1, subject.trim());
        let name = match free_name(&bytes, |n| match n {
            1 => name.clone(),
            n => format!("{}-{n}.patch", name.trim_end_matches(".patch")),
        }) {
            Ok(name) => name,
            Err(reason) => return CommandResult::message(reason),
        };
        if let Err(reason) = chita_ext_sdk::write_file(&name, &bytes) {
            return CommandResult::message(reason);
        }
        names.push(name);
    }
    match names.as_slice() {
        [one] => CommandResult::message(tr_with("Saved as {file}.", &[("file", one)])),
        [first, .., last] => CommandResult::message(tr_with(
            "Saved {count} patches, {first} to {last}.",
            &[
                ("count", &count.to_string()),
                ("first", first),
                ("last", last),
            ],
        )),
        [] => CommandResult::nothing(),
    }
}

/// The first of `names` (1, 2, 3…, in the viewed folder) with no file there, or with one
/// that holds `bytes` already: what's saved never takes another file's place.
fn free_name(bytes: &[u8], names: impl Fn(usize) -> String) -> Result<String, String> {
    let first = names(1);
    let parent = first.rsplit_once('/').map_or(".", |(parent, _)| parent);
    let taken: HashSet<String> = chita_ext_sdk::list_folder(parent)?
        .into_iter()
        .map(|e| nfc::nfc(&e.name.to_lowercase()).into_owned())
        .collect();
    let free = |name: &String| {
        let leaf = name.rsplit('/').next().unwrap_or(name);
        !taken.contains(&*nfc::nfc(&leaf.to_lowercase()))
            || chita_ext_sdk::read_file(name).is_ok_and(|there| there == bytes)
    };
    Ok((1..).map(names).find(free).unwrap_or(first))
}

/// A patch file of the folder applied: as commits with their messages and authors when it
/// holds them (`git am`), else as changes to the files (`git apply`), nothing staged.
fn apply_patch_file(file: Option<&str>) -> CommandResult {
    let mut found: Vec<String> = chita_ext_sdk::list_folder(".")
        .map(|entries| {
            entries
                .into_iter()
                .filter(|e| !e.is_folder && patches::is_patch_name(&e.name))
                .map(|e| e.name)
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    let pasted = tr("Text I paste");
    // A series Save as Patch or format-patch wrote (0001-…, 0002-…), applied in order.
    let series: Vec<&String> = found.iter().filter(|n| patches::numbered_name(n)).collect();
    let all = tr_with(
        "All {count} numbered patches, in order",
        &[("count", &series.len().to_string())],
    );
    let Some(file) = file.filter(|f| !f.is_empty()) else {
        if found.is_empty() {
            return paste_patch_prompt();
        }
        let mut choices = found.clone();
        if series.len() > 1 {
            choices.insert(0, all);
        }
        choices.push(pasted);
        return CommandResult::prompt(
            Prompt::line(
                tr("Apply Patch"),
                tr("A patch made of commits (from Save as Patch, or git format-patch) adds them to the branch; a plain diff changes the files."),
                tr("Apply"),
            )
            .field(chita_ext_sdk::Field::choice("file", tr("Patch"), choices.clone(), choices[0].clone())),
        );
    };
    if file == pasted {
        return paste_patch_prompt();
    }
    if file == all && series.len() > 1 {
        let mut bytes = Vec::new();
        for name in &series {
            match chita_ext_sdk::read_file(name) {
                Ok(read) => bytes.extend(read),
                Err(reason) => return CommandResult::message(reason),
            }
            if !bytes.ends_with(b"\n") {
                bytes.push(b'\n');
            }
        }
        if !patches::holds_commits(&String::from_utf8_lossy(&bytes)) {
            return CommandResult::message(tr(
                "Only patches made of commits are applied together; apply plain diffs one at a time.",
            ));
        }
        return apply_patch_bytes(&bytes);
    }
    if !found.iter().any(|f| f == file) {
        return CommandResult::message(tr("Choose a patch in this folder."));
    }
    match chita_ext_sdk::read_file(file) {
        Ok(bytes) => apply_patch_bytes(&bytes),
        Err(reason) => CommandResult::message(reason),
    }
}

/// The editor a patch is pasted into, applied as Apply Patch applies a file.
fn paste_patch_prompt() -> CommandResult {
    CommandResult::prompt(
        Prompt::line(
            tr("Apply Pasted Patch"),
            tr("Paste a patch: one made of commits (from Save as Patch, or git format-patch) adds them to the branch; a plain diff changes the files."),
            tr("Apply"),
        )
        .editor("")
        .next("patch-paste"),
    )
}

/// A patch applied: as commits with their messages and authors when it holds them (`git
/// am`), else as changes to the files (`git apply`), nothing staged.
fn apply_patch_bytes(bytes: &[u8]) -> CommandResult {
    let text = String::from_utf8_lossy(bytes);
    let sided = std::str::from_utf8(bytes).ok().and_then(patch::with_sides);
    let bytes = sided.as_deref().map_or(bytes, str::as_bytes);
    let text = sided.as_deref().map_or(text, Into::into);
    if patch::is_bare(&text) {
        return CommandResult::message(tr(
            "That patch has no lines around its changes, so there\u{2019}s no telling where in the files they go. Make it with at least one (`git diff -U1`).",
        ));
    }
    let args: &[&str] = if patches::holds_commits(&text) {
        // With the user's `am.threeWay` git merges a patch that doesn't fit, over what it
        // ignores: what any of them writes is looked for first.
        let gone: HashSet<String> = patch::deleted(&text).into_iter().collect();
        let mut written: Vec<String> = patch::files(&text).into_iter().map(|(_, n)| n).collect();
        written.retain(|n| !gone.contains(n));
        if let Some(refused) = keep::refused(Ok(Writes::files(written))) {
            return refused.into();
        }
        &["am", "-q"]
    } else {
        // From a subfolder git leaves out what's outside it, without a word.
        match repo::prefix() {
            Ok(prefix) if patch::reaches_outside(&text, &prefix) => {
                return CommandResult::message(tr(
                    "That patch changes files outside this folder. Open the repository\u{2019}s top folder to apply it.",
                ));
            }
            Ok(_) => &["apply", "-"],
            Err(why) => return why.into(),
        }
    };
    let named = patch::files(&text).into_iter().flat_map(|(a, b)| [a, b]);
    let named: Vec<String> = named.collect();
    let files = repo::prefix().map(|prefix| in_folder(&named.join("\0"), &prefix));
    let files = match files.and_then(|names| patched::Files::now(names.unwrap_or_default())) {
        Ok(files) => files,
        Err(why) => return why.or_headline(tr("Nothing was applied")).into(),
    };
    let commits = args[0] == "am";
    match applied(args, bytes) {
        Ok(_) => {
            // It may take back what wasn't committed, or delete it: that's the patch.
            work::meant();
            CommandResult::nothing()
        }
        Err(out) if commits => {
            let why = failure(&out);
            if !unmerged() {
                files.missing_back();
            }
            why.into()
        }
        Err(out) => files.back(failure(&out), &out).into(),
    }
}

/// `bytes`, a patch, given to git with `args`: what it said, as an error when it failed or
/// didn't end.
fn applied(args: &[&str], bytes: &[u8]) -> Result<ToolOutput, ToolOutput> {
    match chita_ext_sdk::run_tool_with_input("git", args, bytes) {
        Ok(out) if out.succeeded() => Ok(out),
        Ok(out) => Err(out),
        Err(reason) => Err(ToolOutput {
            status: 1,
            stderr: reason,
            ..ToolOutput::default()
        }),
    }
}

/// Discards the changes to `names` that aren't staged: put away in a stash named after them
/// (kept a week, brought back by Undo Discard), which also takes them out of the working
/// tree. What's staged stays (`--keep-index`).
fn discard(names: &[String], targets: &[String]) -> CommandResult {
    match chosen(names, targets) {
        Ok(names) => discard_as(&discarded(targets), &names),
        Err(why) => CommandResult::message(why),
    }
}

/// What a discard's stash says was discarded: the first few names, or everything.
fn discarded(targets: &[String]) -> String {
    if targets.is_empty() {
        return DISCARD_EVERYTHING.to_owned();
    }
    let shown: Vec<&str> = targets
        .iter()
        .map(|t| t.trim_end_matches('/').rsplit('/').next().unwrap_or(t))
        .take(5)
        .collect();
    let mut text = shown.join(", ");
    if targets.len() > 5 {
        text.push_str(&format!(" and {} more", targets.len() - 5));
    }
    text
}

/// [`discard`], of `names`, kept as `what`.
fn discard_as(what: &str, names: &[String]) -> CommandResult {
    if unborn() {
        return CommandResult::message(tr(
            "Before the first commit there\u{2019}s nothing to go back to. Unstage, or move what you don\u{2019}t want to the Trash.",
        ));
    }
    let _ = expire_discards();
    match put_away(&format!("{DISCARD_PREFIX}{what}"), names) {
        Ok(true) => CommandResult::nothing(),
        Ok(false) => unchanged(names),
        Err(why) => why.into(),
    }
}

/// Why Discard had nothing to put away: what git leaves alone there, a submodule at another
/// commit or a repository of its own, or no change at all.
fn unchanged(names: &[String]) -> CommandResult {
    if let Ok(dropped) = dropped_in_place(names)
        && !dropped.is_empty()
    {
        return commit_dropped(&dropped).into();
    }
    let any = |args: &[&str]| listed_in_chunks(args, names).is_ok_and(|l| !l.is_empty());
    CommandResult::message(if any(&["diff", "--name-only", "-z", "HEAD"]) {
        tr(
            "Discard leaves submodules as they are: Update, in Worktrees, brings one back to its commit here.",
        )
    } else if any(&["ls-files", "-z", "--others", "--exclude-standard"]) {
        tr("Discard leaves a repository inside this one as it is.")
    } else {
        tr("Nothing there has changed.")
    })
}

/// Runs git once for every few hundred `names`, after `args`; stops at the first that fails.
fn in_chunks(args: &[&str], names: &[String]) -> Result<(), Trouble> {
    listed_in_chunks(args, names).map(|_| ())
}

/// [`in_chunks`], and what git said, one run after the other: all of it, or an error.
fn listed_in_chunks(args: &[&str], names: &[String]) -> Result<String, Trouble> {
    let mut listed = String::new();
    for chunk in names.chunks(200) {
        let mut all = args.to_vec();
        all.push("--");
        all.extend(chunk.iter().map(String::as_str));
        listed.push_str(&all_of(&all)?);
    }
    Ok(listed)
}

/// Git's output when it succeeded and nothing of it was cut, or why not: for a list that
/// something is decided on.
fn all_of(args: &[&str]) -> Result<String, Trouble> {
    match git(args) {
        Ok(out) if out.succeeded() && !out.truncated => Ok(out.stdout),
        Ok(out) if out.succeeded() => Err(tr("Too many changes to list them all here.").into()),
        Ok(out) => Err(failure(&out)),
        Err(reason) => Err(reason.into()),
    }
}

/// The most bytes of names `git stash push` is given: it passes them on, longer, to the git
/// it runs, and macOS takes a megabyte of arguments.
const STASH_NAMES: usize = 600_000;

/// Of `names` in the viewed folder, those the index hasn't any more while their files are still
/// there (Stop Tracking), or that only changed case, under both names: given names, git stops
/// halfway at them, the stash made and everything else staged.
fn dropped_in_place(names: &[String]) -> Result<Vec<String>, Trouble> {
    let staged = |filter: &str| -> Result<Vec<String>, Trouble> {
        let args = [&keep::NAMES[..], &["--relative", "--cached", filter]].concat();
        Ok(keep::each(&listed_in_chunks(&args, names)?))
    };
    let mut dropped = staged("--diff-filter=D")?;
    if dropped.is_empty() {
        return Ok(dropped);
    }
    let there = listed_in_chunks(&["ls-files", "-z", "--others"], &dropped)?;
    let there: HashSet<&str> = there.split('\0').collect();
    let added: HashMap<String, String> = staged("--diff-filter=A")?
        .into_iter()
        .map(|n| (keep::same(&n), n))
        .collect();
    let renamed: Vec<String> = dropped
        .iter()
        .filter_map(|n| added.get(&keep::same(n)).cloned())
        .collect();
    dropped.retain(|n| there.contains(n.as_str()) || added.contains_key(&keep::same(n)));
    dropped.extend(renamed);
    Ok(dropped)
}

/// What to do about [`dropped_in_place`] files that can't be put away.
fn commit_dropped(files: &[String]) -> Trouble {
    Trouble::titled(
        tr("Nothing was put away"),
        format!(
            "{}\n{}",
            tr("Commit what\u{2019}s staged of these files first:"),
            said::list(files)
        ),
        "",
    )
}

/// `git stash push` with `args`, of `names` in the viewed folder, all in one stash; an
/// error when they're more than git takes at once. Files it can't take by name
/// ([`dropped_in_place`]) go when everything does, from the top folder; else they stay as they
/// are, when the whole folder goes and what's staged stays. A repository of its own with no commit
/// yet, among untracked files, stops git after it made the stash and before it took anything
/// out of the work tree: it's left out, and that stash goes.
fn stash_push(args: &[&str], names: &[String], staged_stays: bool) -> Result<ToolOutput, Trouble> {
    let intended = Intended::aside()?;
    if let Some(refused) = keep::staged_replaced_refused(&intended) {
        return Err(refused);
    }
    let prefix = repo::prefix()?;
    let folder = names == ["."];
    let dropped = dropped_in_place(names)?;
    if !dropped.is_empty() && !staged_stays && folder && prefix.is_empty() {
        // Without names git takes everything, then goes back to the last commit.
        if let Some(refused) = keep::whole_stash_refused(&intended) {
            return Err(refused);
        }
        return pushed(&[&["stash", "push"], args].concat());
    }
    if !dropped.is_empty() && !(staged_stays && folder) {
        return Err(commit_dropped(&dropped));
    }
    let names = if dropped.is_empty() {
        stash_names(names)
    } else {
        // All the rest: left out of the folder, git would say one is ignored and stop.
        let mut rest = changed_by_name()?;
        rest.retain(|n| !dropped.contains(n));
        if rest.is_empty() {
            return Ok(ToolOutput {
                stdout: "No local changes to save\n".into(),
                ..Default::default()
            });
        }
        stash_names(&rest)
    };
    if names
        .iter()
        .map(|n| n.len() + prefix.len() + 48)
        .sum::<usize>()
        > STASH_NAMES
    {
        return Err(tr(
            "Git can\u{2019}t put that many files away at once: choose their folder, or fewer of them.",
        )
        .into());
    }
    let mut all = vec!["stash", "push"];
    all.extend(args);
    all.push("--");
    all.extend(names.iter().map(String::as_str));
    let push = |without: &[String]| {
        let exclude: Vec<String> = without.iter().map(|n| format!(":!./{n}")).collect();
        let mut all = all.clone();
        all.extend(exclude.iter().map(String::as_str));
        pushed(&all)
    };
    let mut without: Vec<String> = Vec::new();
    let mut out = push(&without)?;
    while !out.succeeded()
        && without.len() < 50
        && let Some(nested) = said::without_a_commit(&out.stderr, &prefix)
        && !without.contains(&nested)
    {
        without.push(nested);
        out = push(&without)?;
    }
    // One with commits stays too, but git makes a stash for it alone, with nothing in it.
    if out.succeeded()
        && out.stderr.contains("adding embedded git repository")
        && all_of(&["show", "--format=", "--name-only", "-z", "stash@{0}^3"])
            .is_ok_and(|names| names.is_empty())
        && all_of(&["diff", "--name-only", "-z", "stash@{0}^1", "stash@{0}"])
            .is_ok_and(|names| names.is_empty())
        && all_of(&["diff", "--name-only", "-z", "stash@{0}^1", "stash@{0}^2"])
            .is_ok_and(|names| names.is_empty())
    {
        let _ = git(&["stash", "drop", "-q", "stash@{0}"]);
        out.stdout = "No local changes to save\n".to_owned();
    }
    Ok(out)
}

/// Runs a `git stash push`. One that stops halfway leaves the stash it made already: it goes,
/// once everything in it is in place, put back where git had taken it out already.
fn pushed(args: &[&str]) -> Result<ToolOutput, Trouble> {
    let before = newest_stash();
    let dropped = keep::dropped();
    let out = git(args)?;
    if out.succeeded() {
        return Ok(out);
    }
    if let Some(made) = newest_stash().filter(|now| Some(now) != before.as_ref()) {
        if all_in_place("stash@{0}").unwrap_or(false) {
            let _ = git(&["stash", "drop", "-q", "stash@{0}"]);
        } else if let Some(note) = keep::back_from(&made, Some(&made), &dropped) {
            return Err(failure(&out).and(&note));
        }
    }
    Ok(out)
}

/// What's staged put away. Git makes the stash first, then takes it out of the files, which it
/// can't where they changed since on the same lines: that stash goes, and all is as it was.
fn stash_staged(note: &str) -> CommandResult {
    // With one only meant to be added, nothing could be kept.
    let _intended = match Intended::aside() {
        Ok(intended) => intended,
        Err(why) => return why.into(),
    };
    let (before, newest) = (keep::Before::now(), newest_stash());
    let out = match git(&["stash", "push", "--staged", &saying(note)]) {
        Ok(out) if out.succeeded() => return CommandResult::nothing(),
        Ok(out) => out,
        Err(reason) => return CommandResult::message(reason),
    };
    if let Some(made) = newest_stash().filter(|now| Some(now) != newest.as_ref()) {
        if before.holds() {
            let _ = git(&["stash", "drop", "-q", "stash@{0}"]);
        } else if let Some(note) = keep::back_from(&made, Some(&made), &HashSet::new()) {
            return failure(&out).and(&note).into();
        }
    }
    if let Some(note) = before.back() {
        return failure(&out).and(&note).into();
    }
    let since = keep::set_of(&["--cached"]).and_then(|staged| {
        let mut since = keep::names(&[])?;
        since.retain(|n| staged.contains(n));
        Ok(since)
    });
    match since {
        Ok(since) if !since.is_empty() && out.stderr.contains("patch does not apply") => Trouble {
            details: out.stderr,
            ..Trouble::titled(
                tr("Nothing was put away"),
                format!(
                    "{}\n{}",
                    tr("These files changed after they were staged. Stage them again first:"),
                    said::list(&since)
                ),
                "",
            )
        }
        .into(),
        _ => failure(&out).into(),
    }
}

/// Whether everything the stash at `place` holds is still where it was taken from: the
/// index, the files changed and the untracked ones.
fn all_in_place(place: &str) -> Result<bool, Trouble> {
    let index = format!("{place}^2");
    let prefix = repo::prefix()?;
    let here = |names: Vec<String>| in_folder(&names.join("\0"), &prefix);
    // What's staged too: git may have taken it out on the disk alone.
    let Some(changed) = here(keep::names(&[&format!("{place}^1"), place])?) else {
        return Ok(false);
    };
    if !keep::names(&["--cached", &index])?.is_empty()
        || !listed_in_chunks(&["diff", "--name-only", "-z", place], &changed)?.is_empty()
    {
        return Ok(false);
    }
    let third = format!("{place}^3");
    if keep::commit(&third).is_none() {
        return Ok(true);
    }
    let args = ["ls-tree", "-r", "--full-tree", "--name-only", "-z", &third];
    let Some(untracked) = here(keep::each(&all_of(&args)?)) else {
        return Ok(false);
    };
    // Git takes them out, and changes none.
    let there = listed_in_chunks(&["ls-files", "-z", "--others"], &untracked)?;
    let there: HashSet<&str> = there.split('\0').collect();
    Ok(untracked.iter().all(|n| there.contains(n.as_str())))
}

/// [`stash_push`], and what to tell the user of it.
fn stash(args: &[&str], names: &[String]) -> CommandResult {
    match stash_push(args, names, false) {
        Ok(out) if out.succeeded() && out.stdout.contains("No local changes") => unchanged(names),
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        Ok(out) => failure(&out).into(),
        Err(why) => why.into(),
    }
}

/// The setting that names the discard whose staged changes couldn't be put back, by its
/// stash: Undo Discard brings them back too.
const DISCARD_STOPPED: &str = "chita.discardStopped";

/// Paths git gave from the root, as names in the viewed folder (`prefix` below the root);
/// `None` when one of them is outside it.
fn in_folder(listed: &str, prefix: &str) -> Option<Vec<String>> {
    listed
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| below(p, prefix).map(str::to_owned))
        .collect()
}

/// A path git gave from the root, from the folder at `prefix`; `None` when it's outside it.
fn below<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix)
}

/// Puts the changes to `names` (in the viewed folder) away in a stash called `message`,
/// which takes them out of the working tree, then puts back what was staged, in the index
/// and the files: only what isn't staged goes. (`stash push --keep-index` would, but with
/// an untracked name among the names it stops halfway and the staged change is lost.)
/// False when there was nothing to put away.
fn put_away(message: &str, names: &[String]) -> Result<bool, Trouble> {
    put_away_with(&["-u"], message, names)
}

/// [`put_away`], with the files git ignores among `names` too when `what` is `--all`.
fn put_away_with(what: &[&str], message: &str, names: &[String]) -> Result<bool, Trouble> {
    let prefix = repo::prefix()?;
    // Both names of a staged rename: the old one's removal is staged too. Not knowing what's
    // staged, nothing is put away: it would go without coming back.
    let listed = listed_in_chunks(
        &["diff", "--cached", "--name-only", "--no-renames", "-z"],
        names,
    )?;
    let mut staged = in_folder(&listed, &prefix).unwrap_or_default();
    let message = saying(message);
    if !put_away_whole(&[what, &[message.as_str()]].concat(), names, true)? {
        return Ok(false);
    }
    let restored =
        keep::set_of(&["--relative", "--cached", "stash@{0}^2", "--"]).and_then(|taken| {
            // Not those left where they were, which git wouldn't find.
            staged.retain(|n| taken.contains(n));
            in_chunks(
                &["restore", "--source=stash@{0}^2", "--staged", "--worktree"],
                &staged,
            )
        });
    if let Err(why) = restored {
        if !message.starts_with(&saying(DISCARD_PREFIX)) {
            return Err(why.and(&tr(
                "Some files aren\u{2019}t staged any more. As they were staged, they\u{2019}re kept in a stash.",
            )));
        }
        if let Some(made) = newest_stash() {
            let _ = git(&["config", "--local", DISCARD_STOPPED, &made]);
        }
        return Err(why.and(&tr(
            "What was staged is in the stash too: Undo Discard brings everything back.",
        )));
    }
    Ok(true)
}

/// Puts the changes to `names` (in the viewed folder) away in a stash, made with `args`, what
/// is staged too (put back after, with `staged_stays`); false when there was nothing to.
fn put_away_whole(args: &[&str], names: &[String], staged_stays: bool) -> Result<bool, Trouble> {
    if names.is_empty() {
        // To git that's everything.
        return Ok(false);
    }
    let before = newest_stash();
    match stash_push(args, names, staged_stays)? {
        out if out.succeeded() => {}
        out if out.stdout.contains("No local changes")
            || out.stderr.contains("No local changes") =>
        {
            return Ok(false);
        }
        out => return Err(failure(&out)),
    }
    // With nothing to put away (and `-q`), git says nothing and makes no stash.
    Ok(newest_stash() != before)
}

/// A version of a file on a file's history screen: the commit, the file's name in the
/// viewed folder, and its path from the root at that commit (another before a rename).
struct Version {
    hash: String,
    name: String,
    then: Option<String>,
}

impl Version {
    /// From a row's id: `hash \u{1f} name [\u{1f} path then]`.
    fn of(id: &str) -> Option<Version> {
        let mut parts = id.split('\u{1f}');
        let hash = parts.next()?.to_owned();
        let name = parts.next()?.to_owned();
        let then = parts.next().filter(|p| !p.is_empty()).map(str::to_owned);
        Some(Version { hash, name, then })
    }

    fn short(&self) -> String {
        self.hash.chars().take(7).collect()
    }

    /// The path in the commit, from the root.
    fn path(&self) -> String {
        self.then.clone().unwrap_or_else(|| with_prefix(&self.name))
    }

    /// Whether the file had another path at that commit.
    fn renamed(&self) -> bool {
        self.then
            .as_ref()
            .is_some_and(|then| *then != with_prefix(&self.name))
    }
}

/// The setting that names the stash made before a version was restored, the version's commit
/// and its path there: Undo Discard takes that version, still as it was restored, for what
/// the restore left.
const RESTORED: &str = "chita.restored";

/// The folder that's where the file `name` goes, or the file where one of its folders does.
fn another_kind_at(name: &str) -> Result<Option<String>, Trouble> {
    let mut folder = String::new();
    let mut steps = name.split('/').peekable();
    while let Some(step) = steps.next() {
        let place = if folder.is_empty() { "." } else { &folder };
        let there = chita_ext_sdk::list_folder(place)?;
        let there = there
            .iter()
            .find(|e| keep::same(&e.name) == keep::same(step));
        let here = if folder.is_empty() {
            step.to_owned()
        } else {
            format!("{folder}/{step}")
        };
        match (there.map(|e| e.is_folder), steps.peek().is_some()) {
            (None, _) | (Some(false), false) => return Ok(None),
            (Some(true), false) => return Ok(Some(format!("{here}/"))),
            (Some(false), true) => return Ok(Some(here)),
            (Some(true), true) => folder = here,
        }
    }
    Ok(None)
}

/// Puts what's there now away before `v` is restored over it, also when git ignores it.
/// Whether there was anything git sees.
fn put_away_restoring(message: &str, v: &Version) -> Result<bool, Trouble> {
    let name = std::slice::from_ref(&v.name);
    let ignored = !listed_in_chunks(
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
        ],
        name,
    )?
    .is_empty();
    let what = if ignored { "--all" } else { "-u" };
    let kept = put_away_with(&[what], message, name)?;
    if kept && let Some(stash) = newest_stash() {
        git_ok(&[
            "config",
            "--local",
            RESTORED,
            &format!("{stash}\u{1f}{}\u{1f}{}", v.hash, v.path()),
        ])?;
    }
    Ok(kept)
}

/// Whether the file `name` is the version restored after `stash` was made, byte for byte.
fn still_restored(stash: &str, name: &str) -> bool {
    let Ok(set) = git_ok(&["config", "--local", "--get", RESTORED]) else {
        return false;
    };
    let mut parts = set.trim_end_matches('\n').split('\u{1f}');
    if parts.next() != Some(stash) {
        return false;
    }
    let (Some(hash), Some(path)) = (parts.next(), parts.next()) else {
        return false;
    };
    let version = Version {
        hash: hash.to_owned(),
        name: name.to_owned(),
        then: Some(path.to_owned()),
    };
    // The commit that deleted it: restored, it's gone.
    let there = all_of(&["ls-tree", "-z", "--full-tree", hash, "--", path]);
    if there.is_ok_and(|listed| listed.is_empty()) {
        return in_the_way(&[name.to_owned()]).is_ok_and(|there| !there);
    }
    // As git writes it out, where the repository changes line endings.
    match (chita_ext_sdk::read_file(name), version_file(&version)) {
        (Ok(now), Ok((then, false))) => {
            now == then
                || String::from_utf8_lossy(&now)
                    .replace("\r\n", "\n")
                    .as_bytes()
                    == then
        }
        _ => false,
    }
}

/// A version's contents, byte for byte, and whether it was too long to have whole.
fn version_bytes(v: &Version) -> Result<(Vec<u8>, bool), Trouble> {
    bytes_said(&["show", &format!("{}:{}", v.hash, v.path())])
}

/// The same as git writes it out under today's name: its line endings and encoding, and a
/// large file rather than its pointer.
fn version_file(v: &Version) -> Result<(Vec<u8>, bool), Trouble> {
    bytes_said(&[
        "cat-file",
        "--filters",
        &format!("--path={}", with_prefix(&v.name)),
        &format!("{}:{}", v.hash, v.path()),
    ])
}

fn bytes_said(args: &[&str]) -> Result<(Vec<u8>, bool), Trouble> {
    match chita_ext_sdk::run_tool_bytes("git", args) {
        Ok(out) if out.succeeded() => Ok((out.bytes, out.truncated)),
        Ok(out) => Err(failure(&out)),
        Err(reason) => Err(reason.into()),
    }
}

/// Text that may have been cut, with a line saying so when it was.
fn cut_note(mut text: String, cut: bool) -> String {
    if cut {
        text.push_str("\n\u{2026} ");
        text.push_str(&tr("(too long to show whole: the rest is cut)"));
        text.push('\n');
    }
    text
}

/// Chita moved or renamed items: the files git tracked among them are staged as renames,
/// and only that: each keeps in the index what it had there (edits not staged stay
/// unstaged), moved with a patch of renames alone. Nothing else in a moved folder is
/// staged: untracked files stay untracked.
fn track_moves(folder: Option<&str>, moves: &[chita_ext_sdk::Move]) {
    let Ok(prefix) = repo::prefix() else {
        return;
    };
    // Git's names are composed where it composes them (a Mac's own repositories): an item
    // the disk has decomposed is looked up, and named, as git has it.
    let composes = repo::Config::read().get("core.precomposeunicode") == Some("true");
    for m in moves {
        let pair = names(folder, &[m.from.clone(), m.to.clone()]);
        let [from, to] = pair.as_slice() else {
            continue;
        };
        let name = |n: &String| {
            if composes {
                nfc::nfc(n).into_owned()
            } else {
                n.clone()
            }
        };
        let (from, to) = (&name(from), &name(to));
        // In conflict, it stays so: moved in the index, it would count as resolved.
        if git_ok(&["ls-files", "-u", "-z", "--", from]).map_or(true, |found| !found.is_empty()) {
            continue;
        }
        // What the index has at the old path, a file or everything under a folder.
        let Ok(listed) = git_ok(&["ls-files", "-z", "--", from]) else {
            continue;
        };
        let mut olds = Vec::new();
        let mut news = Vec::new();
        for old in listed.split('\0').filter(|p| !p.is_empty()) {
            let Some(rest) = old.strip_prefix(from.as_str()) else {
                continue;
            };
            if !(rest.is_empty() || rest.starts_with('/')) {
                continue;
            }
            olds.push(old.to_owned());
            news.push(format!("{to}{rest}"));
        }
        // A few hundred names a run.
        for (olds, news) in olds.chunks(200).zip(news.chunks(200)) {
            let renames: Vec<(String, String)> = olds
                .iter()
                .zip(news)
                .map(|(old, new)| (format!("{prefix}{old}"), format!("{prefix}{new}")))
                .collect();
            let moved = chita_ext_sdk::run_tool_with_input(
                "git",
                &["apply", "--cached", "-"],
                renames_patch(&renames).as_bytes(),
            )
            .is_ok_and(|out| out.succeeded());
            // The index doesn't have them as it should (the new name taken already): staged
            // as they are on disk. Not over what was staged and edited since.
            let both = [olds, news].concat();
            let differs = |more: &[&str]| {
                let listed = listed_in_chunks(&[&keep::NAMES[..], more].concat(), &both);
                listed.map(|l| keep::each(&l).into_iter().collect::<HashSet<_>>())
            };
            let as_they_are = || -> Result<bool, Trouble> {
                let staged = differs(&["--cached"])?;
                Ok(differs(&["--diff-filter=d"])?.is_disjoint(&staged))
            };
            if !moved && as_they_are().unwrap_or(false) {
                let mut args = vec!["add", "-A", "--"];
                args.extend(olds.iter().map(String::as_str));
                args.extend(news.iter().map(String::as_str));
                let _ = git(&args);
            }
        }
    }
}

/// A patch that only renames (paths from the repository's root): `git apply --cached`
/// moves each index entry, contents and mode as they are.
pub fn renames_patch(renames: &[(String, String)]) -> String {
    let mut out = String::new();
    for (old, new) in renames {
        out.push_str(&format!(
            "diff --git {} {}\nsimilarity index 100%\nrename from {}\nrename to {}\n",
            patch::quoted("a/", old),
            patch::quoted("b/", new),
            patch::quoted("", old),
            patch::quoted("", new)
        ));
    }
    out
}

/// Brings back what Discard put away last.
///
/// The files come back from the stash's own commits, not by merging it (what was staged
/// stayed, and a merge of the rest over it would conflict): the contents of those that had
/// changes not staged, then the untracked ones. Only what was discarded: what was staged
/// then, here or elsewhere, has gone on since. And only when those files are as Discard left
/// them, the index's version and the file; otherwise, or when that can't be told, nothing is
/// touched and the stash stays, as it does until everything is back.
fn undo_discard() -> CommandResult {
    let Some(stash) = expire_discards().into_iter().find(Stash::is_discard) else {
        return CommandResult::message(tr("Nothing was discarded lately."));
    };
    let place = Stash::place(&stash.id).0.to_owned();
    let Err(why) = bring_back(&stash, &place) else {
        // The same stash still, and everything in it is back.
        if let Ok(place) = stash_at(&stash.id) {
            let _ = git(&["stash", "drop", "-q", &place]);
        }
        work::meant();
        return CommandResult::nothing();
    };
    why.and(&tr_with(
        "The discarded changes are still in the stash {stash}.",
        &[("stash", &place)],
    ))
    .into()
}

/// [`undo_discard`], of `stash`, at `place` in the list: an error is why nothing was touched,
/// or why not everything came back.
fn bring_back(stash: &Stash, place: &str) -> Result<(), Trouble> {
    let prefix = repo::prefix()?;
    let here = |listed: String| {
        in_folder(&listed, &prefix).ok_or_else(|| {
            Trouble::from(tr(
                "Open the repository\u{2019}s top folder to undo this discard: it reaches outside this folder.",
            ))
        })
    };
    let (base, index) = (format!("{place}^1"), format!("{place}^2"));
    let untracked = format!("{place}^3");
    let names = |more: &[&str]| all_of(&[&keep::NAMES, more].concat());
    let hash = Stash::place(&stash.id).1;
    let restored = |n: &String| still_restored(hash, n);
    let mut changed = here(names(&[&index, place])?)?;
    // A version restored took the place of what was staged too, which stayed in the index.
    for path in keep::each(&names(&[&base, place])?) {
        let name = below(&path, &prefix).map(str::to_owned);
        changed.extend(name.filter(|n| !changed.contains(n) && restored(n)));
    }
    let new = if stash.untracked.is_some() {
        here(all_of(&[
            "ls-tree",
            "-r",
            "--full-tree",
            "--name-only",
            "-z",
            &untracked,
        ])?)?
    } else {
        Vec::new()
    };
    // Moving the branch put away what was staged too. Else it stayed, unless that failed: then
    // it's in the stash alone.
    let branch_moved = stash.subject.contains(" before moving to ");
    let stopped = git_ok(&["config", "--get", DISCARD_STOPPED]).is_ok_and(|at| at.trim() == hash);
    // Which of `names` aren't as they were in `commit`: in the index, or the files against it.
    let differ = |commit: Option<&str>, names: &[String]| -> Result<HashSet<String>, Trouble> {
        let mut args = keep::NAMES.to_vec();
        if let Some(commit) = commit {
            args.extend(["--cached", commit]);
        }
        Ok(here(listed_in_chunks(&args, names)?)?.into_iter().collect())
    };
    let changed_since = || {
        Trouble::from(tr(
            "Those files changed since they were discarded, so they were left as they are.",
        ))
    };
    let mut lost = Vec::new();
    if branch_moved || stopped {
        let listed = names(&[&base, &index])?;
        let staged: Vec<String> = listed
            .split('\0')
            .filter_map(|p| below(p, &prefix))
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        // Those the index has as the commit did, and the files too: taken, not put back.
        // Staged already, it's there.
        let (moved, edited) = (differ(Some(&base), &staged)?, differ(None, &staged)?);
        let missing = differ(Some(&index), &staged)?;
        lost = staged;
        lost.retain(|n| missing.contains(n));
        if lost.iter().any(|n| moved.contains(n) || edited.contains(n)) {
            return Err(changed_since());
        }
        // New files: nothing is to be in their place, but one that only changes case.
        let indexed = listed_in_chunks(&["ls-files", "-z", "--cached"], &lost)?;
        let indexed: HashSet<&str> = indexed.split('\0').collect();
        let added: Vec<String> = lost
            .iter()
            .filter(|n| !indexed.contains(n.as_str()))
            .filter(|n| {
                !lost
                    .iter()
                    .any(|l| l != *n && keep::same(l) == keep::same(n))
            })
            .cloned()
            .collect();
        if in_the_way(&added)? {
            return Err(there_again());
        }
    }
    let taken: HashSet<&String> = lost.iter().collect();
    let moved = differ(Some(&index), &changed)?;
    if !keep::hidden(&changed)?.is_empty() {
        return Err(changed_since());
    }
    if moved.iter().any(|n| !taken.contains(n)) || !differ(None, &changed)?.iter().all(restored) {
        return Err(changed_since());
    }
    // Tracked or not, ignored or not: anything at those paths, or where their folders go.
    // But the version restored in their place, or after moving the branch the commit's own,
    // unchanged: both are in the repository.
    let kept_by_git = |names: &[String]| -> Result<bool, Trouble> {
        if names.iter().all(restored) {
            return Ok(true);
        }
        if !branch_moved {
            return Ok(false);
        }
        let tracked = listed_in_chunks(&["ls-files", "-z", "--cached"], names)?;
        let tracked: HashSet<&str> = tracked.split('\0').collect();
        Ok(names.iter().all(|n| tracked.contains(n.as_str()))
            && differ(None, names)?.is_empty()
            && differ(Some("HEAD"), names)?.is_empty())
    };
    // What goes again makes room for the rest: a file discarded with a folder in its place. Its
    // deletion isn't in the stash when that folder was there: the files git has where folders
    // go, unchanged since.
    let leaves: HashSet<String> = {
        let args = [&keep::NAMES[..], &["--diff-filter=D", &index, place]].concat();
        let mut leaves: HashSet<String> = here(listed_in_chunks(&args, &changed)?)?
            .into_iter()
            .collect();
        let folders: HashSet<&str> = new.iter().flat_map(|n| folders_of(n)).collect();
        let folders: Vec<String> = folders.into_iter().map(str::to_owned).collect();
        let files = listed_in_chunks(&["ls-files", "-z", "--cached"], &folders)?;
        let mut files: Vec<String> = keep::each(&files);
        files.retain(|n| folders.contains(n));
        let edited = differ(None, &files)?;
        leaves.extend(files.into_iter().filter(|n| !edited.contains(n)));
        leaves
    };
    let (there, gone): (Vec<String>, Vec<String>) = {
        let listed = listed_in_chunks(&["ls-files", "-z", "--cached", "--others"], &new)?;
        let listed: HashSet<&str> = listed.split('\0').collect();
        new.iter()
            .cloned()
            .partition(|n| listed.contains(n.as_str()))
    };
    let gone = making_room(gone, &leaves)?;
    if (!there.is_empty() && !kept_by_git(&there)?) || in_the_way(&gone)? {
        return Err(there_again());
    }
    let restore = |from: &str, to: &[&str], names: &[String]| {
        let source = format!("--source={from}");
        in_chunks(&[&["restore", source.as_str()][..], to].concat(), names)
    };
    restore(&index, &["--staged", "--worktree"], &lost)?;
    restore(place, &["--worktree"], &changed)?;
    restore(&untracked, &["--worktree"], &new)
}

/// The folders `name` is in, the nearest first.
fn folders_of(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(name.rsplit_once('/'), |(folder, _)| folder.rsplit_once('/'))
        .map(|(folder, _)| folder)
}

/// `names` without those that only files in `leaves`, which go first, are in the way of: one
/// where a folder of theirs goes, or all that's in a folder they're named as.
fn making_room(mut names: Vec<String>, leaves: &HashSet<String>) -> Result<Vec<String>, Trouble> {
    if leaves.is_empty() {
        return Ok(names);
    }
    let mut free = HashSet::new();
    for name in &names {
        let under_one = folders_of(name).any(|folder| leaves.contains(folder));
        let inside = format!("{name}/");
        if under_one || leaves.iter().any(|l| l.starts_with(&inside)) {
            let args = ["ls-files", "-z", "--cached", "--others"];
            let there = listed_in_chunks(&args, std::slice::from_ref(name))?;
            if keep::each(&there).iter().all(|n| leaves.contains(n)) {
                free.insert(name.clone());
            }
        }
    }
    names.retain(|n| !free.contains(n));
    Ok(names)
}

fn there_again() -> Trouble {
    tr("Some of the discarded files are there again, so nothing was brought back.").into()
}

/// Whether something is where `names` (in the viewed folder) or the folders they're in would
/// go, as the disk has it: names in another case or form are the same file there, and git
/// would write over it.
fn in_the_way(names: &[String]) -> Result<bool, Trouble> {
    let mut folders: HashMap<String, HashMap<String, bool>> = HashMap::new();
    for name in names {
        let mut folder = String::new();
        let mut steps = name.split('/').peekable();
        while let Some(step) = steps.next() {
            if !folders.contains_key(&folder) {
                let place = if folder.is_empty() { "." } else { &folder };
                let listed = chita_ext_sdk::list_folder(place)?;
                folders.insert(
                    folder.clone(),
                    listed
                        .into_iter()
                        .map(|e| (keep::same(&e.name), e.is_folder))
                        .collect(),
                );
            }
            match folders[&folder].get(&keep::same(step)) {
                None => break,
                Some(true) if steps.peek().is_some() => {
                    if !folder.is_empty() {
                        folder.push('/');
                    }
                    folder.push_str(step);
                }
                Some(_) => return Ok(true),
            }
        }
    }
    Ok(false)
}

/// Commit…: the name and address first when the repository has none, then the message.
fn commit(input: Option<&str>) -> CommandResult {
    match input {
        None => {
            if let Some(prompt) = identity_missing() {
                return CommandResult::prompt(prompt);
            }
            CommandResult::prompt(
                Prompt::line(tr("Commit"), tr("Commits what is staged."), tr("Commit"))
                    .placeholder(tr("What changed, and why")),
            )
        }
        Some(message) => {
            if let Some(prompt) = identity_missing() {
                return CommandResult::prompt(prompt);
            }
            if let Some(problem) = commit_style().check(message) {
                return CommandResult::prompt(
                    Prompt::line(tr("Commit"), problem, tr("Commit"))
                        .placeholder(tr("What changed, and why"))
                        .editor(message),
                );
            }
            // Made: the header's last commit and the emptied lists say so, no alert.
            committed(&["commit", &saying(message)])
        }
    }
}

/// Commits with `args`. A merge ends with it, and what git had put aside for it comes back: what
/// was staged of that is staged again, as Continue does.
fn committed(args: &[&str]) -> CommandResult {
    let staged = abort::merged_over(InProgress::Merge);
    match git(args) {
        Ok(out) if out.succeeded() => came_back(&out)
            .or_else(|| staged.and_then(Staged::back).map(CommandResult::message))
            .unwrap_or_else(|| with_hooks_note(String::new(), &out))
            .clearing_input(),
        Ok(out) => abort::with_put_aside(failure(&out)).into(),
        Err(reason) => abort::with_put_aside(Trouble::plain(reason)).into(),
    }
}

/// The commit template the repository names (`commit.template`), without its comment
/// lines, when it's a file in the repository and the viewed folder is its top.
fn commit_template(config: &repo::Config, prefix: &str) -> Option<String> {
    let path = config.get("commit.template")?.trim();
    if !prefix.is_empty()
        || path.is_empty()
        || path.starts_with('/')
        || path.starts_with('~')
        || path.split('/').any(|p| p == "..")
    {
        return None;
    }
    let text = chita_ext_sdk::read_file(path).ok()?;
    let text: Vec<&str> = std::str::from_utf8(&text)
        .ok()?
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect();
    let text = text.join("\n").trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Commit With…: the message, and who wrote it (another author, people who wrote it with
/// you), a Signed-off-by line, or a commit with nothing staged.
fn commit_with(fields: &std::collections::BTreeMap<String, String>) -> CommandResult {
    if let Some(prompt) = identity_missing() {
        return CommandResult::prompt(prompt);
    }
    if fields.is_empty() {
        let prefix = repository().map(|(_, p)| p).unwrap_or_default();
        return CommandResult::prompt(
            Prompt::line(
                tr("Commit With"),
                tr("Commits what is staged, with what else you choose."),
                tr("Commit"),
            )
            .field(chita_ext_sdk::Field::editor(
                "message",
                tr("Message"),
                commit_template(&repo::Config::read(), &prefix).unwrap_or_default(),
            ))
            .field(
                chita_ext_sdk::Field::text("author", tr("Author"), "")
                    .placeholder(tr("You, or Name <email>")),
            )
            .field(
                chita_ext_sdk::Field::text("coauthors", tr("Written with"), "")
                    .placeholder(tr("Name <email>, Name <email>")),
            )
            .field(chita_ext_sdk::Field::toggle(
                "signoff",
                tr("Add Signed-off-by with your name"),
                false,
            ))
            .field(chita_ext_sdk::Field::toggle(
                "empty",
                tr("Commit even with nothing staged"),
                false,
            )),
        );
    }
    let field = |id: &str| fields.get(id).map(|v| v.trim()).unwrap_or("");
    let message = field("message");
    if message.is_empty() {
        return CommandResult::message(tr("Write a message first."));
    }
    if let Some(problem) = commit_style().check(message) {
        return CommandResult::message(problem);
    }
    let person = |who: &str| -> Result<String, String> {
        let ok =
            who.contains('<') && who.ends_with('>') && !who.starts_with('<') && !who.contains('\n');
        if ok {
            Ok(who.to_owned())
        } else {
            Err(tr_with(
                "{person} isn\u{2019}t a name with an email address, as Name <email>.",
                &[("person", who)],
            ))
        }
    };
    let mut args: Vec<String> = vec!["commit".into(), saying(message)];
    if !field("author").is_empty() {
        match person(field("author")) {
            Ok(who) => args.push(format!("--author={who}")),
            Err(why) => return CommandResult::message(why),
        }
    }
    for who in field("coauthors")
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
    {
        match person(who) {
            Ok(who) => args.push(format!("--trailer=Co-authored-by: {who}")),
            Err(why) => return CommandResult::message(why),
        }
    }
    if field("signoff") == "true" {
        args.push("--signoff".into());
    }
    if field("empty") == "true" {
        args.push("--allow-empty".into());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    committed(&args)
}

/// A name relative to the viewed folder, as a path from the repository's root.
pub fn with_prefix(name: &str) -> String {
    match git_ok(&["rev-parse", "--show-prefix"]) {
        Ok(prefix) => format!("{}{name}", prefix.trim()),
        Err(_) => name.to_owned(),
    }
}

/// How Pull brings the upstream in.
fn pull_style() -> PullStyle {
    pull_style_in(&repo::Config::read())
}

/// How Pull brings the upstream in, as `config` says.
fn pull_style_in(config: &repo::Config) -> PullStyle {
    PullStyle::parse(
        config.get("pull.rebase").unwrap_or_default(),
        config.get("pull.ff").unwrap_or_default(),
    )
}

/// The commit message convention the repository asks for.
fn commit_style() -> CommitStyle {
    commit_style_in(&repo::Config::read())
}

/// The commit message convention `config` asks for.
fn commit_style_in(config: &repo::Config) -> CommitStyle {
    config
        .get("chita.commits")
        .map(CommitStyle::parse)
        .unwrap_or_default()
}

/// Before a push (`git push …` as it will run), the large files Git LFS keeps that it
/// refers to: Git LFS's own hook would send them, and a repository's hooks don't run for
/// extensions unless the user allowed them. `None`: nothing to send, or sent; go on.
pub fn send_large_files(push: &[&str]) -> Option<CommandResult> {
    if push.contains(&"--delete") || push.contains(&"-d") || !large::uses_lfs(true, None) {
        return None;
    }
    let positional: Vec<&str> = push
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .copied()
        .collect();
    let checked_out = || match current_branch() {
        Some(branch) if branch != "(detached)" => Some(branch),
        _ => None,
    };
    let (remote, refs): (String, Vec<String>) = match positional.split_first() {
        Some((remote, refs)) if !refs.is_empty() => (
            (*remote).to_owned(),
            refs.iter()
                .map(|r| {
                    r.split(':')
                        .next()
                        .unwrap_or(r)
                        .trim_start_matches('+')
                        .to_owned()
                })
                .filter(|r| !r.is_empty())
                .collect(),
        ),
        Some((remote, _)) => ((*remote).to_owned(), vec![checked_out()?]),
        None => (push_remote(), vec![checked_out()?]),
    };
    let mut args = vec!["lfs", "push", remote.as_str()];
    args.extend(refs.iter().map(String::as_str));
    match git(&args) {
        // No Git LFS: nothing it keeps changed here either.
        Ok(out) if out.succeeded() || lfs::missing(&out.stderr) => None,
        Ok(out) => Some(failure(&out).into()),
        Err(reason) => Some(CommandResult::message(reason)),
    }
}

/// Downloads the large files Git LFS keeps: all of them, or those `include` names.
fn download_large_files(include: Option<&str>) -> CommandResult {
    let mut args = vec!["lfs", "pull"];
    args.extend(include);
    match git(&args) {
        Ok(out) if lfs::missing(&out.stderr) => CommandResult::message(lfs::State::Missing.help()),
        // Downloaded, but left as pointers: git doesn't run Git LFS.
        Ok(out)
            if format!("{}{}", out.stdout, out.stderr)
                .contains("Git LFS is not installed for this repository") =>
        {
            CommandResult::message(lfs::State::NotSetUp.help())
        }
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Has Git LFS keep the selected files' kinds, in the folder's `.gitattributes`.
fn keep_with_lfs(names: &[String]) -> CommandResult {
    let mut kinds: Vec<String> = names.iter().filter_map(|n| lfs::kind(n)).collect();
    kinds.sort();
    kinds.dedup();
    if kinds.is_empty() {
        return CommandResult::message(tr(
            "Choose files whose names end in an extension, such as .psd, first.",
        ));
    }
    if git(&["lfs", "version"]).is_ok_and(|out| lfs::missing(&out.stderr)) {
        return CommandResult::message(lfs::State::Missing.help());
    }
    let mut text = match bytes_of(".gitattributes") {
        Ok(contents) => contents,
        Err(reason) => return CommandResult::message(reason),
    };
    let mut changed = false;
    for kind in &kinds {
        if let Some(kept) = lfs::keep(&text, kind) {
            text = kept;
            changed = true;
        }
    }
    if changed && let Err(reason) = chita_ext_sdk::write_file(".gitattributes", &text) {
        return CommandResult::message(reason);
    }
    // What's committed already stays as it is until its next commit.
    let mut args = vec!["ls-files", "--"];
    args.extend(names.iter().map(String::as_str));
    let committed = git_ok(&args).is_ok_and(|out| !out.trim().is_empty());
    if !committed {
        return CommandResult::nothing();
    }
    let patterns: Vec<String> = kinds.iter().map(|k| format!("`*.{k}`")).collect();
    CommandResult {
        markdown: true,
        ..CommandResult::message(tr_with(
            "Git LFS keeps {kinds} files from their next commit on. The versions already committed stay in the history as they are.",
            &[("kinds", &said::listed(&patterns))],
        ))
    }
}

/// Pushes; a branch with no upstream yet gets one on origin.
fn push() -> CommandResult {
    if let Some(stopped) = send_large_files(&["push"]) {
        return stopped;
    }
    match git(&["push"]) {
        Ok(out) if !out.succeeded() && out.stderr.contains("has no upstream branch") => {
            let branch = repository()
                .and_then(|(s, _)| s.branch.map(|b| b.head))
                .unwrap_or_default();
            if branch.is_empty() || branch == "(detached)" {
                return failure(&out).into();
            }
            let remote = push_remote();
            let branch = branch_ref(&branch);
            if let Some(stopped) = send_large_files(&["push", "-u", &remote, &branch]) {
                return stopped;
            }
            reach_now(&["push", "-u", &remote, &branch])
        }
        Ok(out) if out.succeeded() => reach_said(&out),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// How often Fetch may run on its own, in minutes (0: never), as Branches › Conventions offers it.
pub const FETCH_EVERY: [u32; 4] = [0, 5, 15, 60];

/// Every how many minutes the repository fetches on its own (`chita.fetchEvery`), if it does.
pub fn fetch_every(config: &repo::Config) -> Option<u32> {
    config
        .get("chita.fetchevery")
        .and_then(|m| m.trim().parse().ok())
        .filter(|m| FETCH_EVERY.contains(m) && *m > 0)
}

/// The servers the repository names, by name.
/// Renames a server, with its branches here; git stops halfway where it can't write.
pub fn rename_server(old: &str, new: &str) -> Result<(), Trouble> {
    let Err(why) = git_ok(&["remote", "rename", "--", old, new]) else {
        return Ok(());
    };
    let now = remote_names();
    Err(
        if now.iter().any(|n| n == new) && !now.iter().any(|n| n == old) {
            why.and(&tr_with(
            "The server is called {new} now, but branches may still follow it as {old}. Once git can write there, rename it back, then again.",
            &[("new", new), ("old", old)],
        ))
        } else {
            why
        },
    )
}

fn remote_names() -> Vec<String> {
    git_ok(&["remote"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Push To…: the branch checked out sent to a server and a branch there chosen in a form,
/// followed from then on if asked, with the tags of what it sends if asked.
fn push_to(argument: &CommandArgument) -> CommandResult {
    let Some(branch) = current_branch() else {
        return CommandResult::message(tr("Not on a branch."));
    };
    let remotes = remote_names();
    if remotes.is_empty() {
        return CommandResult::message(tr(
            "This repository has no server yet: add one in Branches \u{203A} Servers.",
        ));
    }
    let field = |id: &str| argument.fields.get(id).map(|v| v.trim()).unwrap_or("");
    if argument.fields.is_empty() {
        let followed = followed_by("");
        let follows = followed.is_some();
        let (remote, name) = followed.unwrap_or_else(|| (push_remote(), branch.clone()));
        return CommandResult::prompt(
            Prompt::line(
                tr("Push To"),
                tr_with(
                    "Sends {branch} to a branch on a server.",
                    &[("branch", &branch)],
                ),
                tr("Push"),
            )
            .field(chita_ext_sdk::Field::choice(
                "remote",
                tr("Server"),
                remotes,
                remote,
            ))
            .field(chita_ext_sdk::Field::text(
                "name",
                tr("Branch on the server"),
                name,
            ))
            .field(chita_ext_sdk::Field::toggle(
                "follow",
                tr("Follow it: Pull and Push use it from now on"),
                !follows,
            ))
            .field(chita_ext_sdk::Field::toggle(
                "tags",
                tr("Send the tags of these commits too"),
                false,
            )),
        );
    }
    let remote = field("remote");
    if !remotes.iter().any(|r| r == remote) {
        return CommandResult::message(tr("Choose one of the repository\u{2019}s servers."));
    }
    let name = match plain_name(field("name")) {
        Ok(name) => name,
        Err(why) => return CommandResult::message(why),
    };
    let refspec = format!("refs/heads/{branch}:refs/heads/{name}");
    let mut args = vec!["push"];
    if field("follow") == "true" {
        args.push("--set-upstream");
    }
    if field("tags") == "true" {
        args.push("--follow-tags");
    }
    args.extend([remote, refspec.as_str()]);
    reach(&args)
}

/// Merge into the branch checked out the way the form says: git's own (moved forward when
/// it can be), always a merge commit, squashed into changes to commit, or only moved forward.
fn merge_with(name: &str, how: Option<&str>) -> CommandResult {
    let whole = branch_ref(name);
    let current = current_branch().unwrap_or_default();
    let ways = [
        ("ff", tr("A merge commit only when needed")),
        ("no-ff", tr("Always a merge commit")),
        ("squash", tr("All of it as one change, to commit")),
        ("ff-only", tr("Only if it just moves forward")),
    ];
    let Some(how) = how else {
        let mut message = tr("Choose how its commits come in.");
        if let Some(files) = would_conflict("HEAD", &whole, None) {
            message.push(' ');
            message.push_str(&conflicts_said(&files));
        }
        return CommandResult::prompt(
            Prompt::line(
                tr_with(
                    "Merge {branch} into {current}",
                    &[("branch", name), ("current", &current)],
                ),
                message,
                tr("Merge"),
            )
            .field(chita_ext_sdk::Field::choice(
                "how",
                tr("How"),
                ways.iter().map(|(_, title)| title.clone()).collect(),
                ways[0].1.clone(),
            )),
        );
    };
    let option = ways
        .iter()
        .find(|(id, title)| *id == how || *title == how)
        .map(|(id, _)| *id)
        .unwrap_or("ff");
    let flag = format!("--{option}");
    let mut args = vec!["--no-edit", "--no-stat", flag.as_str()];
    if option == "squash" {
        // There's no merge to end: what the user's settings have git put aside for it
        // (`merge.autoStash`) would come back only with some other command.
        args.push("--no-autostash");
    }
    match merge(&args, &whole) {
        Ok(out) if out.succeeded() && option == "squash" => CommandResult::alert(
            tr("Ready to commit"),
            tr_with(
                "Everything {branch} changed is staged in Changes, as one change: commit it when it\u{2019}s right.",
                &[("branch", &chita_ext_sdk::markdown_escape(name))],
            ),
        ),
        Ok(out) if out.succeeded() => came_back(&out).unwrap_or_else(CommandResult::nothing),
        // Nothing is in progress then, and what's resolved still has to be committed.
        Ok(out) if option == "squash" => match said::read(&out.stderr, &out.stdout, out.status) {
            conflicts if matches!(conflicts.kind, said::Kind::Conflicts { .. }) => conflicts.into(),
            _ => failure(&out).into(),
        },
        Ok(out) => failure(&out).into(),
        Err(refused) => refused.into(),
    }
}

/// New Tag…: a name, and a message (an annotated tag, with who made it and when) or none
/// (a lightweight one, a name for the commit alone); sent to the server too if asked.
fn new_tag(at: Option<&str>, fields: &std::collections::BTreeMap<String, String>) -> CommandResult {
    if fields.is_empty() {
        return CommandResult::prompt(
            Prompt::line(
                tr("New Tag"),
                if at.is_some() {
                    tr("On this commit.")
                } else {
                    tr("On the current commit.")
                },
                tr("Tag"),
            )
            .field(chita_ext_sdk::Field::text("name", tr("Name"), "").placeholder("v1.0"))
            .field(
                chita_ext_sdk::Field::text("message", tr("Message"), "")
                    .placeholder(tr("What it marks (optional)")),
            )
            .field(chita_ext_sdk::Field::toggle(
                "light",
                tr("Lightweight: only a name, no message, author or date"),
                false,
            ))
            .field(chita_ext_sdk::Field::toggle(
                "push",
                tr("Push it to the server"),
                false,
            )),
        );
    }
    let field = |id: &str| fields.get(id).map(|v| v.trim()).unwrap_or("");
    let name = match plain_name(field("name")) {
        Ok(name) => name,
        Err(why) => return CommandResult::message(why),
    };
    let message = if field("message").is_empty() {
        name
    } else {
        field("message")
    };
    let message = saying(message);
    let mut args = vec!["tag"];
    if field("light") != "true" {
        args.extend(["-a", &message]);
    }
    args.extend(["--end-of-options", name]);
    if let Some(hash) = at {
        args.push(hash);
    }
    match plain(&args) {
        done if done == CommandResult::nothing() && field("push") == "true" => {
            let (server, tag) = (push_remote(), format!("refs/tags/{name}"));
            let args = ["push", &server, &tag];
            if let Some(stopped) = send_large_files(&args) {
                return stopped;
            }
            let why = match git(&args) {
                Ok(out) if out.succeeded() => return reach_said(&out),
                Ok(out) => failure(&out),
                Err(reason) => Trouble::plain(reason),
            };
            why.and(&tr_with(
                "The tag {name} is made, but not pushed.",
                &[("name", name)],
            ))
            .into()
        }
        other => other,
    }
}

/// Brings the branch checked out up to date with another: the server's latest of it,
/// merged in, or the branch rebased onto it where Pull rebases.
/// `agreed`: to what the question said a rebase leaves out.
fn update_from(base: &str, agreed: bool) -> CommandResult {
    // The server it's on: the one the branch follows, else where pushes go, else any.
    let follows = followed_by(base).map(|(remote, _)| remote);
    let server = follows
        .into_iter()
        .chain(std::iter::once(push_remote()))
        .chain(remote_names())
        .find(|remote| {
            git(&[
                "rev-parse",
                "-q",
                "--verify",
                &format!("refs/remotes/{remote}/{base}"),
            ])
            .is_ok_and(|out| out.succeeded())
        });
    let mut from = base.to_owned();
    if let Some(server) = server {
        // Its branch here too: in a clone of one branch, git would leave it as it was.
        let spec = format!("+refs/heads/{base}:refs/remotes/{server}/{base}");
        match git(&["fetch", &server, &spec]) {
            Ok(out) if out.succeeded() => from = format!("refs/remotes/{server}/{base}"),
            Ok(out) => return failure(&out).into(),
            Err(reason) => return CommandResult::message(reason),
        }
    }
    let (out, done) = match pull_style() {
        PullStyle::Rebase => {
            if !agreed {
                match merges_left_out(&from, tr("Rebase")) {
                    Ok(None) => {}
                    Ok(Some(prompt)) => return CommandResult::prompt(prompt),
                    Err(why) => return why.into(),
                }
            }
            match rebase_onto(&from) {
                Ok(brought) => brought,
                Err(why) => return why.into(),
            }
        }
        PullStyle::Merge | PullStyle::FastForwardOnly => {
            match merge(&["--no-edit", "--no-stat"], &from) {
                Ok(out) if out.succeeded() => {
                    let done = came_back(&out).unwrap_or_else(CommandResult::nothing);
                    (out, done)
                }
                Ok(out) => return failure(&out).into(),
                Err(refused) => return refused.into(),
            }
        }
    };
    if done == CommandResult::nothing() && out.stdout.contains("up to date") {
        return CommandResult::alert(
            tr("Nothing to bring in"),
            tr_with(
                "This branch already has everything in {branch}.",
                &[("branch", &chita_ext_sdk::markdown_escape(&from))],
            ),
        );
    }
    done
}

/// The branch checked out, if any.
fn current_branch() -> Option<String> {
    repository()
        .and_then(|(s, _)| s.branch.map(|b| b.head))
        .filter(|b| !b.is_empty() && b != "(detached)")
}

/// The flow's conventions from the repository's configuration.
fn conventions() -> Conventions {
    let configured = git_ok(&["config", "--get-regexp", "^gitflow\\."]).unwrap_or_default();
    let here = |name: &&str| exists(&format!("refs/heads/{name}"));
    let main = ["main", "master"];
    let main = main
        .iter()
        .copied()
        .find(here)
        .or_else(|| main.into_iter().find(|name| on_server(name).is_some()));
    Conventions::parse(&configured, main.unwrap_or("main"))
}

/// Writes the flow's conventions into the repository, and makes the develop branch when
/// it's missing.
fn flow_setup() -> CommandResult {
    let c = conventions();
    for (key, value) in c.settings() {
        if let Err(reason) = git_ok(&["config", "--local", key, &value]) {
            return reason.into();
        }
    }
    if exists(&format!("refs/heads/{}", c.develop)) {
        return CommandResult::nothing();
    }
    // The server's when it has one, else from the main branch.
    let (follow, from) = match on_server(&c.develop) {
        Some(server) => ("--track=direct", server),
        None => ("--no-track", branch_or_server(&c.master)),
    };
    plain(&["branch", follow, "--end-of-options", &c.develop, &from])
}

/// A row in place of those that couldn't be read, saying why.
fn unread(id: &str, why: &Trouble) -> chita_ext_sdk::ScreenRow {
    let (title, rest) = match &why.headline {
        Some(headline) => (headline, why.text.as_str()),
        None => (&why.text, ""),
    };
    chita_ext_sdk::ScreenRow::new(id, title.as_str())
        .subtitle(rest)
        .symbol("exclamationmark.triangle", "orange")
}

/// The branch `name`, or the server's when it's only there.
fn branch_or_server(name: &str) -> String {
    let here = format!("refs/heads/{name}");
    if exists(&here) {
        here
    } else {
        on_server(name).unwrap_or(here)
    }
}

fn flow_start(kind: Kind, name: &str) -> CommandResult {
    let c = conventions();
    let branch = format!("{}{}", kind.prefix(&c), name);
    let from = branch_or_server(kind.base(&c));
    switch(&["--no-track", "-c", &branch, "--end-of-options", &from])
}

/// Finishes a flow branch: a feature merges into develop; a release or a hotfix merges
/// into master, is tagged, and merges into develop; the branch goes.
fn flow_finish(name: &str) -> CommandResult {
    let c = conventions();
    let Some((kind, short)) = c.kind_of(name) else {
        return CommandResult::message(tr_with(
            "{branch} isn\u{2019}t a feature, release or hotfix branch.",
            &[("branch", name)],
        ));
    };
    // What to say of changes put aside by a merge that came back otherwise than they were.
    let told = RefCell::new(None);
    let ended =
        |out: Result<ToolOutput, Trouble>, args: &[&str]| -> Result<(), Box<CommandResult>> {
            match out {
                Ok(out) if out.succeeded() => match came_back(&out) {
                    // The next branch can't be checked out over them.
                    Some(mut conflicts) if unmerged() => {
                        let rest = tr_with(
                            "{branch} isn\u{2019}t finished yet: choose Finish again after that.",
                            &[("branch", &chita_ext_sdk::markdown_escape(name))],
                        );
                        conflicts.message =
                            Some([conflicts.message.unwrap_or_default(), rest].join("\n\n"));
                        Err(conflicts.into())
                    }
                    said => {
                        if said.is_some() {
                            told.replace(said);
                        }
                        Ok(())
                    }
                },
                Ok(out) => Err(Box::new(CommandResult::message(format!(
                    "{}\n\n{}",
                    failure(&out),
                    tr_with("Stopped at git {command}.", &[("command", &args.join(" "))])
                )))),
                Err(why) => Err(Box::new(why.into())),
            }
        };
    let step = |args: &[&str]| ended(git(args).map_err(Trouble::from), args);
    let go = |to: &str| ended(switched_to(to).map(|done| done.out), &["switch", to]);
    // The branch, whatever tag has its name.
    let whole = |branch: &str| format!("refs/heads/{branch}");
    let bring = |branch: &str, into: &str| {
        let mut args = vec!["--no-ff", "--no-edit", "--no-stat"];
        // Whole, git says it so in the commit's message too.
        let said = saying(&format!("Merge branch '{branch}' into {into}"));
        let named = whole(branch);
        let from = if exists(&format!("refs/tags/{branch}")) {
            args.push(&said);
            &named
        } else {
            branch
        };
        ended(merge(&args, from), &["merge", branch])
    };
    // Its own base (git-flow-next keeps one per branch), else its kind's.
    let into = c.finish_into(name, kind).to_owned();
    let result = (|| -> Result<(), Box<CommandResult>> {
        match kind {
            Kind::Feature => {
                go(&into)?;
                bring(name, &into)?;
            }
            Kind::Release | Kind::Hotfix => {
                let tag = format!("{}{}", c.versiontag, short);
                go(&into)?;
                bring(name, &into)?;
                // Made already when this was stopped by a conflict after it.
                let named = format!("refs/tags/{tag}");
                let tagged = exists(&named)
                    && is_ancestor(&whole(name), &named)
                    && is_ancestor(&named, &whole(&into));
                if !tagged {
                    step(&["tag", "-a", &saying(&tag), "--end-of-options", &tag])?;
                }
                if into != c.develop {
                    go(&c.develop)?;
                    bring(&into, &c.develop)?;
                }
            }
        }
        // Git goes by what's on the server, where its last commits may not be yet: they're
        // in the branch it went into.
        let merged = is_ancestor(&whole(name), &whole(&into));
        let delete = if merged { "-D" } else { "-d" };
        step(&["branch", delete, "--end-of-options", name])?;
        // Its base goes with it, as git-flow-next forgets it.
        if c.base_of(name).is_some() {
            let _ = git(&[
                "config",
                "--local",
                "--unset",
                &format!("gitflow.branch.{name}.base"),
            ]);
        }
        Ok(())
    })();
    match result {
        Ok(()) => told.into_inner().unwrap_or_else(CommandResult::nothing),
        Err(stopped) => *stopped,
    }
}

/// Amend…: the last commit again with a new message (what's staged goes in too).
/// `of`: the commit whose message was shown to change; another one now keeps its own.
fn amend(of: Option<&str>, input: Option<&str>) -> CommandResult {
    if let (Some(of), Some(_)) = (of, input)
        && !git_ok(&["rev-parse", "HEAD"]).is_ok_and(|head| head.trim() == of)
    {
        return CommandResult::message(tr("The last commit changed since: choose Amend again."));
    }
    match input {
        None => {
            // The whole message, body and all: the editor keeps its lines.
            let last = git_ok(&["log", "-1", "--format=%H%n%B"]).unwrap_or_default();
            let (hash, last) = last.split_once('\n').unwrap_or_default();
            CommandResult::prompt(
                Prompt::line(
                    tr("Amend"),
                    tr("Replaces the last commit with its message changed and what\u{2019}s staged added. Not for commits already pushed."),
                    tr("Amend"),
                )
                .placeholder(tr("The message"))
                .editor(last.trim_end())
                .next(format!("amend:{hash}")),
            )
        }
        Some(message) => match git(&["commit", "--amend", &saying(message)]) {
            Ok(out) if out.succeeded() => with_hooks_note(String::new(), &out).clearing_input(),
            Ok(out) => commit_failure(&out),
            Err(reason) => CommandResult::message(reason),
        },
    }
}

/// The prompt for what the repository lacks about the user, when it lacks something.
fn identity_missing() -> Option<Prompt> {
    let missing =
        |key: &str| git(&["config", "--get", key]).is_ok_and(|out| out.stdout.trim().is_empty());
    if missing("user.name") {
        Some(
            Prompt::line(
                tr("Your name for commits"),
                tr("This repository doesn\u{2019}t know who commits. The name goes into every commit you make here."),
                tr("Next"),
            )
            .placeholder(tr("Name Surname"))
            .next("identity-name"),
        )
    } else if missing("user.email") {
        Some(
            Prompt::line(
                tr("Your email for commits"),
                tr("The address goes into every commit you make here."),
                tr("Save"),
            )
            .placeholder("you@example.com")
            .next("identity-email"),
        )
    } else {
        None
    }
}

/// Sets `key` for the repository from the prompt's answer, then goes on to `then`.
fn identity(key: &str, input: Option<&str>, then: &str) -> CommandResult {
    let Some(value) = input.map(str::trim).filter(|v| !v.is_empty()) else {
        return CommandResult::nothing();
    };
    // A value that reads as an option never reaches git as one.
    if value.starts_with('-') || value.contains('\n') {
        return CommandResult::message(tr_with(
            "\u{201C}{value}\u{201D} can\u{2019}t be a {setting}.",
            &[("value", value), ("setting", key)],
        ));
    }
    if let Err(reason) = git_ok(&["config", "--local", key, value]) {
        return reason.into();
    }
    match identity_missing() {
        Some(prompt) => CommandResult::prompt(prompt),
        None => match then {
            "commit" => commit(None),
            _ => CommandResult::nothing(),
        },
    }
}

/// Which side of Changes rows are on: staged rows show what's staged, unstaged rows what
/// isn't (new files whole), a mix everything since the last commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Staged,
    Unstaged,
    Both,
}

fn side(rows: &[String]) -> Side {
    let staged = rows.iter().filter(|r| r.starts_with(STAGED_ROW)).count();
    if staged == 0 {
        Side::Unstaged
    } else if staged == rows.len() {
        Side::Staged
    } else {
        Side::Both
    }
}

/// What Changes shows beside the rows selected: the diff of files on their side, a stash's
/// diff, nothing for a mix.
fn diff(folder: Option<&str>, revision: u64, targets: &[String], side: Side) -> CommandResult {
    let Some(first) = targets.first() else {
        return CommandResult::nothing();
    };
    let options = diff_options(folder, revision);
    // A file in a stash: what the stash holds of it.
    if let Some((place, untracked, path)) = Stash::file_of(first) {
        let prefix = repository().map(|(_, p)| p).unwrap_or_default();
        let Some(name) = path.strip_prefix(prefix.as_str()) else {
            return CommandResult::message(tr(
                "Some of those aren\u{2019}t in this folder. Open the folder they\u{2019}re in to act on them.",
            ));
        };
        let text = if untracked {
            git_ok(&[
                "show",
                "--relative",
                "--format=",
                &format!("{place}^3"),
                "--",
                name,
            ])
        } else {
            let parent = format!("{place}^1");
            git_ok(
                &[
                    &["diff", "--relative"][..],
                    &options.diff_flags(),
                    &[&parent, place, "--", name],
                ]
                .concat(),
            )
        };
        let parent = format!("{place}^1");
        return match text {
            Ok(text) if untracked => shown_diff(name.to_owned(), text),
            Ok(text) => with_sources(
                shown_diff(name.to_owned(), text.clone()),
                &text,
                Whole::Commit(&parent),
                Whole::Commit(place),
                true,
            ),
            Err(reason) => reason.into(),
        };
    }
    if first.starts_with("stash@") {
        let place = Stash::place(first).0;
        // Titled as its row is ("Pinning, half done"), not stash@{0}.
        let title = repo::stashes()
            .into_iter()
            .find(|s| s.id == *first)
            .map_or_else(|| place.to_owned(), |s| s.title());
        let parent = format!("{place}^1");
        let untracked = format!("{place}^3");
        let kept = git_ok(&[&["diff"][..], &options.diff_flags(), &[&parent, place]].concat())
            .and_then(|text| {
                if git_ok(&["rev-parse", "-q", "--verify", &untracked]).is_err() {
                    return Ok(text);
                }
                git_ok(&["show", "--format=", &untracked]).map(|new| text + &new)
            });
        return match kept {
            Ok(text) => with_sources(
                CommandResult::diff(title, text.clone()),
                &text,
                Whole::Commit(&parent),
                Whole::Commit(place),
                false,
            ),
            Err(reason) => reason.into(),
        };
    }
    let names = names(folder, targets);
    if names.is_empty() {
        return CommandResult::nothing();
    }
    let title = if names.len() == 1 {
        names[0].clone()
    } else {
        tr_with("{count} files", &[("count", &names.len().to_string())])
    };
    // Names relative to the folder, as `names` are (git's are from the root otherwise).
    let flags = options.diff_flags();
    // A staged rename's old name too, so its diff is the rename (and what changed with it),
    // not a whole new file.
    let renamed_from = match side {
        Side::Unstaged => Vec::new(),
        _ => renamed_from(&names),
    };
    let cut = std::cell::Cell::new(false);
    // Why git gave no diff, and whether what it gave has bytes that aren't UTF-8: Chita
    // reads a mark in their place, and a part sent back would put it in the file.
    let trouble = RefCell::new(None);
    let other_bytes = std::cell::Cell::new(false);
    // Whether a program made something else of the files: lines sent back would be its.
    let converted = std::cell::Cell::new(false);
    let run = |args: &[&str], with_old: bool| -> Option<String> {
        let mut all = args[..1].to_vec();
        all.extend(flags.iter().copied());
        all.extend_from_slice(&args[1..]);
        all.extend(names.iter().map(String::as_str));
        if with_old {
            all.extend(renamed_from.iter().map(String::as_str));
        }
        match git(&all) {
            Ok(out) if out.succeeded() => {
                cut.set(cut.get() || out.truncated);
                if out.stdout.contains(char::REPLACEMENT_CHARACTER) && !is_utf8(&all) {
                    other_bytes.set(true);
                }
                if options.converts {
                    all.insert(1, "--no-textconv");
                    let own = git_ok(&all);
                    converted.set(converted.get() || own.ok().as_ref() != Some(&out.stdout));
                }
                Some(out.stdout)
            }
            Ok(out) => {
                trouble.replace(Some(failure(&out)));
                None
            }
            Err(reason) => {
                trouble.replace(Some(reason.into()));
                None
            }
        }
    };
    let cached = || run(&["diff", "--relative", "--cached", "--"], true).unwrap_or_default();
    // A diff whose lines can be sent back, unless they wouldn't be the file's own.
    let in_parts = |shown: CommandResult, actions: Vec<PatchAction>| {
        if options.whitespace || shown.diff.is_none() {
            return shown;
        }
        let why = if other_bytes.get() {
            not_utf8()
        } else if converted.get() {
            tr(
                "Your git settings have a program convert this for showing, so lines can\u{2019}t be staged or discarded on their own. Stage or discard the whole file.",
            )
        } else {
            return actions.into_iter().fold(shown, CommandResult::patch_action);
        };
        CommandResult {
            diff: shown.diff.map(|diff| format!("{why}\n{diff}")),
            ..shown
        }
    };
    let failed = |text: &str| text.is_empty().then(|| trouble.take()).flatten();
    let mut text = match side {
        Side::Staged => {
            let text = cached();
            if let Some(why) = failed(&text) {
                return why.into();
            }
            // Part of a change can't be staged or taken back: no actions on it.
            if let Some(start) = cut_diff(&text, cut.get()) {
                return CommandResult::diff(title, cut_note(start.to_owned(), true));
            }
            let shown = shown_diff(title, text.clone());
            let shown = with_sources(shown, &text, Whole::Commit("HEAD"), Whole::Index, true);
            let shown = match names.as_slice() {
                [name] => with_pictures(shown, name, Whole::Commit("HEAD"), Whole::Index),
                _ => shown,
            };
            return in_parts(
                shown,
                vec![
                    PatchAction::new("unstage-patch", tr("Unstage Change"), tr("Unstage Lines"))
                        .symbol("minus.circle")
                        .reversed(),
                ],
            );
        }
        // What isn't staged yet: the files against what's staged.
        Side::Unstaged => run(&["diff", "--relative", "--"], false).unwrap_or_default(),
        // Everything since the last commit, staged or not (before the first commit, what's
        // staged).
        Side::Both => run(&["diff", "--relative", "HEAD", "--"], true).unwrap_or_else(cached),
    };
    if let Some(why) = failed(&text) {
        return why.into();
    }
    // Untracked files whole, as git shows a new file.
    let found = names_in_diff(&text);
    let missing: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !found.contains(&*nfc::nfc(name)))
        .collect();
    if !missing.is_empty() {
        let mut args = vec!["ls-files", "-z", "--others", "--"];
        args.extend(missing.iter().copied());
        let untracked = git_ok(&args).unwrap_or_default();
        let untracked: HashSet<_> = untracked.split('\0').map(nfc::nfc).collect();
        // Where git keeps which files are executable.
        let modes = repo::Config::read().get("core.filemode") != Some("false");
        for name in missing
            .into_iter()
            .filter(|n| untracked.contains(&nfc::nfc(n)))
        {
            if text.len() > DIFF_BYTES {
                break;
            }
            if let Ok(bytes) = chita_ext_sdk::read_file_start(name, DIFF_BYTES as u64 + 1) {
                cut.set(cut.get() || bytes.len() > DIFF_BYTES);
                if !bytes.contains(&0) && std::str::from_utf8(&bytes).is_err() {
                    other_bytes.set(true);
                }
                let runs = modes && executable(name);
                text.push_str(&patch::new_file(name, &bytes, runs));
            }
        }
    }
    if let Some(start) = cut_diff(&text, cut.get()) {
        return CommandResult::diff(title, cut_note(start.to_owned(), true));
    }
    let old = match side {
        Side::Unstaged => Whole::Index,
        _ => Whole::Commit("HEAD"),
    };
    let shown = with_sources(
        shown_diff(title, text.clone()),
        &text,
        old,
        Whole::Files,
        true,
    );
    let shown = match names.as_slice() {
        [name] => with_pictures(shown, name, old, Whole::Files),
        _ => shown,
    };
    match side {
        // Part of what isn't staged: staged, or discarded.
        Side::Unstaged => in_parts(
            shown,
            vec![
                PatchAction::new("stage-patch", tr("Stage Change"), tr("Stage Lines"))
                    .symbol("plus.circle"),
                PatchAction::new("discard-patch", tr("Discard Change"), tr("Discard Lines"))
                    .symbol("arrow.uturn.backward")
                    .destructive(tr(
                        "Discard these changes? Unlike Discard, nothing is kept to bring them back.",
                    ))
                    .reversed(),
            ],
        ),
        _ => shown,
    }
}

/// Why lines of a file aren't staged, unstaged or discarded on their own.
fn not_utf8() -> String {
    tr(
        "This isn\u{2019}t UTF-8 text: stage, unstage or discard the whole file. Its lines on their own would come out changed.",
    )
}

/// Whether what git says to `args` is UTF-8, asked byte for byte.
fn is_utf8(args: &[&str]) -> bool {
    let args = as_names(args);
    let args: Vec<&str> = args.iter().map(|a| &**a).collect();
    chita_ext_sdk::run_tool_bytes("git", &settings::neutral(&args))
        .is_ok_and(|out| out.succeeded() && std::str::from_utf8(&out.bytes).is_ok())
}

/// Whether a diff has `name`'s changes: a file of it is called that, after or before.
pub fn in_diff(text: &str, name: &str) -> bool {
    names_in_diff(text).contains(&*nfc::nfc(name))
}

/// The names (composed) of every file in a diff, before and after.
fn names_in_diff(text: &str) -> HashSet<String> {
    patch::files(text)
        .into_iter()
        .flat_map(|(before, after)| [before, after])
        .map(|name| nfc::nfc(&name).into_owned())
        .collect()
}

/// The old names (from the viewed folder) of the staged renames among `names`: what's staged
/// against the last commit, the files themselves not looked at.
fn renamed_from(names: &[String]) -> Vec<String> {
    let listed = git_ok(&[
        "diff",
        "--cached",
        "--relative",
        "-M",
        "--diff-filter=R",
        "--name-status",
        "-z",
    ])
    .unwrap_or_default();
    renames(&listed)
        .into_iter()
        .filter(|(_, new)| names.iter().any(|n| nfc::nfc(new) == nfc::nfc(n)))
        .map(|(old, _)| old)
        .collect()
}

/// `git diff --name-status -z` with renames alone: the old name and the new of each.
fn renames(listed: &str) -> Vec<(String, String)> {
    let mut fields = listed.split('\0');
    let mut renames = Vec::new();
    while let Some(code) = fields.next() {
        if !code.starts_with('R') {
            continue;
        }
        let (Some(old), Some(new)) = (fields.next(), fields.next()) else {
            break;
        };
        renames.push((old.to_owned(), new.to_owned()));
    }
    renames
}

/// How diffs are shown, as Changes' and History's Diff menu sets it for the repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffOptions {
    /// Changes of spaces alone aren't shown (`-w`); lines can't be staged then, since the
    /// diff no longer says what the file holds.
    pub whitespace: bool,
    /// Twelve lines around each change instead of three.
    pub context: bool,
    /// The user has another program show differences ([`settings::another_program`]).
    pub other: bool,
    /// The user wants no lines around changes (`diff.context`), which git finds the place
    /// of part of one by.
    bare: bool,
    /// Some files may be shown converted to something else (`diff.<name>.textconv`).
    converts: bool,
}

impl DiffOptions {
    pub fn read(config: &repo::Config) -> DiffOptions {
        DiffOptions {
            whitespace: config.get("chita.diffwhitespace") == Some("true"),
            context: config.get("chita.diffcontext") == Some("more"),
            other: settings::another_program(config.keys()),
            bare: config.get("diff.context").map(str::trim) == Some("0"),
            converts: config
                .keys()
                .any(|k| k.starts_with("diff.") && k.ends_with(".textconv")),
        }
    }

    /// What git diff and git show are given for them.
    pub fn flags(self) -> Vec<&'static str> {
        let mut flags = Vec::new();
        if self.whitespace {
            flags.push("-w");
        }
        if self.context {
            flags.push("-U12");
        } else if self.bare {
            flags.push("-U1");
        }
        flags
    }

    /// What git diff is given for them: no other program's words in place of a diff either
    /// (`git show` and `git log` never ask one).
    pub fn diff_flags(self) -> Vec<&'static str> {
        let mut flags = self.flags();
        if self.other {
            flags.push("--no-ext-diff");
        }
        flags
    }

    /// The toolbar's Diff menu.
    pub fn menu(self) -> chita_ext_sdk::Action {
        chita_ext_sdk::Action::new("diff-options", tr("Diff"))
            .symbol("slider.horizontal.3")
            .menu(vec![
                chita_ext_sdk::Action::new("diff-whitespace", tr("Ignore Changes in Spaces"))
                    .checked(self.whitespace),
                chita_ext_sdk::Action::new("diff-context", tr("More Lines Around Changes"))
                    .checked(self.context),
            ])
    }
}

/// A setting of the repository (`key` in lowercase, as git lists it), from what's kept of it.
fn repository_config(folder: Option<&str>, revision: u64, key: &str) -> Option<String> {
    repo::refs(folder, revision)
        .ok()
        .and_then(|r| r.config().get(key).map(str::to_owned))
}

/// The diff options of the folder's repository, from what's kept of it: the files aren't
/// looked at.
fn diff_options(folder: Option<&str>, revision: u64) -> DiffOptions {
    repo::refs(folder, revision)
        .map(|r| DiffOptions::read(r.config()))
        .unwrap_or_default()
}

/// Whether a file's name says it's a picture Chita can show.
pub fn is_picture(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".heic", ".heif", ".webp", ".tif", ".tiff", ".bmp",
        ".ico", ".icns", ".pdf",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// A file as git has it (`spec`: `HEAD:./name`, `:./name`), byte for byte; none when git
/// hasn't it or it's larger than Chita takes.
fn blob(spec: &str) -> Option<Vec<u8>> {
    let out = chita_ext_sdk::run_tool_bytes("git", &["show", spec]).ok()?;
    (out.succeeded() && !out.truncated && out.bytes.len() <= chita_ext_sdk::VERSION_BYTES)
        .then_some(out.bytes)
}

/// `result` with the picture before and after, when `name` (relative to the viewed folder)
/// is one: `old` and `new` say where each side is read from.
fn with_pictures(mut result: CommandResult, name: &str, old: Whole, new: Whole) -> CommandResult {
    if !is_picture(name) {
        return result;
    }
    let read = |side: Whole| -> Option<Vec<u8>> {
        match side {
            Whole::Files => chita_ext_sdk::read_file(name)
                .ok()
                .filter(|b| b.len() <= chita_ext_sdk::VERSION_BYTES),
            Whole::Index => blob(&format!(":./{name}")),
            Whole::Commit(rev) => blob(&format!("{rev}:./{name}")),
        }
    };
    if let Some(bytes) = read(old) {
        result = result.with_picture(chita_ext_sdk::Picture::new(tr("Before"), &bytes));
    }
    if let Some(bytes) = read(new) {
        result = result.with_picture(chita_ext_sdk::Picture::new(tr("After"), &bytes));
    }
    result
}

/// Open in Compare App: a changed file's version before (what's staged, or the last
/// commit's for a staged row) and after (the file, or what's staged), in the user's app.
fn open_compare(folder: Option<&str>, target: &str, staged: bool) -> CommandResult {
    let target = target.strip_prefix(STAGED_ROW).unwrap_or(target);
    let names = names(folder, std::slice::from_ref(&target.to_owned()));
    let Some(name) = names.first() else {
        return CommandResult::message(tr("Choose a changed file first."));
    };
    let path = target;
    let file = name.rsplit('/').next().unwrap_or(name);
    let (before, label) = if staged {
        (blob(&format!("HEAD:./{name}")), tr("Last Commit"))
    } else {
        (
            blob(&format!(":./{name}")).or_else(|| blob(&format!("HEAD:./{name}"))),
            tr("Staged"),
        )
    };
    let Some(before) = before else {
        return CommandResult::message(tr(
            "It\u{2019}s a new file: there\u{2019}s no earlier version to compare it with.",
        ));
    };
    let right = if staged {
        match blob(&format!(":./{name}")) {
            Some(bytes) => chita_ext_sdk::Version::bytes(tr("Staged"), file, &bytes),
            None => {
                return CommandResult::message(tr("That file is too large to compare from here."));
            }
        }
    } else {
        chita_ext_sdk::Version::file(tr("Now"), path)
    };
    CommandResult::compare(chita_ext_sdk::Compare {
        left: chita_ext_sdk::Version::bytes(label, file, &before),
        right,
        base: None,
        merged: String::new(),
    })
}

/// Merge in Compare App: a conflicted file's two sides and what both came from, merged by
/// the user's app into the file.
fn open_merge(folder: Option<&str>, target: &str) -> CommandResult {
    let names = names(folder, std::slice::from_ref(&target.to_owned()));
    let Some(name) = names.first() else {
        return CommandResult::message(tr("Choose a conflicted file first."));
    };
    let file = name.rsplit('/').next().unwrap_or(name);
    let side = |stage: u8, label: String| {
        blob(&format!(":{stage}:./{name}")).map(|b| chita_ext_sdk::Version::bytes(label, file, &b))
    };
    let (Some(left), Some(right)) = (side(2, tr("Current")), side(3, tr("Incoming"))) else {
        return CommandResult::message(tr(
            "One side took the file away: keep the current or the incoming version instead.",
        ));
    };
    CommandResult::compare(chita_ext_sdk::Compare {
        left,
        right,
        base: side(1, tr("Common")),
        merged: target.to_owned(),
    })
}

/// Where a side of a diff is read from, whole.
#[derive(Debug, Clone, Copy)]
enum Whole<'a> {
    Commit(&'a str),
    /// What's staged.
    Index,
    /// The files as they are.
    Files,
}

/// The most files of one diff given whole, and the largest side given.
const SOURCE_FILES: usize = 10;
const SOURCE_BYTES: usize = 1 << 20;

/// The longest diff of files shown in Changes: more is cut, and said so. Past this it's
/// generated text or data, which costs seconds to pass on and draw.
const DIFF_BYTES: usize = 2 << 20;

/// `text` up to the last whole line within [`DIFF_BYTES`], or `None` when it's all there
/// (`cut`: git said more than Chita kept).
fn cut_diff(text: &str, cut: bool) -> Option<&str> {
    if !cut && text.len() <= DIFF_BYTES {
        return None;
    }
    let mut end = text.len().min(DIFF_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(&text[..text[..end].rfind('\n').map_or(0, |at| at + 1)])
}

/// `result` with the whole text, before and after, of the files whose lines `text` (a
/// diff) changes, so Chita colors their code as a whole: names relative to the viewed
/// folder (`relative`, as `diff --relative` gives them) or to the repository's root.
fn with_sources(
    mut result: CommandResult,
    text: &str,
    old: Whole,
    new: Whole,
    relative: bool,
) -> CommandResult {
    if result.diff.is_none() || text.len() > SOURCE_BYTES {
        return result;
    }
    let read = |version: Whole, name: &str| -> Option<String> {
        let path = if relative {
            format!("./{name}")
        } else {
            name.to_owned()
        };
        let text = match version {
            Whole::Files if relative => {
                let most = SOURCE_BYTES as u64 + 1;
                String::from_utf8(chita_ext_sdk::read_file_start(name, most).ok()?).ok()?
            }
            Whole::Files => return None,
            Whole::Index => shown_whole(&format!(":{path}"))?,
            Whole::Commit(rev) => shown_whole(&format!("{rev}:{path}"))?,
        };
        (text.len() <= SOURCE_BYTES && !text.contains('\0')).then_some(text)
    };
    for (before, after) in changed_files(text).into_iter().take(SOURCE_FILES) {
        // The file as it is now is the cheap one to look at. Too large, the one before is
        // too, or nearly (what went is in `text`): git isn't asked for it.
        let Some(new) = read(new, &after) else {
            continue;
        };
        result = result.with_source(DiffSource {
            old: read(old, &before),
            new: Some(new),
            file: after,
        });
    }
    result
}

/// A blob as git has it, whole (not when the tool's output was cut).
fn shown_whole(spec: &str) -> Option<String> {
    let out = git(&["show", spec]).ok().filter(ToolOutput::succeeded)?;
    (!out.truncated).then_some(out.stdout)
}

/// The files of a diff whose lines changed (not new, deleted or binary ones), with their
/// names before and after.
pub fn changed_files(diff: &str) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut current: Option<(String, String, bool)> = None;
    let done = |current: &mut Option<(String, String, bool)>, files: &mut Vec<(String, String)>| {
        if let Some((before, after, true)) = current.take() {
            files.push((before, after));
        }
    };
    let mut in_header = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            done(&mut current, &mut files);
            in_header = true;
            current = patch::names(rest).map(|(a, b)| (a, b, false));
            continue;
        }
        if !in_header {
            continue;
        }
        let Some(file) = current.as_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            in_header = false;
            file.2 = true;
        } else if line.starts_with("new file")
            || line.starts_with("deleted file")
            || line.starts_with("Binary")
            || line.starts_with("GIT binary patch")
        {
            current = None;
        } else if let Some(name) = line.strip_prefix("--- ").and_then(patch::side_name) {
            file.0 = name;
        } else if let Some(name) = line.strip_prefix("+++ ").and_then(patch::side_name) {
            file.1 = name;
        }
    }
    done(&mut current, &mut files);
    files
}

/// Applies a patch Chita made from part of a diff Changes showed (paths from the viewed
/// folder, as `diff --relative` gives them): to the index (`cached`), backwards
/// (`reverse`), or both.
fn apply_patch(input: Option<&str>, cached: bool, reverse: bool) -> CommandResult {
    let Some(patch) = input else {
        return CommandResult::nothing();
    };
    let prefix = match repo::prefix() {
        Ok(prefix) => prefix,
        Err(why) => return why.into(),
    };
    // A patch made of a diff that had other bytes in it (one shown before this was looked
    // at) has a mark in their place.
    if patch.contains(char::REPLACEMENT_CHARACTER)
        && patch::files(patch).iter().any(|(before, after)| {
            let text = |bytes: &[u8]| std::str::from_utf8(bytes).is_ok();
            blob(&format!(":./{before}")).is_some_and(|b| !text(&b))
                || chita_ext_sdk::read_file(after).is_ok_and(|b| !text(&b))
        })
    {
        return CommandResult::message(not_utf8());
    }
    // Git would write the lines without the spaces they end in, or not at all.
    if repo::Config::read()
        .get("apply.whitespace")
        .is_some_and(|v| matches!(v, "fix" | "strip" | "error" | "error-all"))
    {
        return CommandResult {
            markdown: true,
            ..CommandResult::message(tr(
                "Your git settings have it change spaces in patches (`apply.whitespace`), so lines can\u{2019}t be staged or discarded on their own. Stage or discard the whole file.",
            ))
        };
    }
    match as_shown(patch, cached, reverse) {
        Ok(true) => {}
        Ok(false) => {
            return Trouble::titled(
                tr("The file changed since"),
                tr("These changes are shown as they were before. Look at them again, then choose."),
                "",
            )
            .into();
        }
        Err(why) => return why.into(),
    }
    let mut args = vec!["apply"];
    if cached {
        args.push("--cached");
    }
    if reverse {
        args.push("--reverse");
    }
    args.extend(["--recount", "-"]);
    let patch = if reverse {
        patch::reversible(patch)
    } else {
        patch::in_part(patch)
    };
    let files = if cached {
        // The work tree isn't touched.
        Ok(patched::Files::default())
    } else {
        let named = patch::files(&patch).into_iter().flat_map(|(a, b)| [a, b]);
        patched::Files::now(named.collect())
    };
    let files = match files {
        Ok(files) => files,
        Err(why) => return why.into(),
    };
    match applied(&args, patch::rooted(&patch, &prefix).as_bytes()) {
        Ok(_) => {
            // What's discarded isn't put back.
            work::meant();
            CommandResult::nothing()
        }
        Err(out) => {
            let why = failure(&out).or_headline(tr("Git couldn\u{2019}t apply that part"));
            files.back(why, &out).into()
        }
    }
}

/// Whether the files a patch goes to (staged, or in the work tree) are as they were in the
/// diff it was made of. Git finds a part by the lines around it: in a file that changed
/// since, that may be the same lines somewhere else.
fn as_shown(patch: &str, cached: bool, reverse: bool) -> Result<bool, Trouble> {
    let shown = patch::versions(patch)
        .into_iter()
        .filter_map(|(name, old, new)| Some((name, if reverse { new } else { old }?)));
    let shown: Vec<(String, String)> = shown.collect();
    // Either may be the longer.
    let same = |a: &str, b: &str| a.starts_with(b) || b.starts_with(a);
    if cached {
        return Ok(shown.iter().all(|(name, version)| {
            keep::commit(&format!(":./{name}")).is_some_and(|now| same(&now, version))
        }));
    }
    if shown.is_empty() {
        return Ok(true);
    }
    let mut args = vec!["diff", "--relative", "--no-renames", "--no-ext-diff"];
    args.extend(["--no-textconv", "-U0", "--"]);
    args.extend(shown.iter().map(|(name, _)| name.as_str()));
    let now = patch::versions(&git_ok(&args)?);
    Ok(shown.iter().all(|(name, version)| {
        now.iter()
            .any(|(n, _, new)| n == name && new.as_ref().is_some_and(|new| same(new, version)))
    }))
}

fn shown_diff(title: String, text: String) -> CommandResult {
    if text.trim().is_empty() {
        CommandResult::message(tr("No changes."))
    } else {
        CommandResult::diff(title, text)
    }
}

/// Adds the patterns for `names` to `file` (`.gitignore` of the viewed folder, or the
/// repository's own exclude file when viewing its root).
fn ignore(names: &[String], targets: &[String], file: &str) -> CommandResult {
    let lines: Vec<String> = names
        .iter()
        .zip(targets)
        // Composed, as git compares them: a decomposed pattern matches nothing.
        .map(|(name, target)| {
            ignore::pattern_for(&nfc::nfc(name), target.ends_with('/') || is_folder(name))
        })
        .collect();
    if lines.is_empty() {
        return CommandResult::message(tr("Select something in the folder first."));
    }
    add_ignore_lines(file, &lines)
}

/// Whether `name` (relative to the viewed folder) is a file its owner may run.
fn executable(name: &str) -> bool {
    let (folder, leaf) = name.rsplit_once('/').unwrap_or((".", name));
    chita_ext_sdk::list_folder(folder)
        .unwrap_or_default()
        .iter()
        .any(|entry| entry.executable && nfc::nfc(&entry.name) == nfc::nfc(leaf))
}

/// Whether `name` (relative to the viewed folder) is a folder, as the listing says.
fn is_folder(name: &str) -> bool {
    let (parent, leaf) = name.rsplit_once('/').unwrap_or((".", name));
    chita_ext_sdk::list_folder(parent)
        .map(|entries| entries.iter().any(|e| e.name == leaf && e.is_folder))
        .unwrap_or(false)
}

/// A file of the folder, byte for byte; nothing when there's none. One that's there and
/// can't be read is an error: written again from nothing, what it has would be lost.
fn bytes_of(file: &str) -> Result<Vec<u8>, String> {
    chita_ext_sdk::read_file(file).or_else(|reason| {
        let (parent, leaf) = file.rsplit_once('/').unwrap_or((".", file));
        match chita_ext_sdk::list_folder(parent) {
            Ok(entries) if !entries.iter().any(|e| e.name == leaf) => Ok(Vec::new()),
            _ => Err(reason),
        }
    })
}

thread_local! {
    /// The folder whose `.gitignore` is being edited, and what it held.
    static EDITED: std::cell::RefCell<Option<(Option<String>, String)>> = const { std::cell::RefCell::new(None) };
}

fn add_ignore_lines(file: &str, lines: &[String]) -> CommandResult {
    let mut bytes = match bytes_of(file) {
        Ok(bytes) => bytes,
        Err(reason) => return CommandResult::message(reason),
    };
    // Lines are only added: what's there stays byte for byte, text or not.
    let current = String::from_utf8_lossy(&bytes).into_owned();
    let text = ignore::with_lines(&current, lines);
    let Some(added) = text.strip_prefix(&current).filter(|a| !a.is_empty()) else {
        return CommandResult::nothing();
    };
    bytes.extend(added.as_bytes());
    match chita_ext_sdk::write_file(file, &bytes) {
        Ok(()) => CommandResult::nothing(),
        Err(reason) => CommandResult::message(reason),
    }
}

// MARK: The column, the panel, the context, the screens

/// The Git column: each item's state as a cell with a mark in its colour; ignored items
/// dimmed; a submodule said so.
pub fn column_cells(argument: ColumnArgument) -> Vec<ColumnCell> {
    if argument.column == "last-commit" {
        return last_commit_cells(&argument);
    }
    let Ok(repo) = repo::snapshot(Some(&argument.folder), argument.revision) else {
        return argument
            .paths
            .iter()
            .map(|_| ColumnCell::default())
            .collect();
    };
    let folder = argument.folder.trim_end_matches('/');
    let mut states = repo
        .status
        .column_states(&argument.folder, &repo.prefix, &argument.paths);
    // Ignored items: asked of git for the items with nothing else to say (the status leaves
    // them out: listing every ignored file of a big folder costs more than the rest).
    let quiet: Vec<(usize, String)> = states
        .iter()
        .enumerate()
        .filter(|(_, (t, _))| t.is_empty())
        .filter_map(|(i, _)| {
            argument.paths[i]
                .strip_prefix(folder)
                .and_then(|r| r.strip_prefix('/'))
                // What the last commit has isn't ignored, whatever the rules say: most of a
                // folder is asked about only when the commit changes.
                .filter(|n| !n.is_empty() && !repo.committed().has(n))
                .map(|n| (i, n.to_owned()))
        })
        .collect();
    for batch in quiet.chunks(400) {
        // A name a line (`-z` is for names read from its input only); names git would have
        // to quote (a newline, a quote) aren't matched, and stay unmarked.
        let mut args = vec!["check-ignore", "--"];
        args.extend(batch.iter().map(|(_, n)| n.as_str()));
        let Ok(out) = git(&args) else { break };
        let ignored: HashSet<_> = out
            .stdout
            .lines()
            .filter(|n| !n.is_empty())
            .map(nfc::nfc)
            .collect();
        for (i, name) in batch {
            if ignored.contains(&nfc::nfc(name)) {
                states[*i] = (tr("Ignored"), Mark::Ignored);
            }
        }
    }
    states
        .into_iter()
        .zip(&argument.paths)
        .map(|((text, mark), path)| {
            let relative = path
                .strip_prefix(folder)
                .and_then(|r| r.strip_prefix('/'))
                .map(|r| format!("{}{r}", repo.prefix))
                .unwrap_or_default();
            if text.is_empty() && !relative.is_empty() && repo.lfs().is_pointer(&relative) {
                return ColumnCell::text(tr("Not downloaded")).symbol("arrow.down.circle", "gray");
            }
            if !relative.is_empty() && repo.is_submodule(&relative) {
                return ColumnCell::text(if text.is_empty() {
                    tr("Submodule")
                } else {
                    format!("{} \u{00B7} {text}", tr("Submodule"))
                })
                .symbol("square.stack.3d.up", "blue");
            }
            cell(text, mark)
        })
        .collect()
}

/// Each item of a folder, from the repository's root, and what the commit that last changed
/// it is called.
type LastCommits = Rc<HashMap<String, String>>;

/// The Last Commit column: the commit that last changed each item (for a folder, anything
/// in it), from `git last-modified`, asked once for the folder and kept while the branch
/// points at the same commit; once it has moved on, only the commits since are looked at.
/// The files themselves aren't.
fn last_commit_cells(argument: &ColumnArgument) -> Vec<ColumnCell> {
    thread_local! {
        /// The last few folders, the commit checked out (and where the history stops, in a
        /// shallow clone), and what was found.
        static KEPT: RefCell<Vec<(String, String, LastCommits)>> = const { RefCell::new(Vec::new()) };
    }
    const KEEP: usize = 4;
    let blank = || {
        argument
            .paths
            .iter()
            .map(|_| ColumnCell::default())
            .collect()
    };
    let Ok(repo) = repo::refs(Some(&argument.folder), argument.revision) else {
        return blank();
    };
    let Some(head) = repo.head() else {
        return blank();
    };
    let folder = argument.folder.trim_end_matches('/');
    // In a shallow clone the oldest commit here stands for all before it: bringing in more
    // changes what came last for items, with no commit made. What's kept is good while
    // nothing git keeps has changed, and not once the history is whole.
    let stops = repo.shallow.then(|| repo.mark().unwrap_or_default());
    let at = format!("{head}{}", stops.as_deref().unwrap_or_default());
    let kept = KEPT.with_borrow(|kept| {
        kept.iter()
            .find(|(f, ..)| f == folder)
            .map(|(_, h, found)| (h.clone(), Rc::clone(found)))
    });
    let subjects = match kept {
        Some((h, found)) if h == at => found,
        kept => {
            let found = match kept {
                // Only from a whole history to a whole one.
                Some((before, found))
                    if stops.is_none()
                        && before.len() == head.len()
                        && is_ancestor(&before, head) =>
                {
                    last_commits(&format!("{before}..{head}")).map(|since| {
                        let mut all = Rc::unwrap_or_clone(found);
                        all.extend(since);
                        // What those commits took away.
                        let there = repo.committed();
                        if !repo.failed() {
                            all.retain(|path, _| {
                                below(path, &repo.prefix).is_none_or(|name| there.has(name))
                            });
                        }
                        all
                    })
                }
                _ => last_commits(head),
            };
            // Not kept when git failed: asked again next time.
            let Some(found) = found.map(Rc::new) else {
                return blank();
            };
            KEPT.with_borrow_mut(|kept| {
                kept.retain(|(f, ..)| f != folder);
                // A shallow clone with nothing to tell when it changes: not kept.
                if stops.as_deref() != Some("") {
                    kept.insert(0, (folder.to_owned(), at, Rc::clone(&found)));
                    kept.truncate(KEEP);
                }
            });
            found
        }
    };
    argument
        .paths
        .iter()
        .map(|path| {
            path.strip_prefix(folder)
                .and_then(|r| r.strip_prefix('/'))
                .and_then(|r| subjects.get(&*nfc::nfc(&format!("{}{r}", repo.prefix))))
                .map(|subject| ColumnCell::text(subject.clone()))
                .unwrap_or_default()
        })
        .collect()
}

/// Each item of the folder (from the repository's root) and the subject of the commit that
/// last changed it, then its day (the subject first: a narrow column cuts the end), as of a
/// commit, or the items changed in a range of them (`a..b`).
fn last_commits(range: &str) -> Option<HashMap<String, String>> {
    let out = git_ok(&["last-modified", "-z", range, "--", "."]).ok()?;
    let mut by_hash: HashMap<&str, Vec<&str>> = HashMap::new();
    for entry in out.split('\0').filter(|e| !e.is_empty()) {
        // `^`: not changed in the range.
        if let Some((hash, path)) = entry.split_once('\t')
            && !hash.starts_with('^')
        {
            by_hash.entry(hash).or_default().push(path);
        }
    }
    let hashes: Vec<&str> = by_hash.keys().copied().collect();
    let mut subjects = HashMap::new();
    for batch in hashes.chunks(200) {
        let mut args = vec![
            "log",
            "--no-walk=unsorted",
            "-z",
            "--format=%H%x1f%cs%x1f%s",
        ];
        args.extend(batch);
        for line in git_ok(&args).ok()?.split('\0') {
            let mut parts = line.splitn(3, '\u{1f}');
            let (Some(hash), Some(day), Some(subject)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            for path in by_hash.get(hash.trim()).into_iter().flatten() {
                subjects.insert(
                    nfc::nfc(path).into_owned(),
                    format!("{subject} \u{00B7} {day}"),
                );
            }
        }
    }
    Some(subjects)
}

/// A commit's details with its note, when it has one, after the message.
fn with_note(text: &str) -> String {
    match text.split_once('\u{1e}') {
        Some((head, rest)) if rest.is_empty() || rest.starts_with('\n') => format!("{head}{rest}"),
        Some((head, rest)) => format!("{head}{}\n{rest}", tr("Note:")),
        None => text.to_owned(),
    }
}

/// The objects' room on disk, from `git count-objects -v` (in KiB), as a size.
fn repository_size() -> Option<String> {
    let out = git_ok(&["count-objects", "-v"]).ok()?;
    let kib: u64 = out
        .lines()
        .filter_map(|l| l.split_once(": "))
        .filter(|(k, _)| matches!(*k, "size" | "size-pack" | "size-garbage"))
        .filter_map(|(_, v)| v.trim().parse::<u64>().ok())
        .sum();
    Some(size_text(kib * 1024))
}

/// Bytes as Finder says them (1000 to a kilobyte).
fn size_text(bytes: u64) -> String {
    let units = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < units.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 && unit > 0 {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{} {}", value.round().max(1.0) as u64, units[unit])
    }
}

/// Tidy Up Repository: asked first, with what it takes now; then `git gc`.
fn tidy_up(asked: bool) -> CommandResult {
    let before = repository_size().unwrap_or_default();
    if !asked {
        return CommandResult::prompt(Prompt::confirm(
            tr("Tidy Up Repository?"),
            tr_with(
                "Git packs the history together and removes what nothing refers to any more. It takes {size} now.",
                &[("size", &before)],
            ),
            tr("Tidy Up"),
        ));
    }
    // Git deletes what's put aside for a merge with the rest nothing refers to.
    let put_aside = worktrees_kept().map(|all| all.iter().any(|(own, _)| has_put_aside(own)));
    match put_aside {
        Ok(false) => {}
        Ok(true) => {
            return CommandResult {
                markdown: true,
                ..CommandResult::alert(
                    tr("Changes are put aside"),
                    tr(
                        "A rebase or a merge stopped, here or in another worktree, and tidying up could delete the changes git put aside for it. Choose **Continue** or **Abort** there first.",
                    ),
                )
            };
        }
        Err(why) => return why.into(),
    }
    match git(&["gc", "--quiet"]) {
        Ok(out) if out.succeeded() => CommandResult::message(tr_with(
            "The history took {before}; now {after}.",
            &[
                ("before", &before),
                ("after", &repository_size().unwrap_or_default()),
            ],
        )),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Folders Checked Out: the folders in the work tree now, one a line, to change.
fn sparse_prompt() -> CommandResult {
    if let Some(refused) = sparse_elsewhere() {
        return refused;
    }
    let sparse = repo::Config::read()
        .get("core.sparsecheckout")
        .is_some_and(|v| v.trim() == "true");
    let now = if sparse {
        git_ok(&["sparse-checkout", "list"]).unwrap_or_default()
    } else {
        String::new()
    };
    CommandResult::prompt(
        Prompt::line(
            tr("Folders Checked Out"),
            tr("One folder a line, from the repository\u{2019}s top: only these, and the files at the top, are in the work tree. Leave it empty for every folder."),
            tr("Check Out"),
        )
        .editor(now)
        .next("sparse-set"),
    )
}

/// Git reads the folders from the viewed one, and can't reach above it: only from the top
/// are they what's written.
fn sparse_elsewhere() -> Option<CommandResult> {
    match repo::prefix() {
        Ok(prefix) if prefix.is_empty() => None,
        Ok(_) => Some(CommandResult::message(tr(
            "Open the repository\u{2019}s top folder to choose the folders checked out.",
        ))),
        Err(why) => Some(why.into()),
    }
}

/// The folders checked out are those in `text`, one a line. The files git ignores in the ones
/// that leave go with them: asked about first, unless `sure`.
fn sparse_set(text: &str, sure: bool) -> CommandResult {
    if let Some(refused) = sparse_elsewhere() {
        return refused;
    }
    let folders: Vec<&str> = text
        .lines()
        .map(|l| l.trim().trim_matches('/'))
        .filter(|l| !l.is_empty())
        .collect();
    if folders.is_empty() {
        return plain(&["sparse-checkout", "disable"]);
    }
    if let Some(bad) = folders
        .iter()
        .find(|f| f.starts_with('-') || f.split('/').any(|s| s == ".." || s == "." || s == ".git"))
    {
        return CommandResult::message(tr_with(
            "{folder} isn\u{2019}t a folder of the repository.",
            &[("folder", bad)],
        ));
    }
    // What's staged and not edited since would go from the disk, in the index alone.
    match keep::names(&["--cached", "--diff-filter=d"]) {
        Ok(staged) => {
            let lost = leaving(&staged, &folders);
            if !lost.is_empty() {
                return said::commit_or_stash(&lost).into();
            }
        }
        Err(why) => return why.into(),
    }
    match keep::marked_and_changed(|names| leaving(names, &folders)) {
        Ok(files) if files.is_empty() => {}
        Ok(files) => return keep::not_looked_at(&files).into(),
        Err(why) => return why.into(),
    }
    if !sure {
        let lost = match keep::ignored() {
            Ok(ignored) => leaving(&ignored, &folders),
            Err(why) => return why.into(),
        };
        if !lost.is_empty() {
            return CommandResult::prompt(
                Prompt::confirm(
                    tr("Remove Ignored Files?"),
                    tr_with(
                        "Git ignores {files}. The folders won\u{2019}t be checked out any more, so what\u{2019}s ignored in them is deleted.",
                        &[("files", &files_said(&lost))],
                    ),
                    tr("Check Out"),
                )
                .destructive()
                .next(format!("sparse-set:{}", folders.join("\n"))),
            );
        }
    }
    let mut args = vec!["sparse-checkout", "set", "--cone", "--"];
    args.extend(folders);
    plain(&args)
}

/// Those of `ignored` (files, or folders with a slash at their end) that go when only
/// `folders` are checked out: in a folder of the repository's that's none of them, in none of
/// them and on the way to none.
pub fn leaving(ignored: &[String], folders: &[&str]) -> Vec<String> {
    let inside = |name: &str, folder: &str| {
        name.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let stays = |of: &str| folders.iter().any(|f| inside(of, f) || inside(f, of));
    ignored
        .iter()
        .filter(|name| {
            name.trim_end_matches('/')
                .rsplit_once('/')
                .is_some_and(|(folder, _)| !stays(folder))
        })
        .cloned()
        .collect()
}

/// What's staged, added to an older commit of the branch (`git history fixup`): the work
/// tree and what isn't staged stay as they are.
fn fixup_staged(hash: &str) -> CommandResult {
    match git(&["diff", "--cached", "--quiet"]) {
        Ok(out) if out.succeeded() => {
            return CommandResult::message(tr("Stage the changes to add first."));
        }
        Ok(_) => {}
        Err(reason) => return CommandResult::message(reason),
    }
    match git(&["history", "fixup", "--update-refs=head", hash]) {
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        // Apple's git has `git history` without fixup.
        Ok(out) if out.stderr.contains("unknown subcommand") => CommandResult::message(tr(
            "This needs git 2.56 or later, such as Homebrew\u{2019}s.",
        )),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// A commit's note, to write or change.
fn note_prompt(hash: &str) -> CommandResult {
    let now = git(&["notes", "show", hash])
        .ok()
        .filter(ToolOutput::succeeded)
        .map(|out| out.stdout.trim_end().to_owned())
        .unwrap_or_default();
    CommandResult::prompt(
        Prompt::line(
            tr("Note"),
            tr("Kept with the commit in this repository; the message stays as it is. Leave it empty to remove the note."),
            tr("Save"),
        )
        .editor(now)
        .next("note-set"),
    )
}

fn note_set(hash: &str, text: &str) -> CommandResult {
    let text = text.trim();
    if text.is_empty() {
        return plain(&["notes", "remove", "--ignore-missing", hash]);
    }
    match chita_ext_sdk::run_tool_with_input(
        "git",
        &["notes", "add", "-f", "-F", "-", hash],
        format!("{text}\n").as_bytes(),
    ) {
        Ok(out) if out.succeeded() => CommandResult::nothing(),
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Export as ZIP: the folder as it was at a commit (or tag), as a .zip file in it, named
/// after the folder and the commit, never over a file there.
fn export_zip(folder: &str, target: &str) -> CommandResult {
    let target = target.strip_prefix("tag:").unwrap_or(target);
    let name: String = folder
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("repository")
        .chars()
        .map(|c| if c.is_control() || c == '/' { '-' } else { c })
        .collect();
    let name = name.trim_start_matches(['.', '-']);
    let short: String = if target.len() == 40 && target.bytes().all(|b| b.is_ascii_hexdigit()) {
        target.chars().take(7).collect()
    } else {
        target.replace('/', "-")
    };
    let base = format!("{name}-{short}");
    let taken: std::collections::HashSet<String> = chita_ext_sdk::list_folder(folder)
        .map(|entries| entries.into_iter().map(|e| e.name).collect())
        .unwrap_or_default();
    let file = (1..)
        .map(|n| {
            if n == 1 {
                format!("{base}.zip")
            } else {
                format!("{base} {n}.zip")
            }
        })
        .find(|f| !taken.contains(f))
        .unwrap_or_default();
    let output = format!("--output={file}");
    let prefix = format!("--prefix={base}/");
    match git(&["archive", "--format=zip", &output, &prefix, target]) {
        Ok(out) if out.succeeded() => {
            CommandResult::message(tr_with("{file} is in this folder.", &[("file", &file)]))
        }
        Ok(out) => failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

/// Whether git reuses how a conflict was resolved when the same one comes back.
fn rerere_row(config: &repo::Config) -> chita_ext_sdk::ScreenRow {
    let on = config
        .get("rerere.enabled")
        .is_some_and(|v| v.trim() == "true");
    let row = chita_ext_sdk::ScreenRow::new(
        "rerere",
        if on {
            tr("Resolutions Are Reused")
        } else {
            tr("Resolutions Aren\u{2019}t Reused")
        },
    )
    .subtitle(tr("When a conflict you resolved comes back (the same rebase or merge again), git resolves it the same way."))
    .symbol("arrow.triangle.2.circlepath.doc.on.clipboard", if on { "green" } else { "gray" });
    if on {
        row.action(chita_ext_sdk::Action::new("rerere-off", tr("Turn Off")).symbol("xmark.circle"))
    } else {
        row.action(
            chita_ext_sdk::Action::new("rerere-on", tr("Turn On")).symbol("checkmark.circle"),
        )
    }
}

/// A cell for a state's text and its mark.
fn cell(text: String, mark: Mark) -> ColumnCell {
    if text.is_empty() {
        return ColumnCell::default();
    }
    match mark.symbol() {
        Some((symbol, color)) => ColumnCell::text(text).symbol(symbol, color),
        None => ColumnCell::text(text).dim(),
    }
}

pub fn show_panel(argument: PanelArgument) -> Panel {
    let Ok(repo) = repo::snapshot(argument.folder.as_deref(), argument.revision) else {
        return Panel::default();
    };
    let Some(branch) = &repo.status.branch else {
        return Panel::default();
    };
    let label = if repo.prefix.is_empty() {
        tr("Changes")
    } else {
        tr("Changes here")
    };
    let mut panel = Panel::default()
        .row(tr("Branch"), branch.head.clone())
        .row(tr("Upstream"), branch.upstream_text())
        .row(label, repo.status.summary());
    if let Some((last, time)) = repo.last_commit() {
        panel = panel.timed_row(tr("Last commit"), last.to_owned(), time);
    }
    panel
}

pub fn describe_context(argument: ContextArgument) -> Context {
    match repo::snapshot(argument.folder.as_deref(), argument.revision) {
        Ok(repo) => {
            let mut context = screens::context(
                &repo.status,
                repo.in_progress(),
                repo.stashes(),
                !repo.prefix.is_empty(),
                &screens::Around {
                    conventions: repo.conventions(),
                    worktrees: repo.has_worktrees(),
                    pulls: repo.has_pulls(),
                    issues: repo.has_issues(),
                    releases: repo.has_releases(),
                    publish: !repo.has_remotes(),
                    base: repo.base().as_deref(),
                    shallow: repo.shallow,
                    partial: repo.partial(),
                    outside: &repo.outside(),
                },
            );
            // Which account it signs in as, first among the actions: asked each time, as
            // it's changed from Settings too.
            if context.active
                && repo.on_github()
                && let Ok(accounts) = chita_ext_sdk::accounts()
                && let Some(menu) = screens::account_menu(&accounts)
            {
                context.actions.insert(0, menu);
            }
            if context.active {
                let large = repo.lfs();
                if matches!(
                    *large,
                    lfs::State::Pointers(_) | lfs::State::Later | lfs::State::Unsure
                ) {
                    context = context.menu_item(
                        chita_ext_sdk::Action::show_screen("locks", tr("Locked Files"))
                            .symbol("lock")
                            .group("lfs"),
                    );
                }
                context = large.header(context);
                // Fetching on its own, as often as the repository's convention says.
                if let Some(minutes) = fetch_every(repo.config()) {
                    context = context.every("fetch-quietly", minutes);
                }
            }
            context
        }
        Err(Problem::None) => Context::inactive(),
        Err(Problem::Slow) => Context::unknown(),
        // A repository all the same: the header says why there's nothing more.
        // What git said names the folder and the setting: the header says it in words.
        Err(Problem::Unsafe(_)) => {
            Context::active(tr("Git doesn\u{2019}t trust this repository")).subtitle(untrusted())
        }
        Err(Problem::Refused(why)) => {
            Context::active(tr("Git doesn\u{2019}t run here")).subtitle(why)
        }
    }
}

/// What the header said it would know later (its large files), for [`learn`].
pub fn find_later(argument: ContextArgument) -> String {
    repo::snapshot(argument.folder.as_deref(), argument.revision)
        .ok()
        .and_then(|repo| large::find(&repo))
        .unwrap_or_default()
}

/// What [`find_later`] found, on another host.
pub fn learn_what(argument: chita_ext_sdk::LearnArgument) {
    large::learn(&argument.text);
}

/// Why git doesn't open a repository that belongs to another user, and how to trust it.
fn untrusted() -> String {
    tr(
        "It belongs to another user on this Mac. To trust it, run git config --global --add safe.directory with its path in Terminal.",
    )
}

/// A repository that can't be read, as a screen.
fn no_repository(problem: Problem) -> Screen {
    match problem {
        Problem::None => Screen::new().empty(tr("Not a repository.")),
        Problem::Slow => Screen::new()
            .empty(tr("Git didn\u{2019}t answer in time."))
            .empty_symbol("hourglass"),
        // What git said names the folder and the setting: the screen says it in words.
        Problem::Unsafe(_) => Screen::new().empty(format!(
            "{}\n{}",
            tr("Git doesn\u{2019}t trust this repository"),
            untrusted()
        )),
        Problem::Refused(why) => Screen::new().empty(why),
    }
}

/// The last few screens about commits alone, by everything they're made from.
type KeptScreens = RefCell<Vec<(ScreenKey, Rc<Screen>)>>;

/// What a screen about commits alone is made from: which one, about what, the branches and
/// settings ([`repo::Refs::mark`]), and the language of its words.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScreenKey {
    screen: String,
    folder: Option<String>,
    item: String,
    selection: Vec<String>,
    more: u32,
    refs: String,
    language: String,
}

thread_local! {
    static SCREENS: KeptScreens = const { RefCell::new(Vec::new()) };
}

/// Forgets the screens kept: a command changed the repository.
fn forget_screens() {
    SCREENS.with_borrow_mut(Vec::clear);
}

/// How many screens about commits are kept, and the most rows of one that is.
const SCREENS_KEPT: usize = 3;
const SCREEN_ROWS: usize = 2000;

/// A screen about commits, which files changing in the folder don't change: made again only
/// when the branches or the settings did. `None` for the other screens.
fn commits_screen(argument: &ScreenArgument) -> Option<Screen> {
    if ![
        "history",
        "search",
        "lines",
        "compare",
        "lost",
        "positions",
        "file",
    ]
    .contains(&argument.screen.as_str())
    {
        return None;
    }
    let repo = match repo::refs(argument.folder.as_deref(), argument.revision) {
        Ok(repo) => repo,
        Err(problem) => return Some(no_repository(problem)),
    };
    let key = repo.mark().map(|refs| ScreenKey {
        screen: argument.screen.clone(),
        folder: argument.folder.clone(),
        item: argument.item.clone(),
        // What's selected in Files: only File Versions is about it.
        selection: if argument.screen == "file" {
            argument.selection.clone()
        } else {
            Vec::new()
        },
        more: argument.more,
        refs,
        language: chita_ext_sdk::l10n::language(),
    });
    if let Some(key) = &key
        && let Some(kept) = SCREENS.with_borrow(|kept| {
            kept.iter()
                .find(|(k, _)| k == key)
                .map(|(_, screen)| Rc::clone(screen))
        })
    {
        return Some((*kept).clone());
    }
    keep::a_screen(repo.config());
    let screen = match read_commits_screen(argument, &repo) {
        Ok(screen) => screen,
        // Said, and asked again next time.
        Err(why) => return Some(Screen::new().empty(why.to_string())),
    };
    if let Some(key) = key
        && !repo.failed()
        && screen.sections.iter().map(|s| s.rows.len()).sum::<usize>() <= SCREEN_ROWS
    {
        SCREENS.with_borrow_mut(|kept| {
            kept.insert(0, (key, Rc::new(screen.clone())));
            kept.truncate(SCREENS_KEPT);
        });
    }
    Some(screen)
}

/// Reads one of the screens [`commits_screen`] keeps; an error when git couldn't say.
fn read_commits_screen(argument: &ScreenArgument, repo: &repo::Refs) -> Result<Screen, Trouble> {
    // Before the first commit there's none to list, which git says as an error.
    let read = |args: &[&str]| match git_ok(args) {
        Err(_) if repo.head().is_none() && !repo.failed() => Ok(String::new()),
        said => said,
    };
    Ok(match argument.screen.as_str() {
        "history" => {
            // Newest first as git walks them (by date), without sorting the whole history
            // first (--date-order costs ten times as much in a long one).
            let count = (history::page(argument.more) + 1).to_string();
            let only_current = repo
                .config()
                .get("chita.historyscope")
                .is_some_and(|s| s == "current");
            let mut args = vec![
                "log",
                "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s",
                "-n",
                &count,
            ];
            if !only_current {
                // Every branch, tag and server branch, and HEAD when detached; not `--all`,
                // which takes in the commits stashes are made of.
                args.extend(["--branches", "--tags", "--remotes"]);
            }
            args.push("HEAD");
            // More than Chita keeps of an answer: the list ends in the middle of a commit.
            let out = read(&args)?;
            let cut = !out.is_empty() && !out.ends_with('\n');
            let commits = history::children_first(Commit::parse(&out));
            let (commits, mut older) = history::shown(&commits, argument.more);
            if cut && older == history::Older::None {
                older = history::Older::Search;
            }
            history::history(
                commits,
                older,
                repo.checked_out(),
                repo.editable(),
                only_current,
            )
            .toolbar(DiffOptions::read(repo.config()).menu())
        }
        "search" => {
            let search = history::Search::from_item(&argument.item);
            if search.is_empty() {
                return Ok(Screen::new()
                    .empty(tr(
                        "Search for commits by their message, their author, or code they changed.",
                    ))
                    .toolbar(
                        chita_ext_sdk::Action::new("search", tr("Search Commits\u{2026}"))
                            .symbol("magnifyingglass"),
                    ));
            }
            let mut args: Vec<String> = [
                "log",
                "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s",
                "-n",
                "300",
            ]
            .map(String::from)
            .to_vec();
            args.extend(search.args());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let commits = history::children_first(Commit::parse(&read(&args)?));
            history::search(&commits, &search, repo.checked_out())
        }
        "lines" => {
            let Some((name, first, last)) = blame::read_lines_item(&argument.item) else {
                return Ok(Screen::new().empty(tr(
                    "Choose lines in Who Changed Each Line to see their history.",
                )));
            };
            let path = from_here(name, &repo.prefix);
            if path.starts_with("../") {
                return Ok(Screen::new().empty(tr_with(
                    "Open the repository\u{2019}s top folder to see who changed {file}: it\u{2019}s outside this folder.",
                    &[("file", name)],
                )));
            }
            let range = format!("{first},{last}:{path}");
            let commits = Commit::parse(&read(&[
                "log",
                "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s",
                "--no-patch",
                "-n",
                "300",
                "-L",
                &range,
            ])?);
            blame::lines_screen(name, first, last, &commits, repo.checked_out())
        }
        "compare" => {
            let other = argument.item.as_str();
            if other.is_empty() {
                return Ok(Screen::new().empty(tr("Choose a branch or a commit to compare.")));
            }
            let format = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s";
            let (one, two) = compare::pair(other);
            let ranges = compare::ranges(&branch_ref(one), &branch_ref(two));
            let commits = |range: &str| {
                read(&["log", format, "-n", "300", "--end-of-options", range])
                    .map(|out| history::children_first(Commit::parse(&out)))
            };
            let branch = repo.checked_out();
            let two_name = if two == "HEAD" {
                branch.unwrap_or("HEAD").to_owned()
            } else {
                compare::label(two)
            };
            compare::screen(
                one,
                &two_name,
                &commits(&ranges[0])?,
                &commits(&ranges[1])?,
                branch,
            )
        }
        "lost" => {
            let visits = rewind::Visit::parse(&read(&[
                "log",
                "-g",
                "-n",
                "300",
                "--format=%H%x1f%h%x1f%an%x1f%ct%x1f%gs%x1f%s",
                "HEAD",
            ])?);
            let since = format!("--since={}", rewind::oldest(&visits).saturating_sub(1));
            let reachable = read(&["rev-list", "--all", &since])?;
            let reachable: std::collections::HashSet<&str> =
                reachable.lines().map(str::trim).collect();
            let lost = rewind::lost(&visits, &reachable);
            rewind::screen(&lost, repo.checked_out())
        }
        "positions" => {
            let branch = argument.item.as_str();
            if branch.is_empty() || plain_name(branch).is_err() {
                return Ok(Screen::new().empty(tr("Choose a branch to see where it has been.")));
            }
            let visits = rewind::Visit::parse(&read(&[
                "log",
                "-g",
                "-n",
                "300",
                "--format=%H%x1f%h%x1f%an%x1f%ct%x1f%gs%x1f%s",
                &format!("refs/heads/{branch}"),
                "--",
            ])?);
            rewind::positions(&visits, branch, repo.checked_out() == Some(branch))
        }
        "file" => {
            // The selected file's own history; one file at a time, across renames.
            let names = names(argument.folder.as_deref(), &argument.selection);
            let Some(name) = names.first() else {
                return Ok(Screen::new().empty(tr("Select a file in Files to see its versions.")));
            };
            let commits = history::parse_with_paths(&read(&[
                "log",
                "--format=%x1e%H%x1f%h%x1f%P%x1f%an%x1f%ct%x1f%D%x1f%s",
                "--name-only",
                "-z",
                "--follow",
                "-n",
                "200",
                "--",
                name,
            ])?);
            history::file_history(name, &commits)
        }
        _ => Screen::new(),
    })
}

pub fn show_screen(argument: ScreenArgument) -> Screen {
    if argument.screen == CONFLICT {
        return conflict_screen(argument.folder.as_deref(), &argument.item);
    }
    if [issues::LIST, issues::ONE, issues::RELEASES].contains(&argument.screen.as_str()) {
        return issues::screen(&argument);
    }
    if [pulls::LIST, pulls::ONE].contains(&argument.screen.as_str()) {
        return pulls::screen(&argument);
    }
    if argument.screen == inbox::INBOX {
        return inbox::screen(&argument);
    }
    if let Some(screen) = commits_screen(&argument) {
        return screen;
    }
    let repo = match repo::snapshot(argument.folder.as_deref(), argument.revision) {
        Ok(repo) => repo,
        Err(problem) => return no_repository(problem),
    };
    match argument.screen.as_str() {
        "changes" => {
            let root = root_of(argument.folder.as_deref().unwrap_or(""), &repo.prefix);
            // The whole message, body and all, for Amend to start from.
            let last = if repo.status.branch.as_ref().is_none_or(|b| b.initial) {
                None
            } else {
                repo.last_message()
            };
            let mut screen = screens::changes(
                &repo.status,
                &repo.outside(),
                &root,
                repo.in_progress(),
                repo.stashes(),
                last,
                argument.more,
            );
            if repo.truncated {
                screen = screen.empty(tr("Too many changes to list them all here."));
            }
            // Not as if there were none.
            if repo.failed()
                && repo.stashes().is_empty()
                && let Err(why) = git_ok(&["stash", "list", "-n", "1"])
            {
                let stashes = chita_ext_sdk::Section::new("stashes", tr("Stashes"));
                screen = screen.section(stashes.row(unread("stashes-unread", &why)));
            }
            screen = screen.toolbar(DiffOptions::read(repo.config()).menu());
            // The repository's commit template, shown in the empty field.
            if let (Some(composer), Some(template)) = (
                screen.composer.as_mut(),
                commit_template(repo.config(), &repo.prefix),
            ) {
                composer.placeholder = template;
            }
            screen
        }
        "branches" => {
            let list = git_ok(&[
                "for-each-ref",
                // Tabs between the fields (for-each-ref knows no escapes): nothing but the
                // subject can hold one, and it's parsed from both ends.
                "--format=%(refname:lstrip=2)\t%(HEAD)\t%(upstream:lstrip=2)\t%(upstream:track)\t%(committerdate:unix)\t%(subject)\t%(refname)",
                "refs/heads",
                "refs/remotes",
            ]);
            let list = match list {
                Ok(out) => Branch::parse(&out),
                // Not "No branches yet".
                Err(why) => return Screen::new().empty(why.to_string()),
            };
            let offers = screens::Offers {
                current: repo
                    .status
                    .branch
                    .as_ref()
                    .map(|b| b.head.as_str())
                    .filter(|head| *head != "(detached)")
                    .unwrap_or(""),
                pulls: repo.has_pulls(),
            };
            // The list the header's title opens.
            if argument.item == "picker" {
                return screens::branch_picker(&list, &offers);
            }
            // With git flow, its branches go in their own sections (Features, Releases,
            // Hotfixes) with Finish and Publish; the conventions come last either way.
            let c = repo.conventions();
            let flow_branches: Vec<FlowBranch> = list
                .iter()
                .filter(|b| c.configured && !b.remote)
                .filter_map(|b| {
                    let (kind, short) = c.kind_of(&b.name)?;
                    Some(FlowBranch {
                        kind,
                        name: b.name.clone(),
                        short: short.to_owned(),
                        current: b.current,
                        upstream: b.upstream.clone(),
                        time: b.time,
                        subject: b.subject.clone(),
                    })
                })
                .collect();
            let others: Vec<Branch> = list
                .into_iter()
                .filter(|b| !flow_branches.iter().any(|f| !b.remote && f.name == b.name))
                .collect();
            let mut screen = screens::branches(&others, &offers);
            let config = repo.config();
            let mut flow = flow::sections(
                c,
                &flow_branches,
                commit_style_in(config),
                pull_style_in(config),
                fetch_every(config),
                &offers,
            );
            let conventions = flow.pop();
            for section in flow {
                screen = screen.section(section);
            }
            let tags = git_ok(&[
                "for-each-ref",
                "--sort=-creatordate",
                "--format=%(refname:lstrip=2)\t%(creatordate:unix)\t%(subject)",
                "refs/tags",
            ])
            .map(|out| Tag::parse(&out))
            .unwrap_or_default();
            if !tags.is_empty() {
                screen = screen.section(history::tags(&tags, repo.has_issues()));
            }
            screen = screen.section(servers::section(&servers_now()));
            if let Some(conventions) = conventions {
                screen =
                    screen.section(conventions.row(signing_row(config)).row(rerere_row(config)));
            }
            screen
        }
        "blame" => {
            let (name, at) = blame::read_item(&argument.item);
            if name.is_empty() {
                return Screen::new()
                    .empty(tr("Select a file in Files to see who changed each line."));
            }
            let path = from_here(name, &repo.prefix);
            if path.starts_with("../") {
                return Screen::new().empty(tr_with(
                    "Open the repository\u{2019}s top folder to see who changed {file}: it\u{2019}s outside this folder.",
                    &[("file", name)],
                ));
            }
            let copies = repo.config().get("chita.blamecopies") == Some("true");
            let mut args = vec!["blame", "--porcelain", "-w", "-M"];
            if copies {
                // From any file of the commit that made the lines' file, as well.
                args.extend(["-C", "-C"]);
            }
            if let Some(at) = at {
                args.push(at);
            }
            args.extend(["--", path.as_str()]);
            let runs = match git_ok(&args) {
                Ok(out) => blame::parse(&out),
                // Not in that commit, or never committed: no lines to show.
                Err(why) if blame::nothing_there(&format!("{} {}", why.text, why.details), at) => {
                    Vec::new()
                }
                Err(why) => return Screen::new().empty(why.to_string()),
            };
            let shown = blame::PAGE.saturating_mul(argument.more as usize + 1);
            blame::screen(name, at, &runs, shown, copies)
        }
        "locks" => {
            // Whose each lock is when the server can tell, else only who holds it.
            let listed = git(&["lfs", "locks", "--json", "--verify"])
                .ok()
                .filter(|out| out.succeeded())
                .or_else(|| git(&["lfs", "locks", "--json"]).ok());
            // No lock is also what it lists, and ends well, when the server couldn't be
            // asked, or can't say whose they are: in plain words it says which.
            let listed = match listed {
                Some(out)
                    if out.succeeded()
                        && lfs::parse_locks(&out.stdout).is_some_and(|l| l.is_empty()) =>
                {
                    match git(&["lfs", "locks"]) {
                        Ok(any) if any.succeeded() && !any.stdout.trim().is_empty() => {
                            git(&["lfs", "locks", "--json"]).ok()
                        }
                        Ok(any) if !any.succeeded() => Some(any),
                        Ok(_) => Some(out),
                        Err(_) => None,
                    }
                }
                listed => listed,
            };
            match listed {
                Some(out) if out.succeeded() => match lfs::parse_locks(&out.stdout) {
                    Some(locks) => {
                        let root = root_of(argument.folder.as_deref().unwrap_or(""), &repo.prefix);
                        lfs::locks_screen(&locks, &root)
                    }
                    None => {
                        Screen::new().empty(tr("Git LFS said something Chita can\u{2019}t read."))
                    }
                },
                Some(out) => Screen::new().empty(failure(&out).to_string()),
                None => Screen::new().empty(tr("Git LFS couldn\u{2019}t run.")),
            }
        }
        "worktrees" => {
            let list = match git_ok(&["worktree", "list", "--porcelain"]) {
                Ok(out) => Worktree::parse(&out),
                Err(why) => return Screen::new().empty(why.to_string()),
            };
            let mut screen = history::worktrees(&list);
            if chita_ext_sdk::read_file(".gitmodules").is_ok() {
                let root = root_of(argument.folder.as_deref().unwrap_or(""), &repo.prefix);
                let (modules, why) = match history::all_submodules(&repo.prefix) {
                    Ok(Some(modules)) => (modules, None),
                    Ok(None) => (Vec::new(), Some(history::not_seen_from_here(None))),
                    Err(why) => (Vec::new(), Some(why)),
                };
                let mut section = history::submodules(&modules, &root);
                if let Some(why) = why {
                    section = section.row(unread("submodules-unread", &why));
                }
                screen = screen.section(section);
                screen = screen
                    .toolbar(
                        chita_ext_sdk::Action::new("submodule-update", tr("Update All Submodules"))
                            .symbol("arrow.down.circle"),
                    )
                    .toolbar(
                        chita_ext_sdk::Action::new("submodule-sync", tr("Use New Addresses"))
                            .symbol("arrow.triangle.2.circlepath"),
                    );
            }
            screen
        }
        other => Screen::new().empty(tr_with(
            "The Git extension has no screen {screen}.",
            &[("screen", other)],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_s_changed_files_are_those_with_lines_on_both_sides() {
        let diff = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n\
            diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+z\n\
            diff --git a/old.rs b/old.rs\ndeleted file mode 100644\n--- a/old.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-z\n\
            diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n\
            diff --git a/from.rs b/to.rs\nsimilarity index 90%\nrename from from.rs\nrename to to.rs\n--- a/from.rs\n+++ b/to.rs\n@@ -1 +1 @@\n-a\n+b\n\
            diff --git a/same.rs b/same.rs\nold mode 100644\nnew mode 100755\n";
        assert_eq!(
            changed_files(diff),
            vec![
                ("a.rs".into(), "a.rs".into()),
                ("from.rs".into(), "to.rs".into())
            ]
        );
    }

    #[test]
    fn an_untracked_file_is_shown_whole_byte_for_byte() {
        assert_eq!(
            patch::new_file("w.txt", b"one\r\ntwo", false),
            "diff --git a/w.txt b/w.txt\nnew file mode 100644\n--- /dev/null\n+++ b/w.txt\n@@ -0,0 +1,2 @@\n+one\r\n+two\n\\ No newline at end of file\n"
        );
        assert_eq!(
            patch::new_file("one", b"x\n", false),
            "diff --git a/one b/one\nnew file mode 100644\n--- /dev/null\n+++ b/one\n@@ -0,0 +1 @@\n+x\n"
        );
        assert_eq!(
            patch::new_file("empty", b"", false),
            "diff --git a/empty b/empty\nnew file mode 100644\n"
        );
        assert!(patch::new_file("b", b"\0\x01", false).contains("Binary file b (2 bytes)"));
    }

    #[test]
    fn a_file_is_in_a_diff_by_its_whole_name() {
        let text = "diff --git a/ab b/ab\nnew file mode 100644\n";
        assert!(in_diff(text, "ab"));
        assert!(!in_diff(text, "a"));
        let renamed = "diff --git a/old b/new\nsimilarity index 90%\n";
        assert!(in_diff(renamed, "new") && in_diff(renamed, "old") && !in_diff(renamed, "ne"));
    }

    #[test]
    fn a_patch_keeps_its_carriage_returns_and_part_of_a_new_file_goes_back_as_a_change() {
        let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n-one\r\n+uno\r\n two\r\n";
        assert_eq!(
            patch::rooted(patch, "sub/"),
            "diff --git a/sub/a.txt b/sub/a.txt\n--- a/sub/a.txt\n+++ b/sub/a.txt\n@@ -1,2 +1,2 @@\n-one\r\n+uno\r\n two\r\n"
        );
        assert_eq!(patch::rooted(patch, ""), patch);
        // Lines not chosen stay as context: the file stays, with them.
        let part = "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,1 +1,2 @@\n+one\n two\n";
        assert_eq!(
            patch::reversible(part),
            "diff --git a/n.txt b/n.txt\n--- a/n.txt\n+++ b/n.txt\n@@ -1,1 +1,2 @@\n+one\n two\n"
        );
        // All of it chosen: the file goes, as git takes it.
        let whole = "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+one\n";
        assert_eq!(patch::reversible(whole), whole);
        assert_eq!(patch::reversible(patch), patch);
    }

    #[test]
    fn a_move_is_a_patch_of_renames_alone() {
        assert_eq!(
            renames_patch(&[
                ("d/a b".into(), "e/a b".into()),
                ("t\"q".into(), "u\tv".into())
            ]),
            "diff --git a/d/a b b/e/a b\nsimilarity index 100%\nrename from d/a b\nrename to e/a b\n\
             diff --git \"a/t\\\"q\" \"b/u\\tv\"\nsimilarity index 100%\nrename from \"t\\\"q\"\nrename to \"u\\tv\"\n"
        );
    }

    #[test]
    fn a_side_that_deleted_a_file_has_no_version_of_it() {
        // Modified here, deleted there.
        let listed = "100644 aaa 1\ta.txt\x00100644 bbb 2\ta.txt\x00";
        assert!(deleted_on_side(listed, "a.txt", '3'));
        assert!(!deleted_on_side(listed, "a.txt", '2'));
        assert!(!deleted_on_side(listed, "b.txt", '3'));
    }

    #[test]
    fn a_worktree_next_to_the_repository_is_found_by_its_whole_place() {
        assert_eq!(
            worktree_relative("/a/x/repo", "/a/x/repo-wt", None).as_deref(),
            Some("../repo-wt")
        );
        assert_eq!(
            worktree_relative("/a/x/repo", "/a/x/repo/trees/w", None).as_deref(),
            Some("trees/w")
        );
        // Another folder of the same name elsewhere isn't next to it.
        assert_eq!(worktree_relative("/a/x/repo", "/b/x/repo-wt", None), None);
        // Git's paths are resolved: /tmp is /private/tmp.
        assert_eq!(
            worktree_relative(
                "/tmp/repo",
                "/private/tmp/repo-wt",
                Some("/private/tmp/repo")
            )
            .as_deref(),
            Some("../repo-wt")
        );
    }

    #[test]
    fn the_root_comes_from_the_folder_and_the_prefix() {
        assert_eq!(root_of("/r/sub/deep", "sub/deep/"), "/r");
        assert_eq!(root_of("/r", ""), "/r");
        assert_eq!(root_of("/r/", ""), "/r");
    }
}

#[cfg(test)]
mod paths {
    #[test]
    fn a_path_from_the_top_is_given_from_the_viewed_folder() {
        assert_eq!(super::from_here("src/a.rs", ""), "src/a.rs");
        assert_eq!(super::from_here("src/a.rs", "src/"), "a.rs");
        assert_eq!(super::from_here("docs/b.md", "src/ui/"), "../../docs/b.md");
    }
}

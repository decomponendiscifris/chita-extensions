//! What isn't committed, copied before the first git of a command that may change files and
//! compared when the command is over: whatever went wrong on the way, what's nowhere any more
//! goes back where it was, or next to what's there now.

use crate::repo;
use crate::said::Trouble;

use chita_ext_sdk::{CommandResult, Work, WorkLeft, tr_with};
use std::cell::{Cell, RefCell};

thread_local! {
    /// This command's, once it came to it: `None` in it when nothing could be copied (an
    /// earlier Chita), and the command goes on with what it looks at itself, or when it's
    /// over with it.
    static KEPT: RefCell<Option<Option<Work>>> = const { RefCell::new(None) };
    /// Whether git brought back what it had put aside since.
    static BROUGHT_BACK: Cell<bool> = const { Cell::new(false) };
}

/// Whether `git args` may change files of the work tree that git isn't given: a patch's own
/// are kept by [`crate::patched`].
fn changes_files(args: &[&str]) -> bool {
    let has = |what: &[&str]| args[1..].iter().any(|a| what.contains(a));
    match args.first().copied().unwrap_or_default() {
        "checkout" | "switch" | "rebase" | "cherry-pick" | "revert" | "pull" => true,
        "merge" => !has(&["--quit"]),
        "reset" => has(&["--hard", "--merge", "--keep"]),
        "restore" => !has(&["--staged"]) || has(&["--worktree"]),
        "rm" => !has(&["--cached"]),
        "clean" => !has(&["-n", "--dry-run"]),
        "stash" => !has(&["list", "show", "create", "store", "drop", "clear"]),
        "bisect" => !has(&["log", "terms", "visualize"]),
        "submodule" => !has(&["status", "summary", "foreach", "sync"]),
        "sparse-checkout" => !has(&["list"]),
        _ => false,
    }
}

/// Another command starts: nothing is kept for it yet.
pub fn another_command() {
    KEPT.take();
    BROUGHT_BACK.set(false);
}

/// Git ran, with `errors` for its messages: whether it brought back what it had put aside
/// (`--autostash`, or the user's setting). What was changed is in its files then, with what
/// came in between, or where those were moved, so what they held is nowhere as it was.
pub fn ran(errors: &str) {
    if errors.contains("Applied autostash") {
        brought_back();
    }
}

/// What was changed was put aside and is back in its files.
pub fn brought_back() {
    BROUGHT_BACK.set(true);
}

/// Before `git args`.
pub fn before(args: &[&str]) {
    if changes_files(args) {
        keep();
    }
}

/// Copies it, unless this command has done so or is over with it.
fn keep() {
    if KEPT.with_borrow(Option::is_none) {
        KEPT.set(Some(Work::keep().ok()));
    }
}

/// [`keep`], for what changes `files` (from the root) and no other: an error when one of them
/// couldn't be copied.
pub fn keep_of(files: &[String]) -> Result<(), Trouble> {
    if KEPT.with_borrow(Option::is_some) {
        return Ok(());
    }
    let work = Work::keep().map_err(Trouble::plain)?;
    let missed = work.missed().iter().find(|name| files.contains(name));
    let missed = missed.map(|name| {
        Trouble::plain(tr_with(
            "`{file}` couldn\u{2019}t be copied first, so nothing was changed.",
            &[("file", name)],
        ))
    });
    KEPT.set(Some(Some(work)));
    missed.map_or(Ok(()), Err)
}

/// What the command did to files is what it was asked for, and all of it is done.
pub fn meant() {
    KEPT.set(Some(None));
}

/// The command is over, with `done` to say.
pub fn after(done: CommandResult) -> CommandResult {
    let left = back(&[]);
    KEPT.take();
    left.iter().fold(done, |done, one| and(done, &said(one)))
}

/// Puts back what's nowhere any more, and those in `undone` (from the root), which a command
/// that failed had begun to change: those that couldn't be. The copy is gone then.
pub fn back(undone: &[String]) -> Vec<WorkLeft> {
    let Some(Some(work)) = KEPT.take() else {
        return Vec::new();
    };
    meant();
    let stopped = work.stopped();
    let changed = work.changed().unwrap_or_default();
    // What stopped halfway had changes of its own, staged or in conflict: where it's aborted
    // they go, and where it goes on they're in its commits.
    let mut lost: Vec<_> = changed
        .into_iter()
        .filter(|file| {
            undone.contains(&file.name)
                || file.lost()
                    && !file.in_conflict
                    && !(stopped && file.staged)
                    && (file.untracked || !BROUGHT_BACK.get())
        })
        .collect();
    // What was staged may be put aside until what stopped now is over.
    if lost.iter().any(|file| file.staged) && crate::keep::staged_aside() {
        lost.retain(|file| !file.staged || undone.contains(&file.name));
    }
    if lost.is_empty() {
        return Vec::new();
    }
    let names: Vec<String> = lost.into_iter().map(|file| file.name).collect();
    repo::forget();
    work.put_back(&names).unwrap_or_default()
}

/// What to say of a file that couldn't go back.
pub fn said(left: &WorkLeft) -> String {
    match &left.copy {
        Some(copy) => tr_with(
            "`{file}` couldn\u{2019}t be written back: it\u{2019}s kept as `{copy}`.",
            &[("file", &left.name), ("copy", copy)],
        ),
        None => tr_with(
            "`{file}` couldn\u{2019}t be written back.",
            &[("file", &left.name)],
        ),
    }
}

/// `done`, saying `more` too.
fn and(mut done: CommandResult, more: &str) -> CommandResult {
    match &mut done.message {
        Some(message) => {
            if !done.markdown {
                *message = chita_ext_sdk::markdown_escape(message);
                done.markdown = true;
            }
            message.push_str("\n\n");
            message.push_str(more);
            done
        }
        None => CommandResult {
            message: Some(more.to_owned()),
            markdown: true,
            ..done
        },
    }
}

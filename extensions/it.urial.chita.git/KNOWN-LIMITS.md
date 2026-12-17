# Known limits of the Git extension

Cases the extension doesn't handle, or handles less well than you may expect. Where work can be
lost, it says so.

## Not asked about

- **Mark Resolved** stages a file even when conflict markers are still in it.
- **Keep Current Version** and **Keep Incoming Version** replace a file you had partly resolved
  by hand: what you wrote there is lost.
- **Delete Tag** doesn't say when a tag is the only thing that keeps some commits. Git deletes
  those after a while.
- **Unstage** drops what was staged of a file you have edited again since: only the file as it
  is now is left.

## Not in the copy made before a command

Before a command that could change your files, Chita copies those with changes. When it's over,
it puts back what's nowhere any more. The copy leaves out:

- files git ignores (commands that would write over them stop instead);
- files inside submodules;
- files git was told not to look at (`--skip-worktree`, `--assume-unchanged`);
- files above 256 MB, on disks that can't clone files (APFS can);
- files whose names aren't UTF-8.

## Servers

- On Gitea, only a title that starts with `WIP: ` makes a draft.
- On Bitbucket, a change pushed between Chita's last check and the merge can be merged too.
- Large files in submodules are downloaded from the submodule's own folder.
- Where `.lfsconfig` has Git LFS read other files, large files aren't sent or downloaded.
- Changing a server's address may have to wait for a fetch or a push that's running.

## Commands

- Check Out refuses a branch that has a folder the current one ignores.
- Restore This Version doesn't replace a folder with a file.
- Notes don't follow commits that are rewritten.
- A hook that changes files after a checkout can stop a rebase. Abort brings you back.
- A command is stopped after ten minutes, its hooks included.
- With `core.autocrlf`, files brought back by Undo Discard may have other line endings.
- A submodule that another branch replaces with a folder has to be moved away first.

## Large repositories

- Each section of Changes lists 1,000 files, and up to 4,000 with Show More. Stage All and
  Discard All take every one.
- A diff is shown up to 2 MB.
- Merging in a repository with 20,000 files takes about 20% longer than git alone; rebasing
  and cherry-picking about 10%.
- With 200 submodules the header takes about two seconds.

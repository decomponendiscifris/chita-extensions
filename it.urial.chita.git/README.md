# Git

A repository as a place in Chita, from the folder you're viewing:

- **The header**: the branch, what's ahead and behind, what changed, and a merge, rebase,
  cherry-pick or revert that stopped, with Pull, Push, Continue and Abort. The branch menu
  switches branches, starts and finishes git flow's features, releases and hotfixes, and
  makes branches and worktrees.
- **Changes**: staged, unstaged and untracked files with their diffs beside them. Stage,
  unstage or discard a file, a change or single lines; choose what to keep at each place
  both sides changed; stash some files or all; commit from the box under the list.
  Discard keeps a copy for a week (Undo Discard).
- **History**: the commit graph, searching commits, comparing any two, undoing or
  rewriting commits that aren't on a server yet (edit, reorder, combine, remove), cherry-pick,
  revert, patches, notes, and commits no branch holds any more.
- **Branches**: local branches and those on the repository's servers, tags, servers, git
  flow's branches, and conventions (how Pull brings changes in, commit messages, signing,
  fetching on its own).
- **Worktrees and submodules**, and large files kept with **Git LFS**.
- **Who changed each line** of a file, the history of a file or of some lines, and any
  earlier version to look at, save or restore.
- **Pull requests** on GitHub, GitLab, Gitea, Forgejo, Codeberg and Bitbucket, and on the
  GitHub Enterprise Server, GitLab, Gitea and Forgejo servers you add in Settings ›
  Accounts: review with comments on lines, checks, approve, merge, check out, open.
  **Issues** (all but Bitbucket) and GitHub's **releases**.
- **Your inbox**: the pull requests waiting for your review, yours, and your GitHub
  notifications. **Fork** a repository and **publish** a new one on GitHub.
- A **Git column** and icon marks with each item's state, a **Git panel** in the Inspector,
  and the .gitignore commands in the menus.

Everything runs the real `git` on your Mac, through Chita, in the folder you're viewing.
A password or token git needs is asked for in a sheet of Chita's, and Chita doesn't keep it.
Tokens you add in Settings › Accounts stay in your Keychain.

## What it asks for

- **The folder you're viewing**, to read and change: staging, discarding and .gitignore.
- **git**, run in that folder; it connects only to the repository's own servers.
- **GitHub, GitLab, Bitbucket and Codeberg**, and the **servers you add** in Settings ›
  Accounts: what you do with the repository's pull requests, issues and releases is sent to
  the site it's on, signed in as you there (Chita signs in; the extension never sees a
  token). For each site you choose whether Chita asks each time, lets it only receive,
  always allows it, or never does.
- **Your GitHub accounts**: their names, to choose which one a repository signs in as.
- **Your account's pull requests and notifications**: for the inbox, forks and publishing a
  new repository.

What it doesn't handle yet is in [Known limits](https://github.com/decomponendiscifris/chita-extensions/blob/main/extensions/it.urial.chita.git/KNOWN-LIMITS.md).

Developed in Chita's repository and mirrored here; this folder is the source the store
builds and signs.

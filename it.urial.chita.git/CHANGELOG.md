# Changelog

## 0.13.1

- The store shows a short summary in every language, and screenshots of Changes and
  History.
- The README calls the pane beside the files the preview, as Chita does from 0.3.0.

## 0.13.0

The first version since 0.9.1, and it needs Chita 0.2.0 (extension API 2).

- **Changes** shows the diff beside the files: stage, unstage or discard a file, a change or
  single lines, and commit from the box under the list. Each section says what it holds.
- **Conflicts** are chosen place by place (current, incoming or both), or in a compare app;
  Merge, Rebase, Cherry-Pick and Revert say first which files would conflict.
- **History** searches commits (message, author, code, file, dates), compares any two, undoes
  the last commit, moves the branch back, edits, reorders, combines or removes commits that
  aren't on a server yet, finds what broke since a commit (bisect), and finds commits no
  branch holds any more. Commits are saved and applied as patches, carry notes and export as
  ZIP. Who Changed Each Line shows each line's last commit, and lines have their history.
- **Branches** lists the repository's servers (add, rename, change the address, remove) and
  has git flow's steps with git-flow-next's settings too. The branch menu has Push To…, Push
  All Tags and Force Push… (nothing is replaced if someone pushed meanwhile). Commits and
  tags can be signed, hooks run when you allow the repository's programs, and Chita can
  fetch on its own.
- **Worktrees, submodules and Git LFS**: worktrees are made, moved, locked and removed;
  submodules added, updated and removed; large files downloaded, kept with Git LFS and
  locked on the server.
- **Pull requests** on GitHub, GitLab, Bitbucket, Gitea, Forgejo and Codeberg, and on the
  GitHub Enterprise Server, GitLab, Gitea and Forgejo servers you add in Settings ›
  Accounts: review with comments on lines, checks, approve, ask for changes or a review,
  merge, check out, open and reopen. **Issues** with labels, people and milestones, and
  GitHub's **releases**.
- An **Inbox** of the pull requests waiting for you and your GitHub notifications, **forks**,
  and **publishing** a new repository on GitHub. Chita signs in with your accounts, chosen
  per repository; the extension never sees a token.
- A **Last Commit** column, Edit .gitignore with templates, Clean Up and Tidy Up, the
  folders checked out, and downloading all of a partial clone.
- In Italian, German, French, Spanish, Japanese, Simplified Chinese and Brazilian Portuguese.

## 0.9.1

The store's description in Italian, German, French, Spanish, Japanese, Simplified Chinese
and Brazilian Portuguese, shown when Chita is in one of them. Nothing changes in what it
does.

## 0.9.0

Inside a repository the Git column and its icon marks are on from the start, and folders
list first; both the column and the marks can be turned off in the extension's row in
Settings. Needs Chita with the column `shown` and `badge` fields and the context
`folders_first` field; older Chita leaves them as chosen before.

## 0.8.0

The Git column and its icon marks only show in repositories, instead of standing empty in
every other folder. Needs Chita with the column `place` field; older Chita shows the column
everywhere as before.

## 0.7.0

The commands know their place: Stage, Unstage, the ignore family and History of This File
are offered on items in a repository, under Staging, Ignoring and History with their
symbols; Commit…, the screens, Fetch, Pull and Push on the folder itself, under Repository
and Remote; Clone Repository Here… and Make a Repository Here only outside a repository.
Needs Chita with the `place`, `menu` and `group` command fields.

## 0.6.0

Pull, Push and Commit… say how many commits are behind, ahead and how many files are
staged. A file renamed or moved in Chita is staged as a rename. The Git column's marks can
badge the file icons. Names typed in (branches, tags, your name and address) are checked
before they reach git.

## 0.5.0

A File screen with the selected file's versions: each one to look at in the Inspector, to
save as a copy next to the file, or to bring back (what's there first goes where Undo
Discard finds it). How Pull brings the upstream in (merge, rebase, fast-forward only) is
set from Flow's conventions.

## 0.4.0

A Flow screen with git flow's feature, release and hotfix branches: started, finished
(merged, tagged and deleted) and published, with the repository's commit message
convention checked by Commit…. Rebase onto a branch, force push, and push setting the
upstream when there is none. Clone Repository Here… and Make a Repository Here, and the
repository's submodules.

## 0.3.0

A repository is a place: a header with the branch, what changed and what's in progress,
with Fetch, Pull, Push and Commit; Changes with conflicts, staged, changed, untracked and
stashes, Discard that keeps a copy for a week and Undo Discard, Amend and Stash All;
Branches with checkout, merge and delete, and tags; History with the commit graph, branches
and tags from a commit, cherry-pick and revert; Worktrees; the diff of what you select in
the Inspector; .gitignore from the menu and an editor; the name and email asked once when
the repository has none. Asks to write in the folder you're viewing, for .gitignore.

## 0.1.1

For the store: a category, a line on each command, and an icon. Nothing changes in what it
does.

## 0.1.0

The first release: the Git column, the Git panel, and Stage, Unstage, Commit…, Show
Changes, Show History, Fetch, Pull and Push.

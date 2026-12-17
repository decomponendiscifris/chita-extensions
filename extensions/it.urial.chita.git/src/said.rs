//! What git said when something didn't work, made readable: a title saying what happened,
//! plain words about it and what to do, and git's own output kept aside (Chita folds it
//! under the message). The reading is pure, so it's tested on git's own words.

use chita_ext_sdk::{CommandResult, tr, tr_in, tr_with};

/// Something that didn't work, as the user reads it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Trouble {
    /// What happened, in a few words; none and Chita titles it "… didn't work" after the
    /// command.
    pub headline: Option<String>,
    /// What it means, and what to do about it.
    pub text: String,
    /// What git said, as it said it; empty when the text already is all of it.
    pub details: String,
    /// What it is, for whoever adds to it (the account a repository was asked with).
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Other,
    /// The server has no repository there for whoever asked: `url` when git named it,
    /// `ssh` when it was asked over SSH.
    NotFound { url: Option<String>, ssh: bool },
    /// Files were left in conflict (`files` as git named them): what to do after resolving
    /// depends on what stopped ([`Trouble::conflicts_then`]).
    Conflicts { files: Vec<String> },
    /// Git didn't end on its own (`-1`: stopped for taking too long) or was ended by a
    /// signal: it may have left `.git/index.lock`.
    Stopped,
}

impl Trouble {
    /// A message with nothing from git (Chita's own refusal, a check of the extension's),
    /// shown as it is.
    pub fn plain(text: impl Into<String>) -> Self {
        Trouble {
            text: escape(&text.into()),
            ..Default::default()
        }
    }

    pub fn titled(headline: String, text: String, details: &str) -> Self {
        Trouble {
            headline: Some(headline),
            text,
            details: details.to_owned(),
            kind: Kind::Other,
        }
    }

    /// A title, unless it has one already.
    pub fn or_headline(mut self, headline: String) -> Self {
        self.headline.get_or_insert(headline);
        self
    }

    /// A conflict's words for what comes after resolving: `then` (Continue, for a rebase,
    /// a cherry-pick or a revert; nothing to commit after a stash came back).
    pub fn conflicts_then(mut self, then: &str) -> Self {
        if let Kind::Conflicts { files } = &self.kind {
            self.text = format!("{then}\n{}", list(files)).trim_end().to_owned();
        }
        self
    }

    /// Adds a paragraph (a note on hooks, a hint).
    pub fn and(mut self, more: &str) -> Self {
        if !more.is_empty() {
            if !self.text.is_empty() {
                self.text.push_str("\n\n");
            }
            self.text.push_str(more);
        }
        self
    }
}

/// The repository inside the viewed folder (at `prefix`) that stopped `git add`, for having
/// no commit yet.
pub fn without_a_commit(stderr: &str, prefix: &str) -> Option<String> {
    stderr.lines().find_map(|line| {
        let name = line
            .strip_prefix("error: '")?
            .strip_suffix("' does not have a commit checked out")?;
        let name = crate::patch::unquoted(name);
        let name = name.trim_end_matches('/');
        Some(name.strip_prefix(prefix).unwrap_or(name).to_owned())
    })
}

/// Files that aren't git's where it would write its own.
pub fn untracked_in_the_way(files: &[String], details: &str) -> Trouble {
    in_the_way(tr("Untracked files are in the way"), files, details)
}

/// Files to move before git can write its own, under the title `what`.
pub fn in_the_way(what: String, files: &[String], details: &str) -> Trouble {
    Trouble::titled(
        what,
        format!(
            "{}\n{}",
            tr("Move or delete these files first:"),
            list(files)
        ),
        details,
    )
}

/// Files with changes of the user's that git would write over.
pub fn commit_or_stash(files: &[String]) -> Trouble {
    if files.is_empty() {
        // Git names none for a submodule it would take along.
        return Trouble::titled(
            tr("Your changes would be lost"),
            tr("Commit or stash what you changed first, in the submodules too."),
            "",
        );
    }
    Trouble::titled(
        tr("Your changes would be lost"),
        format!(
            "{}\n{}",
            tr("Commit or stash these files first:"),
            list(files)
        ),
        "",
    )
}

impl From<String> for Trouble {
    fn from(text: String) -> Self {
        Trouble::plain(text)
    }
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.headline {
            Some(h) if !self.text.is_empty() => write!(f, "{h}\n\n{}", self.text),
            Some(h) => f.write_str(h),
            None => f.write_str(&self.text),
        }
    }
}

impl From<Trouble> for CommandResult {
    fn from(t: Trouble) -> Self {
        CommandResult {
            message: Some(t.text),
            headline: t.headline,
            details: (!t.details.is_empty()).then_some(t.details),
            markdown: true,
            ..Default::default()
        }
    }
}

/// Git ended with `status` (-1: stopped, it took too long) and said `stderr` and `stdout`.
pub fn read(stderr: &str, stdout: &str, status: i32) -> Trouble {
    let all = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if status == -1 {
        return Trouble {
            kind: Kind::Stopped,
            ..Trouble::titled(
                tr("Git took too long"),
                tr(
                    "Git was stopped and may have left the repository half-updated. Check it with `git status`.",
                ),
                &all,
            )
        };
    }
    // Ended by a signal (128 and its number, as Chita and a shell say it): a crash, an
    // assertion, a kill. Git's own errors end in 128 or 129.
    if (130..=192).contains(&status) {
        return Trouble {
            kind: Kind::Stopped,
            ..Trouble::titled(
                tr("Git stopped unexpectedly"),
                tr("It may have left the repository half-updated. Check it with `git status`."),
                &all,
            )
        };
    }
    let has = |s: &str| all.contains(s);
    let url = quoted_url(&all);
    let host = url.as_deref().map(host_name).unwrap_or_default();
    let server = if host.is_empty() {
        tr("The server")
    } else {
        host.clone()
    };

    if has("Repository not found")
        || has("repository not found")
        || (has("repository '") && has("' not found"))
        || has("The project you were trying to find")
    {
        let ssh = url.is_none() && has("Could not read from remote repository");
        return Trouble {
            headline: Some(tr_with(
                "{server} can\u{2019}t find this repository",
                &[("server", &server)],
            )),
            text: String::new(),
            details: all,
            kind: Kind::NotFound { url, ssh },
        };
    }
    if has("Could not resolve host")
        || has("Failed to connect")
        || has("Connection timed out")
        || has("Couldn't connect to server")
        || has("Network is unreachable")
        || has("Operation timed out")
    {
        return Trouble::titled(
            tr_with("Can\u{2019}t reach {server}", &[("server", &server)]),
            tr("Check your internet connection or VPN, then try again."),
            &all,
        );
    }
    if needs_sign_in(&all) {
        return Trouble::titled(
            tr("Git couldn\u{2019}t sign in"),
            tr(
                "Check the account in **Settings \u{203A} Accounts**, or sign in again in Terminal, for example with `gh auth login`.",
            ),
            &all,
        );
    }
    if has("(stale info)") {
        return Trouble::titled(
            tr("The branch on the server changed since your last fetch"),
            tr("Fetch and review the new commits, then push again."),
            &all,
        );
    }
    // A fetch says "[rejected]" too (a tag that moved on the server), after "From" and the
    // address where a push says "To": git's own words, below.
    let fetched = all.lines().any(|l| l.starts_with("From ")) && !has("failed to push");
    if !fetched
        && (has("[rejected]") || has("[remote rejected]") || has("failed to push some refs"))
    {
        if has("fetch first")
            || has("non-fast-forward")
            || has("tip of your current branch is behind")
        {
            return Trouble::titled(
                tr("The branch on the server has commits you don\u{2019}t have"),
                tr("Pull, then push again."),
                &all,
            );
        }
        let why = escape(&clean(&all));
        return Trouble::titled(tr("The server refused the push"), why, &all);
    }
    // Taken along (`submodule.recurse`) to a commit it doesn't have.
    if has("ailed to unpack tree object ")
        && let Some((name, _)) = all.lines().find_map(|l| {
            l.split_once("ubmodule '")?
                .1
                .split_once("' could not be updated")
        })
    {
        return Trouble::titled(
            tr("The recorded commit isn\u{2019}t here yet"),
            tr_with(
                "Open the submodule \u{201C}{name}\u{201D} and choose **Fetch** first.",
                &[("name", name)],
            ),
            &all,
        );
    }
    if let Some(file) = all
        .lines()
        .find_map(|l| l.split_once("Entry '")?.1.split_once("' not uptodate"))
    {
        return Trouble {
            details: all.clone(),
            ..commit_or_stash(&[file.0.to_owned()])
        };
    }
    if let Some(files) = listed_after(&all, "would be overwritten by") {
        // Those listed: others may come after, of the other kind.
        let untracked = all
            .lines()
            .find(|l| l.contains("would be overwritten by"))
            .is_some_and(|l| l.contains("untracked working tree files"));
        if untracked {
            return untracked_in_the_way(&files, &all);
        }
        return Trouble {
            details: all,
            ..commit_or_stash(&files)
        };
    }
    if let Some(folders) = listed_after(&all, "would lose untracked files in them") {
        return untracked_in_the_way(&folders, &all);
    }
    if has("could not restore untracked files from stash") {
        let files: Vec<String> = all
            .lines()
            .filter_map(|l| {
                l.strip_suffix(" already exists, no checkout").or_else(|| {
                    // A file where a folder goes.
                    l.split_once("cannot create directory at '")?
                        .1
                        .strip_suffix("': File exists")
                })
            })
            .map(str::to_owned)
            .collect();
        // One git has may be there too.
        return in_the_way(tr("Files are in the way"), &files, &all);
    }
    // Going on, committing or merging with files still in conflict. Each way of going on lists
    // them in its own way, and merging doesn't list them.
    if has("because you have unmerged files") || has("You must edit all merge conflicts") {
        let files: Vec<String> = all
            .lines()
            .filter_map(|l| {
                l.strip_prefix("U\t")
                    .or_else(|| l.strip_suffix(": needs merge"))
            })
            .map(str::to_owned)
            .collect();
        return Trouble::titled(
            tr("Still in conflict"),
            format!(
                "{}\n{}",
                tr("Once they\u{2019}re resolved, choose **Mark Resolved** in **Changes**."),
                list(&files)
            )
            .trim_end()
            .to_owned(),
            &all,
        );
    }
    let conflicts = in_conflict(&all);
    if !conflicts.is_empty() || has("CONFLICT (") {
        return Trouble {
            kind: Kind::Conflicts {
                files: conflicts.clone(),
            },
            ..Trouble::titled(
                tr("Conflicts"),
                format!(
                    "{}\n{}",
                    tr("Resolve them in **Changes**, then commit."),
                    list(&conflicts)
                )
                .trim_end()
                .to_owned(),
                &all,
            )
        };
    }
    if let Some(trouble) = not_written(&all, false) {
        return trouble;
    }
    if has("divergent branches") || has("Not possible to fast-forward") {
        return Trouble::titled(
            tr("The branch and its upstream have diverged"),
            tr(
                "Choose **Merge** or **Rebase** in **Branches \u{203A} Conventions**, then pull again.",
            ),
            &all,
        );
    }
    if has("No configured push destination") {
        return Trouble::titled(
            tr("This repository has no server yet"),
            tr("Add one in **Branches**, under **Servers**, then push again."),
            &all,
        );
    }
    if has("There is no tracking information for the current branch") {
        return Trouble::titled(
            tr("This branch has no upstream"),
            tr("Push it to set one up on the server."),
            &all,
        );
    }
    if has("index.lock") || has("Another git process seems to be running") {
        return Trouble::titled(
            tr("Another git process is running"),
            tr("Try again when it finishes. If none is running, delete `.git/index.lock`."),
            &all,
        );
    }
    if has("Please tell me who you are") || has("Author identity unknown") {
        return Trouble::titled(
            tr("Git doesn\u{2019}t know who you are"),
            tr(
                "Set your name and email in **Commit\u{2026}**, or for all repositories with `git config --global user.name` and `user.email`.",
            ),
            &all,
        );
    }
    if has("nothing to commit") || has("no changes added to commit") {
        return Trouble::titled(
            tr("Nothing to commit"),
            tr("Stage something to commit it."),
            &all,
        );
    }
    if has("gpg failed") || has("signing failed") {
        return Trouble::titled(
            tr("Signing failed"),
            tr(
                "GPG asks for the passphrase in its own window. Unlock the key in Terminal first, or sign with an SSH key.",
            ),
            &all,
        );
    }
    if let Some(name) = between(&all, "a branch named '", "' already exists") {
        return Trouble::titled(
            tr_with("A branch named {name} already exists", &[("name", name)]),
            tr("Choose another name, or switch to that branch."),
            &all,
        );
    }
    // The worktree was locked after the list was read (the list offers only Unlock then).
    if has("cannot remove a locked working tree") || has("cannot move a locked working tree") {
        return Trouble::titled(
            tr("This worktree is locked"),
            tr("Unlock it in **Worktrees** first."),
            &all,
        );
    }
    // File locks ask the server's Git LFS locking API: a server on this Mac (file://) has
    // none, and some servers don't offer it.
    if (has("missing protocol") && has("file://")) || has("LFS locking API") {
        return Trouble::titled(
            tr("This server can\u{2019}t lock files"),
            tr(
                "File locks need a Git LFS server that offers them, such as GitHub, GitLab or Bitbucket.",
            ),
            &all,
        );
    }
    // Anything else: git's words, tidied, with all of them under Details when there are more.
    let text = escape(&clean(&all));
    let text = if text.is_empty() {
        tr_with(
            "git ended with status {status}",
            &[("status", &status.to_string())],
        )
    } else {
        text
    };
    let details = if all.lines().count() > text.lines().count() {
        all
    } else {
        String::new()
    };
    Trouble {
        headline: None,
        text,
        details,
        kind: Kind::Other,
    }
}

/// The files git says it couldn't write or take away: locked, or in a folder the user can't
/// write in. It went on past them (`done`), or stopped, with others changed already or not.
pub fn not_written(all: &str, done: bool) -> Option<Trouble> {
    files_not_written(
        all,
        if done {
            tr(
                "They may be locked, or in a folder you can\u{2019}t write in. They stayed as they were, and show in **Changes**.",
            )
        } else {
            tr(
                "They may be locked, or in a folder you can\u{2019}t write in. Other files may have changed before git stopped: look at **Changes**.",
            )
        },
    )
}

/// The same for a patch, with what it had changed put back.
pub fn not_applied(all: &str) -> Option<Trouble> {
    files_not_written(
        all,
        tr("They may be locked, or in a folder you can\u{2019}t write in. Nothing was changed."),
    )
}

fn files_not_written(all: &str, why: String) -> Option<Trouble> {
    const SAID: [&str; 5] = [
        "unable to unlink old '",
        "unable to unlink '",
        "unable to create file ",
        "unable to write file '",
        "cannot create directory at '",
    ];
    let named = |line: &str| {
        let said = SAID.iter().find_map(|s| Some((*s, line.split_once(s)?.1)));
        let (said, rest) = said?;
        // "'name': why", "name: why" or "'name' mode 100644: why".
        let name = match said.ends_with('\'') {
            true => rest.rsplit_once('\'')?.0,
            false => rest.rsplit_once(": ")?.0,
        };
        Some(name.to_owned())
    };
    let mut files: Vec<String> = all.lines().filter_map(named).collect();
    files.sort();
    files.dedup();
    (!files.is_empty()).then(|| {
        Trouble::titled(
            tr("Git couldn\u{2019}t write these files"),
            format!("{}\n\n{why}", list(&files)),
            all,
        )
    })
}

/// The lines a server sent back with a push or fetch that went well, worth reading (a link
/// to open a pull request): not the ones that only report progress.
pub fn server_notes(stderr: &str) -> String {
    let lines: Vec<String> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("remote:"))
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && ![
                    "Resolving deltas",
                    "Counting objects",
                    "Compressing objects",
                    "Enumerating objects",
                    "Total ",
                    "Processing changes",
                ]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .map(escape)
        .collect();
    lines.join("\n")
}

/// `text` as it is in a message read as Markdown.
pub fn escape(text: &str) -> String {
    chita_ext_sdk::markdown_escape(text)
}

/// Git couldn't sign in: a missing or expired credential, a locked key. SSH's refusal
/// names the ways it tried ("Permission denied (publickey)."); a file git couldn't open
/// ("…: Permission denied") isn't one.
pub fn needs_sign_in(said: &str) -> bool {
    [
        "Authentication failed",
        "Permission denied (",
        "could not read Username",
        "could not read Password",
        "terminal prompts disabled",
        "Invalid username or token",
        "Host key verification failed",
    ]
    .iter()
    .any(|s| said.contains(s))
}

/// Git's lines as sentences: its prefixes (fatal:, error:, remote:) and hints gone, what
/// only says where it went (To …, From …) left out, each line once, the first ones only.
pub fn clean(said: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in said.lines() {
        let mut l = line.trim();
        if l.starts_with("hint:") {
            continue;
        }
        loop {
            let before = l;
            for prefix in ["fatal:", "error:", "ERROR:", "remote:", "warning:", "!"] {
                if let Some(rest) = l.strip_prefix(prefix) {
                    l = rest.trim_start();
                }
            }
            if l == before {
                break;
            }
        }
        if l.is_empty()
            || l.starts_with("To ")
            || l.starts_with("From ")
            || l == "Aborting"
            // Not when it's a failure: the stash is made before the files go in it.
            || l.starts_with("Saved working directory and index state")
            // Said once what's become of it is known.
            || l.starts_with("could not apply autostash")
            || l.starts_with("Created autostash: ")
            || l.starts_with("Please commit your changes or stash them")
            || l.starts_with("Please move or remove them")
        {
            continue;
        }
        let mut s = String::new();
        let mut chars = l.chars();
        if let Some(first) = chars.next() {
            s.extend(first.to_uppercase());
            s.push_str(chars.as_str());
        }
        if !s.ends_with(['.', '!', '?', ':', ')']) {
            s.push('.');
        }
        if !lines.contains(&s) {
            lines.push(s);
        }
        if lines.len() == 4 {
            break;
        }
    }
    lines.join("\n")
}

/// The URL git quoted ('https://github.com/o/r.git/'), if it did.
fn quoted_url(said: &str) -> Option<String> {
    let start = said.find("'http").or_else(|| said.find("'ssh://"))?;
    let rest = &said[start + 1..];
    let end = rest.find('\'')?;
    Some(rest[..end].trim_end_matches('/').to_owned())
}

/// The server's name for a URL: GitHub, GitLab and Bitbucket by name, others by host.
pub fn host_name(url: &str) -> String {
    let host = host(url);
    match host.as_str() {
        "github.com" => "GitHub".into(),
        "gitlab.com" => "GitLab".into(),
        "bitbucket.org" => "Bitbucket".into(),
        _ => host,
    }
}

/// A URL's host, without who signs in or the port.
pub fn host(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = after.split('/').next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    host.split(':').next().unwrap_or_default().to_lowercase()
}

/// Who a URL names to sign in (https://someone@github.com/…), if it does.
pub fn user_in(url: &str) -> Option<String> {
    let after = url.split_once("://")?.1;
    let authority = after.split('/').next()?;
    let (user, _) = authority.rsplit_once('@')?;
    let user = user.split(':').next().unwrap_or_default();
    // A token in the name's place, which Chita leaves out.
    (!user.is_empty() && user != "<redacted>").then(|| user.to_owned())
}

/// The scheme and host of a URL (https://github.com), as git's per-site settings name it.
pub fn site(url: &str) -> String {
    let (scheme, _) = url.split_once("://").unwrap_or(("https", ""));
    format!("{scheme}://{}", host(url))
}

/// Of git's `credential.*.username` settings (as `git config --get-regexp` prints them),
/// the one for `url`: the most specific that applies.
pub fn account_for(url: &str, settings: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in settings.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let Some(pattern) = key
            .strip_prefix("credential.")
            .and_then(|k| k.strip_suffix("username").map(|p| p.trim_end_matches('.')))
        else {
            continue;
        };
        let applies = pattern.is_empty()
            || (pattern.contains("://") && url.starts_with(pattern.trim_end_matches('/')))
            || (!pattern.contains("://") && host(url) == pattern.to_lowercase());
        if applies && best.as_ref().is_none_or(|(len, _)| pattern.len() >= *len) {
            best = Some((pattern.len(), value.trim().to_owned()));
        }
    }
    best.map(|(_, v)| v).filter(|v| !v.is_empty())
}

/// The files git says it would write over.
pub fn overwritten(said: &str) -> Vec<String> {
    listed_after(said, "would be overwritten by").unwrap_or_default()
}

/// The files git names in what it says of conflicts: those merged, deleted or renamed on one
/// side, and those a folder is in the way of.
fn in_conflict(said: &str) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for line in said.lines() {
        let name = match line.split_once("Merge conflict in ") {
            Some((_, file)) => Some(file),
            None => line
                .strip_prefix("CONFLICT (")
                .and_then(|l| l.split_once("): "))
                .and_then(|(kind, what)| match kind {
                    "modify/delete" => Some(what.split_once(" deleted in ")?.0),
                    "rename/delete" => Some(what.split_once(" renamed to ")?.0),
                    "file/directory" => {
                        Some(what.split_once("in the way of ")?.1.split_once(" from ")?.0)
                    }
                    _ => None,
                }),
        };
        files.extend(name.map(|n| n.trim().to_owned()));
    }
    files
}

/// The files git lists, one per line and indented, after the line saying `marker`.
fn listed_after(said: &str, marker: &str) -> Option<Vec<String>> {
    let mut lines = said.lines().skip_while(|l| !l.contains(marker));
    lines.next()?;
    let files: Vec<String> = lines
        .take_while(|l| l.starts_with('\t') || (l.starts_with("  ") && !l.starts_with("  (")))
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    Some(files)
}

/// What's between `start` and `end` in `said`.
fn between<'a>(said: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = said.find(start)? + start.len();
    let to = said[from..].find(end)?;
    Some(&said[from..from + to])
}

/// `items` in a row, with the user's language's separator ("a.txt, b/", "a.txt\u{3001}b/").
pub fn listed(items: &[impl AsRef<str>]) -> String {
    items
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(&tr_in("list", ", "))
}

/// Files, one per line, at most eight and how many more.
pub fn list(files: &[String]) -> String {
    list_plain(&files.iter().map(|f| escape(f)).collect::<Vec<_>>())
}

/// [`list`], for a question: its words aren't Markdown.
pub fn list_plain(files: &[String]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .take(8)
        .map(|f| format!("\u{2022} {f}"))
        .collect();
    match files.len().saturating_sub(8) {
        0 => {}
        1 => lines.push(tr("and 1 more")),
        more => lines.push(tr_with("and {count} more", &[("count", &more.to_string())])),
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_use_the_languages_separator_and_one_left_out_is_said_as_one() {
        chita_ext_sdk::l10n::register(include_str!("../extension.json"));
        let files = ["a.txt", "b/"];
        assert_eq!(listed(&files), "a.txt, b/");
        chita_ext_sdk::l10n::set_language("de");
        assert_eq!(listed(&files), "a.txt, b/");
        for language in ["ja", "zh-Hans"] {
            chita_ext_sdk::l10n::set_language(language);
            assert_eq!(listed(&files), "a.txt\u{3001}b/");
        }
        chita_ext_sdk::l10n::set_language("");
        let nine: Vec<String> = (1..=9).map(|n| format!("{n}.txt")).collect();
        assert!(list(&nine).ends_with("\nand 1 more"));
        assert!(!list(&nine[..8]).contains("more"));
        let ten: Vec<String> = (1..=10).map(|n| format!("{n}.txt")).collect();
        assert!(list(&ten).ends_with("\nand 2 more"));
    }

    #[test]
    fn files_are_named_however_git_lists_them() {
        let named = |stderr: &str, files: &[&str]| {
            let text = read(stderr, "", 1).text;
            for file in files {
                assert!(text.contains(&format!("\u{2022} {file}")), "{text}");
            }
            assert_eq!(text.matches('\u{2022}').count(), files.len(), "{text}");
        };
        // Staged, where a merge would write.
        named(
            "error: Your local changes to the following files would be overwritten by merge:\n  a.txt\n  d/b c.txt\nMerge with strategy ort failed.\n",
            &["a.txt", "d/b c.txt"],
        );
        named(
            "fatal: cannot create directory at 'conf': File exists\nerror: could not restore untracked files from stash\n",
            &["conf"],
        );
        named(
            "CONFLICT (modify/delete): a.txt deleted in o and modified in HEAD.  Version HEAD of a.txt left in tree.\nCONFLICT (rename/delete): b.txt renamed to c.txt in HEAD, but deleted in o.\nCONFLICT (file/directory): directory in the way of conf from o; moving it to conf~o instead.\nCONFLICT (content): Merge conflict in d.txt\nAutomatic merge failed; fix conflicts and then commit the result.\n",
            &["a.txt", "b.txt", "conf", "d.txt"],
        );
    }

    #[test]
    fn a_fetch_s_rejected_tag_isn_t_a_push_refused() {
        let fetch = read(
            "From https://github.com/o/r\n ! [rejected]        v1 -> v1  (would clobber existing tag)\n",
            "",
            1,
        );
        assert!(
            fetch.text.contains("would clobber existing tag"),
            "{fetch:?}"
        );
        assert_eq!(fetch.headline, None);
    }

    #[test]
    fn a_repository_the_account_cant_see_is_named_with_its_server() {
        let t = read(
            "remote: Repository not found.\nfatal: repository 'https://github.com/webgenesys-code/hub.git/' not found\n",
            "",
            128,
        );
        assert_eq!(
            t.headline.as_deref(),
            Some("GitHub can\u{2019}t find this repository")
        );
        assert_eq!(
            t.kind,
            Kind::NotFound {
                url: Some("https://github.com/webgenesys-code/hub.git".into()),
                ssh: false
            }
        );
        let ssh = read(
            "ERROR: Repository not found.\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.",
            "",
            128,
        );
        assert_eq!(
            ssh.kind,
            Kind::NotFound {
                url: None,
                ssh: true
            }
        );
    }

    #[test]
    fn common_failures_say_what_to_do() {
        let push = read(
            " ! [rejected]        develop -> develop (fetch first)\nerror: failed to push some refs to 'https://github.com/o/r.git'\nhint: Updates were rejected because the remote contains work that you do not\n",
            "",
            1,
        );
        assert_eq!(
            push.headline.as_deref(),
            Some("The branch on the server has commits you don\u{2019}t have")
        );
        assert!(push.details.contains("[rejected]"));

        let lost = read(
            "error: Your local changes to the following files would be overwritten by checkout:\n\tREADME.md\n\tsrc/a.rs\nPlease commit your changes or stash them before you switch branches.\nAborting\n",
            "",
            1,
        );
        assert_eq!(lost.headline.as_deref(), Some("Your changes would be lost"));
        assert!(lost.text.ends_with("\u{2022} README.md\n\u{2022} src/a.rs"));

        let conflict = read(
            "",
            "Auto-merging a.txt\nCONFLICT (content): Merge conflict in a.txt\nAutomatic merge failed; fix conflicts and then commit the result.\n",
            1,
        );
        assert_eq!(conflict.headline.as_deref(), Some("Conflicts"));
        assert!(conflict.text.ends_with("\u{2022} a.txt"));

        for (said, title, name) in [
            (
                "a.txt already exists, no checkout\nerror: could not restore untracked files from stash\n",
                "Files are in the way",
                "\u{2022} a.txt",
            ),
            (
                "error: Updating the following directories would lose untracked files in them:\n\td\n\nAborting\n",
                "Untracked files are in the way",
                "\u{2022} d",
            ),
        ] {
            let there = read(said, "", 1);
            assert_eq!(there.headline.as_deref(), Some(title));
            assert!(there.text.ends_with(name), "{}", there.text);
        }

        let offline = read(
            "fatal: unable to access 'https://gitlab.com/o/r.git/': Could not resolve host: gitlab.com\n",
            "",
            128,
        );
        assert_eq!(
            offline.headline.as_deref(),
            Some("Can\u{2019}t reach GitLab")
        );

        let stopped = read("", "", -1);
        assert_eq!(stopped.headline.as_deref(), Some("Git took too long"));
        assert_eq!(stopped.kind, Kind::Stopped);
        // An assertion's abort (SIGABRT) isn't a timeout; git's own fatal error isn't either.
        let aborted = read("Assertion failed: (…), function apply\n", "", 128 + 6);
        assert_eq!(
            aborted.headline.as_deref(),
            Some("Git stopped unexpectedly")
        );
        assert_eq!(aborted.kind, Kind::Stopped);
        assert_ne!(read("fatal: bad revision\n", "", 128).kind, Kind::Stopped);

        // A key SSH refused is signing in; a file git couldn't open isn't.
        let key = read(
            "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.\n",
            "",
            128,
        );
        assert_eq!(key.headline.as_deref(), Some("Git couldn\u{2019}t sign in"));
        let file = read(
            "error: open(\"secret.txt\"): Permission denied\nerror: unable to index file 'secret.txt'\n",
            "",
            128,
        );
        assert_ne!(
            file.headline.as_deref(),
            Some("Git couldn\u{2019}t sign in")
        );

        // After a rebase's conflict, Continue; the files stay listed.
        let rebase = conflict
            .clone()
            .conflicts_then("Resolve them, then Continue.");
        assert!(rebase.text.starts_with("Resolve them, then Continue."));
        assert!(rebase.text.ends_with("\u{2022} a.txt"));

        // As git 2.56 says them, with a reason and without.
        for said in [
            "fatal: cannot remove a locked working tree, lock reason: on a disk\nuse 'remove -f -f' to override or unlock first\n",
            "fatal: cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first\n",
            "fatal: cannot move a locked working tree, lock reason: on a disk\nuse 'move -f -f' to override or unlock first\n",
        ] {
            let locked = read(said, "", 128);
            assert_eq!(locked.headline.as_deref(), Some("This worktree is locked"));
            assert!(locked.details.contains("locked working tree"));
        }

        // git-lfs 3.8 locking against a server on this Mac, and a server without the API.
        for said in [
            "\nhint: The remote resolves to a file:// URL, which can only work with a\nhint: standalone transfer agent.  See section \"Using a Custom Transfer Type\nhint: without the API server\" in custom-transfers.md for details.\nLocking a.psd failed: missing protocol: \"file:///Users/me/srv.git\"\n",
            "unable to get lock ID: missing protocol: \"file:///Users/me/srv.git\"\n",
            "Remote \"origin\" does not support the Git LFS locking API. Consider disabling it with:\n  $ git config lfs.https://example.com/r.git/info/lfs.locksverify false\n",
        ] {
            let lfs = read(said, "", 2);
            assert_eq!(
                lfs.headline.as_deref(),
                Some("This server can\u{2019}t lock files")
            );
        }
    }

    #[test]
    fn a_push_keeps_what_the_server_said_to_read() {
        let said = "remote: \nremote: Create a pull request for 'feature/x' on GitHub by visiting:\nremote:      https://github.com/o/r/pull/new/feature/x\nremote: \nTo https://github.com/o/r.git\n * [new branch]      feature/x -> feature/x\n";
        assert_eq!(
            server_notes(said),
            "Create a pull request for 'feature/x' on GitHub by visiting:\nhttps://github.com/o/r/pull/new/feature/x"
        );
        assert_eq!(
            server_notes("remote: Resolving deltas: 100% (3/3)\nTo x\n"),
            ""
        );
    }

    #[test]
    fn anything_else_is_gits_words_tidied() {
        let t = read(
            "error: pathspec 'nope' did not match any file(s) known to git\nhint: maybe you meant\n",
            "",
            1,
        );
        assert_eq!(t.headline, None);
        assert_eq!(
            t.text,
            "Pathspec 'nope' did not match any file(s) known to git."
        );
        assert_eq!(escape("a_b *c* `d`"), "a\\_b \\*c\\* \\`d\\`");
        assert!(t.details.contains("hint:"));
        let short = read("fatal: not a git repository\n", "", 128);
        assert_eq!(short.text, "Not a git repository.");
        assert!(short.details.is_empty());
    }

    #[test]
    fn the_account_comes_from_the_url_or_the_most_specific_setting() {
        let url = "https://github.com/o/r.git";
        assert_eq!(
            user_in("https://someone@github.com/o/r.git").as_deref(),
            Some("someone")
        );
        assert_eq!(user_in(url), None);
        let settings = "credential.username all\ncredential.https://github.com.username work\ncredential.https://gitlab.com.username other\n";
        assert_eq!(account_for(url, settings).as_deref(), Some("work"));
        assert_eq!(
            account_for("https://example.com/x.git", settings).as_deref(),
            Some("all")
        );
        assert_eq!(account_for(url, ""), None);
        assert_eq!(
            site("https://someone@github.com:443/o/r.git"),
            "https://github.com"
        );
    }
}

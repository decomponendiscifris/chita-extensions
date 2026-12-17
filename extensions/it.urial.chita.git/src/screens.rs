//! The header line and the screens: what Chita draws for a repository (the context), the
//! Changes screen (conflicts, unstaged with the new files, staged, stashes, and the
//! commit box) and the Branches
//! screen. Pure builders over what git said; the git runs are in `lib.rs`.

use crate::repo::Outside;
use crate::status::{Kind, Mark, Status, word};
use chita_ext_sdk::{
    Action, Composer, Context, Picker, Screen, ScreenRow, Section, tr, tr_in, tr_with,
};

/// What's going on in the repository beyond the working tree: a merge, a rebase, a
/// cherry-pick, a revert or a series of patches (`am`) that stopped, or a bisect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProgress {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Patches,
    Bisect,
}

impl InProgress {
    /// The git subcommand that continues or aborts it.
    pub fn subcommand(self) -> &'static str {
        match self {
            InProgress::Merge => "merge",
            InProgress::Rebase => "rebase",
            InProgress::CherryPick => "cherry-pick",
            InProgress::Revert => "revert",
            InProgress::Patches => "am",
            InProgress::Bisect => "bisect",
        }
    }

    /// What's going on, in words ("merging").
    pub fn word(self) -> String {
        match self {
            InProgress::Merge => tr("merging"),
            InProgress::Rebase => tr("rebasing"),
            InProgress::CherryPick => tr("cherry-picking"),
            InProgress::Revert => tr("reverting"),
            InProgress::Patches => tr("applying patches"),
            InProgress::Bisect => tr("bisecting"),
        }
    }

    /// What `git status` says in words (LANG=C) about an operation that stopped, read from
    /// its lines above the changes.
    pub fn read(status: &str) -> Option<InProgress> {
        let says = |text: &str| status.lines().any(|l| l.contains(text));
        if says("rebase in progress")
            || says("You are currently rebasing")
            || says("while rebasing")
        {
            Some(InProgress::Rebase)
        } else if says("You are in the middle of an am session") {
            Some(InProgress::Patches)
        } else if says("You are currently cherry-picking")
            || says("Cherry-pick currently in progress")
        {
            Some(InProgress::CherryPick)
        } else if says("You are currently reverting") || says("Revert currently in progress") {
            Some(InProgress::Revert)
        } else if says("You have unmerged paths") || says("you are still merging") {
            Some(InProgress::Merge)
        } else if says("You are currently bisecting") {
            Some(InProgress::Bisect)
        } else {
            None
        }
    }

    /// What Abort asks before it takes the operation back.
    pub fn abort_question(self) -> String {
        match self {
            InProgress::Merge => {
                tr("Abort the merge? The repository goes back to how it was before it started.")
            }
            InProgress::Rebase if crate::keep::unrecorded() => tr(
                "Abort the rebase? The repository goes back to how it was before it started. Commits made since then leave the branch, and this repository keeps no record of them (`core.logAllRefUpdates`).",
            ),
            InProgress::Rebase => tr(
                "Abort the rebase? The repository goes back to how it was before it started; commits made since then leave the branch (Lost Commits finds them).",
            ),
            InProgress::CherryPick => tr(
                "Abort the cherry-pick? The repository goes back to how it was before it started.",
            ),
            InProgress::Revert => {
                tr("Abort the revert? The repository goes back to how it was before it started.")
            }
            InProgress::Patches => tr(
                "Abort applying the patches? The repository goes back to how it was before they were applied.",
            ),
            InProgress::Bisect => {
                tr("End the bisect? The branch it started from is checked out again.")
            }
        }
    }

    /// Why what was asked waits: the operation has to end first.
    pub fn in_the_way(self) -> String {
        match self {
            InProgress::Merge => tr("A merge is in progress: continue or abort it first."),
            InProgress::Rebase => tr("A rebase is in progress: continue or abort it first."),
            InProgress::CherryPick => {
                tr("A cherry-pick is in progress: continue or abort it first.")
            }
            InProgress::Revert => tr("A revert is in progress: continue or abort it first."),
            InProgress::Patches => tr("Patches are being applied: continue or abort first."),
            InProgress::Bisect => tr("A bisect is in progress: end it first."),
        }
    }

    /// Whether it goes on with Continue (a bisect ends instead).
    pub fn continues(self) -> bool {
        self != InProgress::Bisect
    }
}

/// A stash as `git stash list` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// "stash@{0}\u{1f}<its commit>": the place in the list and what's there, so an action on
    /// a row that's no longer up to date never reaches another stash.
    pub id: String,
    /// The message; "Discarded: …" for what Discard put away.
    pub subject: String,
    /// Seconds since 1970.
    pub time: i64,
    /// The branch it was made on ("" when git didn't say, or "(no branch)"): there is one
    /// list of stashes for the whole repository.
    pub branch: String,
    /// What it holds: the changes to tracked files, from the repository's root, then the
    /// untracked files it took (when asked for with [`Stash::untracked`]).
    pub files: Vec<StashFile>,
    /// The commit holding the untracked files it took (its third parent), if it took any.
    pub untracked: Option<String>,
}

/// A file in a stash: git's change code ('M', 'A', 'D'; '?' for an untracked file it took)
/// and the path from the repository's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashFile {
    pub code: char,
    pub path: String,
}

impl Stash {
    /// What `stash list` is asked for: with [`Stash::NAMES`], each stash's line is followed
    /// by its files' (what changed from the commit it was made on).
    pub const FORMAT: &str = "--format=%gd%x1f%H%x1f%gs%x1f%ct%x1f%P";
    pub const NAMES: [&str; 2] = ["--diff-merges=first-parent", "--name-status"];

    /// Reads `stash list` with [`Stash::FORMAT`] (and [`Stash::NAMES`]), with `-z` (names
    /// as they are, whatever they hold) or without.
    pub fn parse(output: &str) -> Vec<Stash> {
        if output.contains('\0') {
            return Self::parse_z(output);
        }
        let mut stashes: Vec<Stash> = Vec::new();
        for line in output.lines() {
            if line.contains('\u{1f}') {
                stashes.extend(Self::parse_line(line));
            } else if let Some(last) = stashes.last_mut()
                && let Some((code, path)) = line.split_once('\t')
                && let Some(code) = code.chars().next()
            {
                // A rename names both paths: the new one counts.
                let path = path.rsplit('\t').next().unwrap_or(path).to_owned();
                last.files.push(StashFile { code, path });
            }
        }
        stashes
    }

    /// `stash list -z`: each stash's fields, then each file's code and path (two for a
    /// rename or a copy: the new one counts), each ended by a NUL.
    fn parse_z(output: &str) -> Vec<Stash> {
        let mut stashes: Vec<Stash> = Vec::new();
        let mut fields = output
            .split('\0')
            .map(|f| f.trim_start_matches('\n'))
            .filter(|f| !f.is_empty());
        while let Some(field) = fields.next() {
            if field.contains('\u{1f}') {
                stashes.extend(Self::parse_line(field.trim_end()));
                continue;
            }
            let Some(code) = field.chars().next() else {
                continue;
            };
            let mut path = fields.next();
            if matches!(code, 'R' | 'C') {
                path = fields.next();
            }
            if let (Some(last), Some(path)) = (stashes.last_mut(), path) {
                last.files.push(StashFile {
                    code,
                    path: path.to_owned(),
                });
            }
        }
        stashes
    }

    /// One stash's line.
    fn parse_line(line: &str) -> Option<Stash> {
        {
            {
                let mut parts = line.split('\u{1f}');
                let place = parts.next()?.trim();
                let hash = parts.next()?.trim();
                let id = format!("{place}\u{1f}{hash}");
                let subject = parts.next()?.trim().to_owned();
                let time = parts
                    .next()
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(0);
                let untracked = parts
                    .next()
                    .and_then(|p| p.split_whitespace().nth(2))
                    .map(str::to_owned);
                // "On main: message" and "WIP on main: …": the branch and the message.
                let (branch, subject) = match subject.split_once(": ") {
                    Some((on, message)) => (
                        on.strip_prefix("WIP on ")
                            .or_else(|| on.strip_prefix("On "))
                            .unwrap_or_default()
                            .to_owned(),
                        message.to_owned(),
                    ),
                    None => (String::new(), subject),
                };
                Some(Stash {
                    id,
                    subject,
                    time,
                    branch,
                    files: Vec::new(),
                    untracked,
                })
            }
        }
    }

    /// Adds the untracked files it took, from `show --name-only --format=` of
    /// [`Stash::untracked`].
    pub fn add_untracked(&mut self, listed: &str) {
        // With `-z`, names end in NUL and may hold anything else.
        let names: Vec<&str> = if listed.contains('\0') {
            listed
                .split('\0')
                .map(|n| n.trim_start_matches('\n'))
                .collect()
        } else {
            listed.lines().collect()
        };
        self.files.extend(
            names
                .into_iter()
                .filter(|l| !l.is_empty())
                .map(|path| StashFile {
                    code: '?',
                    path: path.to_owned(),
                }),
        );
    }

    /// The row id of one of its files: its own id, then the file's path from the root.
    pub fn file_row(&self, file: &StashFile) -> String {
        format!(
            "{}\u{1f}{}{}",
            self.id,
            if file.code == '?' { 'u' } else { 't' },
            file.path
        )
    }

    /// From a row id made by [`Stash::file_row`]: the stash's place, whether the file was
    /// untracked, and its path from the root.
    pub fn file_of(id: &str) -> Option<(&str, bool, &str)> {
        let mut parts = id.splitn(3, '\u{1f}');
        let place = parts.next()?;
        let _hash = parts.next()?;
        let rest = parts.next()?;
        let untracked = rest.starts_with('u');
        Some((place, untracked, rest.get(1..)?))
    }

    /// "from main": the branch it was made on, for its row (stashes are the repository's,
    /// not a branch's); empty when git didn't say.
    pub fn made_on(&self) -> String {
        if self.branch.is_empty() || self.branch.starts_with('(') {
            String::new()
        } else {
            tr_with("from {branch}", &[("branch", &self.branch)])
        }
    }

    /// Put away by Discard, to undo.
    pub fn is_discard(&self) -> bool {
        self.subject.starts_with(DISCARD_PREFIX)
    }

    /// The title its row shows: the message, or for what Discard put away (whose message
    /// stays in English in the repository) what was discarded, in the user's language.
    pub fn title(&self) -> String {
        let Some(what) = self.subject.strip_prefix(DISCARD_PREFIX) else {
            return self.subject.clone();
        };
        if what == DISCARD_EVERYTHING {
            return tr("Discarded: everything");
        }
        if let Some(commit) = what.strip_prefix(&format!("{DISCARD_EVERYTHING} before moving to "))
        {
            return tr_with(
                "Discarded: everything before moving to {commit}",
                &[("commit", commit)],
            );
        }
        if let Some((file, commit)) = what.rsplit_once(" before restoring ") {
            return tr_with(
                "Discarded: {file} before restoring {commit}",
                &[("file", file), ("commit", commit)],
            );
        }
        if let Some((names, more)) = what.rsplit_once(" and ")
            && let Some(count) = more.strip_suffix(" more")
            && let Ok(number) = count.parse::<usize>()
        {
            if number == 1 {
                return tr_with("Discarded: {names} and 1 more", &[("names", names)]);
            }
            return tr_with(
                "Discarded: {names} and {count} more",
                &[("names", names), ("count", count)],
            );
        }
        tr_with("Discarded: {names}", &[("names", what)])
    }

    /// Its place in the list ("stash@{0}") and its commit, from a row's id.
    pub fn place(id: &str) -> (&str, &str) {
        id.split_once('\u{1f}').unwrap_or((id, ""))
    }
}

/// What Discard names its stashes (in English: the message is kept in the repository).
pub const DISCARD_PREFIX: &str = "Discarded: ";
/// What a Discard of the whole folder names its stash, after the prefix.
pub const DISCARD_EVERYTHING: &str = "everything";
/// Discarded changes are kept this long.
pub const DISCARD_KEEP_SECONDS: i64 = 7 * 24 * 3600;

/// A branch as `for-each-ref` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// "main", or "origin/main" for a remote one.
    pub name: String,
    pub current: bool,
    pub remote: bool,
    pub upstream: String,
    /// "[ahead 1, behind 2]" as git prints it, "" when nothing.
    pub track: String,
    /// The last commit's time, in seconds since 1970; 0 when git didn't say.
    pub time: i64,
    pub subject: String,
}

impl Branch {
    /// Reads `for-each-ref` with tab-separated fields: short name, HEAD mark, upstream,
    /// its track, the committer date, the subject (which may hold tabs itself) and the
    /// full ref name last.
    pub fn parse(output: &str) -> Vec<Branch> {
        output
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() < 7 {
                    return None;
                }
                let name = parts[0].trim().to_owned();
                let refname = parts[parts.len() - 1];
                // The remote's own HEAD pointer is no branch (git calls it "origin/HEAD", or
                // only "origin").
                if refname.starts_with("refs/remotes/") && refname.ends_with("/HEAD") {
                    return None;
                }
                Some(Branch {
                    name,
                    current: parts[1].trim() == "*",
                    remote: refname.starts_with("refs/remotes/"),
                    upstream: parts[2].trim().to_owned(),
                    track: parts[3].trim().to_owned(),
                    time: parts[4].trim().parse().unwrap_or(0),
                    subject: parts[5..parts.len() - 1].join("\t").trim().to_owned(),
                })
            })
            .collect()
    }
}

/// What the header shows.
/// The buttons for an operation that stopped: Continue (but for a bisect), and Abort (End
/// Bisect for one).
pub fn stopped_actions(what: InProgress) -> Vec<Action> {
    let mut actions = Vec::new();
    if what.continues() {
        actions.push(
            Action::new("continue", tr_in("operation", "Continue"))
                .symbol("play.fill")
                .prominent(),
        );
    }
    if what == InProgress::Bisect {
        actions.push(
            Action::new("bisect-good", tr("Good"))
                .symbol("hand.thumbsup")
                .prominent(),
        );
        actions.push(Action::new("bisect-bad", tr("Bad")).symbol("hand.thumbsdown"));
        actions.push(Action::new("bisect-skip", tr("Can\u{2019}t Tell")).symbol("forward"));
    }
    actions.push(if what == InProgress::Bisect {
        Action::new("abort", tr("End Bisect"))
            .symbol("xmark")
            .destructive(what.abort_question())
    } else {
        Action::new("abort", tr("Abort"))
            .symbol("xmark")
            .destructive(what.abort_question())
    });
    actions
}

/// What else the header needs: the flow's conventions, and whether there are worktrees or
/// submodules.
pub struct Around<'a> {
    pub conventions: &'a crate::flow::Conventions,
    pub worktrees: bool,
    /// A remote is on GitHub, GitLab or Bitbucket: there's the Pull Requests screen.
    pub pulls: bool,
    /// A remote is on GitHub or GitLab: there are Issues.
    pub issues: bool,
    /// A remote is on GitHub: there are Releases, and the account's Inbox.
    pub releases: bool,
    /// No remote at all: it may be published on GitHub.
    pub publish: bool,
    /// The branch the one checked out is brought up to date from.
    pub base: Option<&'a str>,
    /// Cloned with only the latest commits.
    pub shallow: bool,
    /// Cloned with files downloaded when needed.
    pub partial: bool,
    /// What's staged and in conflict outside the folder viewed.
    pub outside: &'a Outside,
}

/// The actions under the branches the header's title opens: make one, bring the one you're
/// on up to date, a pull request, the flow's steps when the repository uses git flow
/// (start, and finish or publish the branch you're on), all branches.
pub fn branch_menu(status: &Status, around: &Around<'_>) -> Vec<Action> {
    use crate::flow::Kind;
    let c = around.conventions;
    let current = status
        .branch
        .as_ref()
        .map(|b| b.head.as_str())
        .unwrap_or("");
    let mut menu = vec![
        Action::new("new-branch", tr("New Branch\u{2026}"))
            .symbol("plus")
            .group("new"),
        Action::new("worktree-add", tr("New Worktree\u{2026}"))
            .symbol("square.on.square")
            .group("new"),
        Action::new("submodule-add", tr("Add Submodule\u{2026}"))
            .symbol("rectangle.stack.badge.plus")
            .group("new"),
    ];
    if around.shallow {
        menu.push(
            Action::new("fetch-unshallow", tr("Download Full History"))
                .symbol("clock.arrow.circlepath")
                .group("bring"),
        );
    }
    if let Some(base) = around.base {
        menu.push(
            Action::new(
                format!("update-from:{base}"),
                tr_with("Update from {branch}", &[("branch", base)]),
            )
            .symbol("arrow.down.to.line.compact")
            .group("bring"),
        );
    }
    if around.pulls {
        menu.push(
            Action::new("pr-new", tr("New Pull Request\u{2026}"))
                .symbol("arrow.triangle.pull")
                .group("bring"),
        );
    }
    if around.publish {
        menu.push(
            Action::new("account-publish", tr("Publish on GitHub\u{2026}"))
                .symbol("icloud.and.arrow.up")
                .group("bring"),
        );
    }
    // Sending: somewhere else than the upstream, every tag, or over what the server has
    // when the two went apart (a rebase of commits already pushed).
    if let Some(branch) = status
        .branch
        .as_ref()
        .filter(|b| !b.initial && b.head != "(detached)")
    {
        menu.push(
            Action::new("push-to", tr("Push To\u{2026}"))
                .symbol("arrow.up.forward")
                .group("send"),
        );
        menu.push(
            Action::new("push-tags", tr("Push All Tags"))
                .symbol("tag")
                .group("send"),
        );
        // What git last did to the branch, taken back: asked about once it's known.
        menu.push(
            Action::new(
                "undo-last",
                tr_with(
                    "Undo Last Change to {branch}\u{2026}",
                    &[("branch", &branch.head)],
                ),
            )
            .symbol("arrow.uturn.backward")
            .group("undo"),
        );
        menu.push(
            Action::show_item("positions", &branch.head, tr("Earlier Positions"))
                .symbol("clock.arrow.circlepath")
                .group("undo"),
        );
        if let Some(upstream) = branch
            .upstream
            .as_deref()
            .filter(|_| branch.ahead > 0 && branch.behind > 0)
        {
            menu.push(
                Action::new("force-push", tr("Force Push\u{2026}"))
                    .symbol("exclamationmark.arrow.triangle.2.circlepath")
                    .group("send")
                    .destructive(if branch.behind == 1 {
                        tr_with(
                            "Replace {upstream} with your {branch}? The commit only the server has is taken out of it, for everyone. If someone pushed since you last fetched, nothing is replaced.",
                            &[("upstream", upstream), ("branch", &branch.head)],
                        )
                    } else {
                        tr_with(
                            "Replace {upstream} with your {branch}? The {count} commits only the server has are taken out of it, for everyone. If someone pushed since you last fetched, nothing is replaced.",
                            &[
                                ("upstream", upstream),
                                ("branch", &branch.head),
                                ("count", &branch.behind.to_string()),
                            ],
                        )
                    }),
            );
        }
    }
    if c.configured {
        for (id, title, symbol) in [
            ("flow-start-feature", tr("Start Feature\u{2026}"), "leaf"),
            (
                "flow-start-release",
                tr("Start Release\u{2026}"),
                "shippingbox",
            ),
            ("flow-start-hotfix", tr("Start Hotfix\u{2026}"), "bandage"),
        ] {
            menu.push(Action::new(id, title).symbol(symbol).group("flow"));
        }
        if let Some((kind, short)) = c.kind_of(current) {
            let names = [("name", short)];
            let title = match kind {
                Kind::Feature => tr_with("Finish Feature {name}", &names),
                Kind::Release => tr_with("Finish Release {name}", &names),
                Kind::Hotfix => tr_with("Finish Hotfix {name}", &names),
            };
            let finish = crate::flow::finish_question(kind, current, short, c);
            menu.push(
                Action::new("flow-finish-current", title)
                    .symbol("checkmark.circle")
                    .destructive(finish)
                    .group("current"),
            );
            if status.branch.as_ref().is_some_and(|b| b.upstream.is_none()) {
                menu.push(
                    Action::new(
                        "flow-publish-current",
                        tr_with("Publish {name}", &[("name", short)]),
                    )
                    .symbol("arrow.up.to.line")
                    .group("current"),
                );
            }
        }
    }
    if around.partial {
        menu.push(
            Action::new("backfill", tr("Download All Files"))
                .symbol("icloud.and.arrow.down")
                .group("repository"),
        );
    }
    menu.push(
        Action::new("sparse-folders", tr("Folders Checked Out\u{2026}"))
            .symbol("folder.badge.gearshape")
            .group("repository"),
    );
    menu.push(
        Action::new("maintenance", tr("Tidy Up Repository\u{2026}"))
            .symbol("archivebox")
            .group("repository"),
    );
    menu.push(
        Action::show_screen("branches", tr("All Branches"))
            .symbol("list.bullet")
            .group("all"),
    );
    menu
}

/// The header. `here` when the folder is below the repository's root: the changes counted
/// are the folder's.
pub fn context(
    status: &Status,
    in_progress: Option<InProgress>,
    stashes: &[Stash],
    here: bool,
    around: &Around<'_>,
) -> Context {
    let Some(branch) = &status.branch else {
        return Context::inactive();
    };
    let title = if branch.head == "(detached)" {
        tr("Detached HEAD")
    } else {
        branch.head.clone()
    };
    let mut parts = Vec::new();
    if let Some(what) = in_progress {
        let conflicts = status
            .changes
            .iter()
            .filter(|c| c.kind == Kind::Unmerged)
            .count()
            + around.outside.conflicts.len();
        let operation = what.word();
        parts.push(match conflicts {
            0 => tr_with(
                "{operation}, nothing left to resolve",
                &[("operation", &operation)],
            ),
            1 => tr_with("{operation}, 1 conflict", &[("operation", &operation)]),
            n => tr_with(
                "{operation}, {count} conflicts",
                &[("operation", &operation), ("count", &n.to_string())],
            ),
        });
    } else if branch.initial {
        parts.push(tr("no commits yet"));
    } else {
        parts.push(match &branch.upstream {
            None => tr("no upstream"),
            // Deleted on the server: nothing to be up to date with.
            Some(upstream) if branch.gone => tr_with(
                "{upstream} is gone from the server",
                &[("upstream", upstream)],
            ),
            Some(upstream) => {
                let (ahead, behind) = (branch.ahead.to_string(), branch.behind.to_string());
                match (branch.ahead, branch.behind) {
                    (0, 0) => tr_with("up to date with {upstream}", &[("upstream", upstream)]),
                    (_, 0) => tr_with(
                        "{count} ahead of {upstream}",
                        &[("count", &ahead), ("upstream", upstream)],
                    ),
                    (0, _) => tr_with(
                        "{count} behind {upstream}",
                        &[("count", &behind), ("upstream", upstream)],
                    ),
                    _ => tr_with(
                        "{ahead} ahead, {behind} behind {upstream}",
                        &[
                            ("ahead", &ahead),
                            ("behind", &behind),
                            ("upstream", upstream),
                        ],
                    ),
                }
            }
        });
    }
    let summary = crate::said::listed(&status.summary_parts());
    parts.push(match (summary.is_empty(), here) {
        (true, false) => tr("clean"),
        (true, true) => tr("clean here"),
        (false, false) => summary,
        (false, true) => tr_with("{changes} here", &[("changes", &summary)]),
    });
    // A commit takes what's staged there too.
    if !around.outside.staged.is_empty() {
        parts.push(tr_with(
            "{count} staged outside this folder",
            &[("count", &around.outside.staged.len().to_string())],
        ));
    }
    if in_progress.is_none() && !around.outside.conflicts.is_empty() {
        parts.push(tr_with(
            "{count} in conflict outside this folder",
            &[("count", &around.outside.conflicts.len().to_string())],
        ));
    }
    let (_, changed) = counts(status);
    let mut context = Context::active(title).subtitle(parts.join(" \u{00B7} "));
    if let Some(what) = in_progress {
        for action in stopped_actions(what) {
            context = context.action(action);
        }
    } else {
        // What there is to bring in or send, on the buttons themselves (the line above may
        // not fit); the one to press next stands out: Push with commits to send, else Pull
        // with commits to bring in. Committing is in Changes, beside the files.
        let (ahead, behind) = if branch.upstream.is_some() {
            (branch.ahead, branch.behind)
        } else {
            (0, 0)
        };
        let count = |n: u32| if n > 0 { n.to_string() } else { String::new() };
        let pull = Action::new("pull", tr("Pull"))
            .symbol("arrow.down")
            .badge(count(behind));
        let push = Action::new("push", tr("Push"))
            .symbol("arrow.up")
            .badge(count(ahead));
        let (push, pull) = if ahead > 0 {
            (push.prominent(), pull)
        } else if behind > 0 {
            (push, pull.prominent())
        } else {
            (push, pull)
        };
        context = context
            .action(Action::new("fetch", tr("Fetch")).symbol("arrow.down.to.line"))
            .action(pull)
            .action(push);
    }
    if changed > 0 {
        context = context.badge("changes", changed.to_string());
    }
    if stashes.iter().any(Stash::is_discard) {
        context = context
            .action(Action::new("undo-discard", tr("Undo Discard")).symbol("arrow.uturn.backward"));
    }
    // Branches, the menu and Worktrees can wait while something stopped halfway.
    if in_progress.is_none() {
        for item in branch_menu(status, around) {
            context = context.menu_item(item);
        }
        context = context.picker(Picker {
            screen: "branches".into(),
            placeholder: tr("Find a branch"),
            create: Some(
                Action::new("new-branch", tr("New Branch \u{201C}{text}\u{201D}")).symbol("plus"),
            ),
        });
    }
    let mut screens = vec![
        "changes",
        "history",
        "branches",
        "file",
        "search",
        "lost",
        "positions",
        "blame",
        "lines",
        "compare",
        "conflict",
        "locks",
    ];
    if around.worktrees {
        screens.push("worktrees");
    }
    if around.pulls {
        screens.extend([crate::pulls::LIST, crate::pulls::ONE]);
    }
    if around.issues {
        screens.extend([crate::issues::LIST, crate::issues::ONE]);
    }
    if around.releases {
        screens.extend([crate::issues::RELEASES, crate::inbox::INBOX]);
    }
    context.screens(screens)
}

/// Staged entries, and entries of any kind but ignored.
fn counts(status: &Status) -> (usize, usize) {
    let staged = status
        .changes
        .iter()
        .filter(|c| c.staged_code().is_some())
        .count();
    let changed = status
        .changes
        .iter()
        .filter(|c| c.kind != Kind::Ignored)
        .count();
    (staged, changed)
}

/// A row of Changes for the staged side of a file: the path follows, so a file both staged
/// and changed has two rows, each with its own diff.
pub const STAGED_ROW: &str = "staged:";

/// How many files each section of Changes lists before Show More, and at most: every row
/// carries what can be done with it, and a screen of twenty thousand is more than Chita
/// takes from an extension (and than anyone reads).
pub const CHANGES_FIRST: usize = 1000;
const CHANGES_MOST: usize = 4 * CHANGES_FIRST;

/// A section of Changes with `count` files, of which the first are its rows: its title says
/// how many there are, Show More asks for others, and its actions are on every one of them
/// (Chita gives an action the rows it knows).
fn whole(mut section: Section, count: usize) -> Section {
    if count <= section.rows.len() {
        return section;
    }
    for action in &mut section.actions {
        action.id.push_str(crate::ALL);
    }
    if section.rows.len() < CHANGES_MOST {
        section = section
            .action(Action::new(chita_ext_sdk::MORE, tr("Show More")).symbol("arrow.down.to.line"));
    }
    section.total = Some(count);
    section
}

/// The Changes screen. `root` is the repository's root, where the status paths start;
/// `last_message` the last commit's whole message (none before the first commit), which
/// Amend starts from; `more` how many times Show More was asked for. `outside` is listed
/// apart, only to see: git takes it into the next commit, and commands here can't reach it.
pub fn changes(
    status: &Status,
    outside: &Outside,
    root: &str,
    in_progress: Option<InProgress>,
    stashes: &[Stash],
    last_message: Option<&str>,
    more: u32,
) -> Screen {
    let limit = (CHANGES_FIRST << more.min(8)).min(CHANGES_MOST);
    let root = root.trim_end_matches('/');
    let full = |path: &str| format!("{root}/{}", path.trim_end_matches('/'));
    let name = |path: &str| path.trim_end_matches('/').to_owned();
    let mut screen = Screen::new()
        .multiple()
        .inspector("diff")
        .detail_beside()
        .empty(tr("Nothing changed since the last commit."));

    let (staged, _) = counts(status);
    if let Some(what) = in_progress {
        for action in stopped_actions(what) {
            screen = screen.toolbar(action);
        }
    } else {
        screen = screen.toolbar(
            Action::new("stash-menu", tr("Stash"))
                .symbol("tray.and.arrow.down")
                .menu(vec![
                    Action::new("stash-save", tr("Stash All\u{2026}"))
                        .symbol("tray.and.arrow.down"),
                    Action::new("stash-staged", tr("Stash What\u{2019}s Staged\u{2026}"))
                        .symbol("tray.and.arrow.down.fill"),
                    Action::new(
                        "stash-keep-staged",
                        tr("Stash All but What\u{2019}s Staged\u{2026}"),
                    )
                    .symbol("tray"),
                ]),
        );
        screen = screen.toolbar(
            Action::new("clean-menu", tr("Clean Up"))
                .symbol("xmark.bin")
                .menu(vec![
                    Action::new("clean-untracked", tr("Remove Untracked Files\u{2026}"))
                        .symbol("doc.badge.ellipsis"),
                    Action::new("clean-ignored", tr("Remove Ignored Files\u{2026}"))
                        .symbol("eye.slash"),
                ]),
        );
        // The last commit, while it's only here.
        if let Some(branch) = status
            .branch
            .as_ref()
            .filter(|b| !b.initial && (b.upstream.is_none() || b.ahead > 0))
            && last_message.is_some()
            && branch.head != "(detached)"
        {
            screen = screen.toolbar(
                Action::new("undo-commit", tr("Undo Last Commit"))
                    .symbol("arrow.uturn.backward.circle")
                    .asking(tr(
                        "Take the last commit back? Its changes stay, staged, to commit again.",
                    )),
            );
        }
        screen = screen.toolbar(
            Action::new("commit-with", tr("Commit With\u{2026}"))
                .symbol("person.2.badge.gearshape"),
        );
        let mut composer = Composer::new(
            tr("What changed, and why"),
            Action::new("commit", tr("Commit"))
                .symbol("checkmark.circle")
                .prominent(),
        )
        .check("commit-check");
        if staged == 0 && outside.staged.is_empty() {
            composer = composer.blocked(tr("Stage something to commit it."));
        }
        if let Some(last) = last_message {
            composer = composer.toggle(
                tr("Amend"),
                "amend",
                last.trim_end(),
                tr("Replaces the last commit with its message changed and what\u{2019}s staged added. Not for commits already pushed."),
            );
        }
        screen = screen.composer(composer);
    }
    if stashes.iter().any(Stash::is_discard) {
        screen = screen.toolbar(
            Action::new("undo-discard", tr("Undo Discard")).symbol("arrow.uturn.backward"),
        );
    }

    let mut conflicts = Section::new("conflicts", tr("Conflicts"))
        .help(tr(
            "Files both sides changed in the same place: fix each one, then Mark Resolved.",
        ))
        .action(Action::new("resolve", tr("Mark All Resolved")).symbol("checkmark"));
    let mut unstaged = Section::new("unstaged", tr("Unstaged"))
        .on_drop(Action::new("unstage", tr("Unstage")))
        .help(tr("Edits, deletions and new files not staged yet: a commit now leaves them out. A new file is one git has never recorded."))
        .action(Action::new("stage", tr("Stage All")).symbol("plus.circle"))
        .action(Action::new("discard", tr("Discard All")).symbol("arrow.uturn.backward").destructive(
            tr("Discard every change not staged? A copy is kept for a week: Undo Discard brings it back."),
        ));
    let mut staged_section = Section::new("staged", tr("Staged"))
        .help(if outside.staged.is_empty() {
            tr("What goes into the next commit: Commit records these and nothing else.")
        } else {
            tr("What goes into the next commit, with what\u{2019}s staged outside this folder.")
        })
        .action(Action::new("unstage", tr("Unstage All")).symbol("minus.circle"))
        .on_drop(Action::new("stage", tr("Stage")));
    let stash_selected =
        || Action::new("stash-selected", tr("Stash\u{2026}")).symbol("tray.and.arrow.down");
    let stage = || {
        Action::new("stage", tr("Stage"))
            .symbol("plus.circle")
            .key("space")
    };
    let discard = |what: &str| {
        Action::new("discard", tr("Discard"))
            .symbol("arrow.uturn.backward")
            .key("delete")
            .destructive(tr_with(
                "Discard the changes to {name} that aren\u{2019}t staged? What\u{2019}s staged stays. A copy is kept for a week: Undo Discard brings it back.",
                &[("name", what)],
            ))
    };
    let open_compare = || {
        Action::new("open-compare", tr("Open in Compare App"))
            .symbol("rectangle.split.2x1")
            .for_one()
            .group("app")
    };
    let (mut in_conflict, mut not_staged, mut in_stage) = (0, 0, 0);
    for change in &status.changes {
        let title = name(&change.path);
        match &change.kind {
            Kind::Unmerged => {
                in_conflict += 1;
                if conflicts.rows.len() >= limit {
                    continue;
                }
                let path = full(&change.path);
                let choose =
                    Action::show_item(crate::CONFLICT, &path, tr("Choose at Each Place\u{2026}"))
                        .symbol("arrow.triangle.merge");
                let primary = choose.id.clone();
                conflicts = conflicts.row(
                    ScreenRow::file(path, title)
                        .subtitle(tr("Conflict"))
                        .symbol("exclamationmark.triangle.fill", "red")
                        .action(choose)
                        .action(
                            Action::new("conflict-file-current", tr("Keep Current Version"))
                                .symbol("arrow.left.circle")
                                .group("whole"),
                        )
                        .action(
                            Action::new("conflict-file-incoming", tr("Keep Incoming Version"))
                                .symbol("arrow.right.circle")
                                .group("whole"),
                        )
                        .action(
                            Action::new("open-merge", tr("Merge in Compare App"))
                                .symbol("rectangle.split.3x1")
                                .for_one()
                                .group("app"),
                        )
                        .action(
                            Action::new("resolve", tr("Mark Resolved"))
                                .symbol("checkmark")
                                .key("space"),
                        )
                        .primary(primary),
                );
            }
            Kind::Untracked => {
                not_staged += 1;
                if unstaged.rows.len() >= limit {
                    continue;
                }
                unstaged = unstaged.row(
                    ScreenRow::file(full(&change.path), title.clone())
                        .subtitle(if change.path.ends_with('/') {
                            tr("New folder")
                        } else {
                            tr("New")
                        })
                        .symbol("questionmark.circle.fill", "gray")
                        .action(stage())
                        .action(Action::new("ignore", tr("Ignore")).symbol("eye.slash"))
                        .action(stash_selected())
                        .action(discard(&title))
                        .primary("stage"),
                );
            }
            Kind::Ignored => {}
            Kind::Tracked { renamed_from, .. } => {
                in_stage += usize::from(change.staged_code().is_some());
                not_staged += usize::from(change.unstaged_code().is_some());
                if let Some(code) = change.staged_code()
                    && staged_section.rows.len() < limit
                {
                    let subtitle = match renamed_from {
                        Some(from) => tr_with(
                            "{change} from {path}",
                            &[("change", &word(code)), ("path", from)],
                        ),
                        None => word(code),
                    };
                    let (symbol, color) = mark(code);
                    let mut row = ScreenRow::file(full(&change.path), title.clone())
                        .subtitle(subtitle)
                        .symbol(symbol, color)
                        .action(
                            Action::new("unstage", tr("Unstage"))
                                .symbol("minus.circle")
                                .key("space"),
                        )
                        .action(stash_selected())
                        .action(open_compare())
                        .primary("unstage");
                    row.id = format!("{STAGED_ROW}{}", row.path);
                    staged_section = staged_section.row(row);
                }
                if let Some(code) = change.unstaged_code()
                    && unstaged.rows.len() < limit
                {
                    let (symbol, color) = mark(code);
                    unstaged = unstaged.row(
                        ScreenRow::file(full(&change.path), title.clone())
                            .subtitle(word(code))
                            .symbol(symbol, color)
                            .action(stage())
                            .action(stash_selected())
                            .action(open_compare())
                            .action(discard(&title))
                            .primary("stage"),
                    );
                }
            }
        }
    }
    for (section, count) in [
        (conflicts, in_conflict),
        (unstaged, not_staged),
        (staged_section, in_stage),
    ] {
        if !section.rows.is_empty() {
            screen = screen.section(whole(section, count));
        }
    }
    for (id, title, help, paths, symbol, color) in [
        (
            "outside-conflicts",
            tr("Conflicts Outside This Folder"),
            tr("Open the repository\u{2019}s top folder to fix these."),
            &outside.conflicts,
            "exclamationmark.triangle.fill",
            "red",
        ),
        (
            "outside-staged",
            tr("Staged Outside This Folder"),
            tr("Commit records these too. Open the repository\u{2019}s top folder to change them."),
            &outside.staged,
            "checkmark.circle",
            "gray",
        ),
    ] {
        if paths.is_empty() {
            continue;
        }
        let mut section = Section::new(id, title).help(help);
        for path in paths.iter().take(limit) {
            section =
                section.row(ScreenRow::new(format!("outside:{path}"), path).symbol(symbol, color));
        }
        screen = screen.section(whole(section, paths.len()));
    }
    if !stashes.is_empty() {
        let mut section = Section::new("stashes", tr("Stashes"))
        .help(tr("Changes put away to bring back later, kept for the whole repository, not for one branch. Select one to see what\u{2019}s inside."));
        for stash in stashes {
            let row = if stash.is_discard() {
                ScreenRow::new(stash.id.clone(), stash.title())
                    .subtitle(tr("kept a week"))
                    .time(stash.time)
                    .symbol("arrow.uturn.backward.circle", "orange")
                    .action(
                        Action::new("stash-pop", tr("Restore"))
                            .symbol("arrow.uturn.backward")
                            .prominent(),
                    )
                    .action(
                        Action::new("stash-drop", tr("Forget"))
                            .symbol("trash")
                            .key("delete")
                            .destructive(tr("Forget these discarded changes for good?")),
                    )
                    .primary("stash-pop")
            } else {
                ScreenRow::new(stash.id.clone(), stash.title())
                    .subtitle(stash.made_on())
                    .time(stash.time)
                    .symbol("tray.full", "blue")
                    .action(
                        Action::new("stash-pop", tr("Pop"))
                            .symbol("tray.and.arrow.up")
                            .prominent(),
                    )
                    .action(Action::new("stash-apply", tr("Apply")).symbol("doc.on.doc"))
                    .action(
                        Action::new("stash-branch", tr("New Branch from Stash\u{2026}"))
                            .symbol("arrow.triangle.branch"),
                    )
                    .action(
                        Action::new("stash-drop", tr("Drop"))
                            .symbol("trash")
                            .key("delete")
                            .destructive(tr("Drop this stash for good?")),
                    )
                    .primary("stash-pop")
            };
            // Its files under it, each with its own diff.
            let row = stash.files.iter().fold(row, |row, file| {
                let (symbol, color) = if file.code == '?' {
                    ("questionmark.circle.fill", "gray")
                } else {
                    mark(file.code)
                };
                row.child(
                    ScreenRow::new(stash.file_row(file), file.path.clone())
                        .subtitle(if file.code == '?' {
                            tr("New")
                        } else {
                            word(file.code)
                        })
                        .symbol(symbol, color),
                )
            });
            section = section.row(row);
        }
        screen = screen.section(section);
    }
    screen
}

/// The symbol and colour of a change's code.
fn mark(code: char) -> (&'static str, &'static str) {
    Mark::of(code)
        .symbol()
        .unwrap_or(("pencil.circle.fill", "orange"))
}

/// What the rows of branches need to know to say what can be done with each.
pub struct Offers<'a> {
    /// The branch checked out ("" for none).
    pub current: &'a str,
    /// There are pull requests.
    pub pulls: bool,
}

impl Offers<'_> {
    /// What can be done with a branch besides checking it out: `id` is its row's
    /// ("local:…", "remote:…").
    pub fn actions(&self, id: &str, name: &str) -> Vec<Action> {
        let mut actions = vec![
            Action::new("branch-from", tr("New Branch from Here\u{2026}"))
                .symbol("plus")
                .group("from"),
        ];
        if self.pulls {
            actions.push(
                Action::new("pr-new", tr("New Pull Request\u{2026}"))
                    .symbol("arrow.triangle.pull")
                    .group("from"),
            );
        }
        if !self.current.is_empty() && name != self.current {
            let names = [("branch", self.current)];
            actions.push(
                Action::new("merge", tr_with("Merge into {branch}", &names))
                    .symbol("arrow.triangle.merge")
                    .group("into"),
            );
            actions.push(
                Action::new(
                    "merge-with",
                    tr_with("Merge into {branch} With\u{2026}", &names),
                )
                .symbol("arrow.triangle.merge")
                .group("into"),
            );
            actions.push(
                Action::new("rebase", tr_with("Rebase {branch} onto This", &names))
                    .symbol("arrow.uturn.up")
                    .group("into"),
            );
        }
        let branch = [("branch", name)];
        if id.starts_with("remote:") {
            actions.push(
                Action::new("delete-remote-branch", tr("Delete from the Server"))
                    .symbol("trash")
                    .group("change")
                    .destructive(tr_with(
                        "Delete {branch} from the server? It goes for everyone who uses the repository.",
                        &branch,
                    )),
            );
            return actions;
        }
        actions.push(
            Action::new("rename-branch", tr("Rename\u{2026}"))
                .symbol("pencil")
                .group("change"),
        );
        if name != self.current {
            actions.push(
                Action::new("delete-branch", tr("Delete"))
                    .symbol("trash")
                    .group("change")
                    .destructive(tr_with(
                        "Delete the branch {branch} from this Mac?",
                        &branch,
                    )),
            );
        }
        actions
    }
}

/// A branch's row.
fn branch_row(branch: &Branch, subtitle: String, offers: &Offers) -> ScreenRow {
    let id = format!(
        "{}:{}",
        if branch.remote { "remote" } else { "local" },
        branch.name
    );
    let mut row = ScreenRow::new(id.clone(), branch.name.clone())
        .subtitle(subtitle)
        .time(branch.time);
    row = if branch.current {
        row.symbol("checkmark.circle.fill", "green")
    } else {
        row.symbol(
            if branch.remote {
                "cloud"
            } else {
                "arrow.triangle.branch"
            },
            "gray",
        )
        .action(
            Action::new("checkout", tr("Check Out"))
                .symbol("arrow.right.circle")
                .group("checkout"),
        )
        .primary("checkout")
    };
    for action in offers.actions(&id, &branch.name) {
        row = row.action(action);
    }
    if !branch.current {
        row = row.action(
            Action::show_item("compare", &branch.name, tr("Compare with Current"))
                .symbol("arrow.left.arrow.right")
                .group("compare"),
        );
    }
    if !branch.remote {
        row = row.action(
            Action::show_item("positions", &branch.name, tr("Earlier Positions"))
                .symbol("clock.arrow.circlepath")
                .group("compare"),
        );
    }
    if !branch.remote {
        row = row.action(
            Action::new("follow", tr("Server Branch to Follow\u{2026}"))
                .symbol("arrow.left.arrow.right")
                .group("server"),
        );
        if !branch.upstream.is_empty() {
            row = row.action(
                Action::new(
                    "unfollow",
                    tr_with("Stop Following {branch}", &[("branch", &branch.upstream)]),
                )
                .symbol("minus.circle")
                .group("server"),
            );
        }
    }
    row
}

/// The branches as the header's title shows them: the one checked out, the others with the
/// latest first, then those only on the server.
pub fn branch_picker(list: &[Branch], offers: &Offers) -> Screen {
    let mut latest: Vec<&Branch> = list.iter().collect();
    latest.sort_by_key(|b| (!b.current, -b.time));
    let mut local = Section::new("local", "");
    let mut remote = Section::new("remote", tr("On the Server"));
    for branch in latest {
        if !branch.remote {
            // The list shows no badge: the current branch's mark in words too.
            let mut line = Vec::new();
            if branch.current {
                line.push(tr("current"));
            }
            if !branch.track.is_empty() {
                line.push(track(&branch.track));
            }
            local = local.row(branch_row(branch, line.join(" \u{00B7} "), offers));
        } else if !list.iter().any(|b| {
            !b.remote
                && (b.upstream == branch.name
                    || branch
                        .name
                        .split_once('/')
                        .is_some_and(|(_, n)| n == b.name))
        }) {
            remote = remote.row(branch_row(branch, String::new(), offers));
        }
    }
    let mut screen = Screen::new().empty(tr("No branches yet: the first commit makes one."));
    for section in [local, remote] {
        if !section.rows.is_empty() {
            screen = screen.section(section);
        }
    }
    screen
}

/// The Branches screen.
pub fn branches(list: &[Branch], offers: &Offers) -> Screen {
    let mut screen = Screen::new()
        .inspector("branch-log")
        .empty(tr("No branches yet: the first commit makes one."))
        .toolbar(
            Action::new("new-branch", tr("New Branch\u{2026}"))
                .symbol("plus")
                .prominent(),
        );
    let mut local = Section::new("local", tr("Branches"));
    let mut remote = Section::new("remote", tr("Branches on Servers"));
    for branch in list {
        let mut parts = Vec::new();
        if !branch.upstream.is_empty() {
            parts.push(if branch.track.is_empty() {
                tr_with(
                    "up to date with {upstream}",
                    &[("upstream", &branch.upstream)],
                )
            } else {
                format!("{} {}", branch.upstream, track(&branch.track))
            });
        }
        if !branch.subject.is_empty() {
            parts.push(branch.subject.clone());
        }
        let mut row = branch_row(branch, parts.join(" \u{00B7} "), offers);
        if branch.current {
            row = row.badge(tr("current"));
        }
        if branch.remote {
            remote = remote.row(row);
        } else {
            local = local.row(row);
        }
    }
    for section in [local, remote] {
        if !section.rows.is_empty() {
            screen = screen.section(section);
        }
    }
    screen
}

/// How a branch stands against its upstream as git prints it ("[ahead 1, behind 2]",
/// "[gone]"), in the user's language; what git says otherwise stays as it is.
fn track(said: &str) -> String {
    let Some(inner) = said.strip_prefix('[').and_then(|t| t.strip_suffix(']')) else {
        return said.to_owned();
    };
    let parts: Vec<String> = inner
        .split(", ")
        .map(|part| {
            if part == "gone" {
                tr("gone")
            } else if let Some(n) = part.strip_prefix("ahead ") {
                tr_with("ahead {count}", &[("count", n)])
            } else if let Some(n) = part.strip_prefix("behind ") {
                tr_with("behind {count}", &[("count", n)])
            } else {
                part.to_owned()
            }
        })
        .collect();
    format!("[{}]", crate::said::listed(&parts))
}

/// The header's account menu, for a repository on github.com: the account it signs in as,
/// the others git can sign in as to choose from, the default again when the repository
/// chose one, and Settings › Accounts. `None` without accounts.
pub fn account_menu(accounts: &[chita_ext_sdk::Account]) -> Option<Action> {
    let current = accounts.iter().find(|a| a.current);
    if accounts.is_empty() {
        return None;
    }
    let mut items: Vec<Action> = accounts
        .iter()
        .filter(|a| a.usable)
        .map(|a| {
            let mut item = Action::new(format!("use-account:{}", a.login), a.login.clone())
                .group("accounts")
                .checked(a.current);
            if !a.email.is_empty() {
                item.title = format!("{} \u{2014} {}", a.login, a.email);
            }
            item
        })
        .collect();
    if current.is_some_and(|a| a.chosen)
        && let Some(default) = accounts.iter().find(|a| a.default)
    {
        items.push(
            Action::new(
                "use-account:",
                tr_with(
                    "Use the Default Account ({account})",
                    &[("account", &default.login)],
                ),
            )
            .group("default"),
        );
    }
    items.push(
        Action::new(
            chita_ext_sdk::ACCOUNTS_SETTINGS,
            tr("Account Settings\u{2026}"),
        )
        .group("settings"),
    );
    let title = current.map_or_else(|| tr("No Account"), |a| a.login.clone());
    Some(
        Action::new("account", title)
            .symbol("person.crop.circle")
            .menu(items),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Status;

    #[test]
    fn stashes_and_branches_are_read_from_gits_lines() {
        let stashes = Stash::parse(
            "stash@{0}\u{1f}aaa111\u{1f}On main: Discarded: a.txt\u{1f}1700000000\nstash@{1}\u{1f}bbb222\u{1f}WIP on main: 1a2b3c work\u{1f}1699000000\n",
        );
        assert_eq!(stashes.len(), 2);
        assert!(stashes[0].is_discard() && stashes[0].subject == "Discarded: a.txt");
        assert_eq!(
            (stashes[1].subject.as_str(), stashes[1].time),
            ("1a2b3c work", 1699000000)
        );
        assert_eq!(
            (stashes[0].branch.as_str(), stashes[1].made_on().as_str()),
            ("main", "from main")
        );
        // With its files: what changed, and the untracked files it took.
        let mut listed = Stash::parse(
            "stash@{0}\u{1f}aaa111\u{1f}On main: Half\u{1f}1700000000\u{1f}p1 p2 p3\n\nM\tsrc/a.rs\nR100\told.rs\tnew.rs\nstash@{1}\u{1f}bbb\u{1f}On main: x\u{1f}1\u{1f}p1 p2\n",
        );
        assert_eq!(listed[0].untracked.as_deref(), Some("p3"));
        assert!(listed[1].untracked.is_none() && listed[1].files.is_empty());
        listed[0].add_untracked("notes.txt\n");
        let files: Vec<(char, &str)> = listed[0]
            .files
            .iter()
            .map(|f| (f.code, f.path.as_str()))
            .collect();
        assert_eq!(
            files,
            vec![('M', "src/a.rs"), ('R', "new.rs"), ('?', "notes.txt")]
        );
        // The same with -z, as git 2.56 writes it: names with a newline or a quote whole.
        let mut z = Stash::parse(
            "stash@{0}\u{1f}aaa111\u{1f}On main: Half\u{1f}1700000000\u{1f}p1 p2 p3\0\nM\0src/a \"q\".rs\0R100\0old.rs\0new\nline.rs\0\0stash@{1}\u{1f}bbb\u{1f}On main: x\u{1f}1\u{1f}p1 p2\0",
        );
        assert_eq!(z.len(), 2);
        z[0].add_untracked("\nnotes \"1\".txt\0");
        let files: Vec<(char, &str)> = z[0]
            .files
            .iter()
            .map(|f| (f.code, f.path.as_str()))
            .collect();
        assert_eq!(
            files,
            vec![
                ('M', "src/a \"q\".rs"),
                ('R', "new\nline.rs"),
                ('?', "notes \"1\".txt")
            ]
        );
        assert!(z[1].files.is_empty() && z[1].subject == "x");
        let row = listed[0].file_row(&listed[0].files[2]);
        assert_eq!(Stash::file_of(&row), Some(("stash@{0}", true, "notes.txt")));
        assert_eq!(Stash::file_of("stash@{0}\u{1f}aaa111"), None);
        let list = Branch::parse(
            "main\t*\torigin/main\t[ahead 1]\t1699000000\tFix it\trefs/heads/main\n\
             feature\t \t\t\t1700000000\tStart\tthe\tsubject\trefs/heads/feature\n\
             origin/HEAD\t \t\t\t\t\trefs/remotes/origin/HEAD\n\
             origin/main\t \t\t\t1699000000\tFix it\trefs/remotes/origin/main\n",
        );
        assert_eq!(list.len(), 3);
        assert!(list[0].current && !list[0].remote && list[0].track == "[ahead 1]");
        assert!(list[2].remote && list[2].name == "origin/main");
        assert_eq!(
            (list[1].subject.as_str(), list[1].time),
            ("Start\tthe\tsubject", 1_700_000_000)
        );
        let offers = Offers {
            current: "main",
            pulls: true,
        };
        let screen = branches(&list, &offers);
        assert_eq!(screen.sections[0].rows[0].badge, "current");
        let ids =
            |row: &ScreenRow| -> Vec<String> { row.actions.iter().map(|a| a.id.clone()).collect() };
        assert_eq!(
            ids(&screen.sections[0].rows[0]),
            [
                "branch-from",
                "pr-new",
                "rename-branch",
                "show-screen:positions/main",
                "follow",
                "unfollow"
            ]
        );
        assert_eq!(
            ids(&screen.sections[0].rows[1]),
            [
                "checkout",
                "branch-from",
                "pr-new",
                "merge",
                "merge-with",
                "rebase",
                "rename-branch",
                "delete-branch",
                "show-screen:compare/feature",
                "show-screen:positions/feature",
                "follow"
            ]
        );
        // The title's list: the one you're on, then the latest; a branch that's here isn't
        // listed again as the server's.
        let picker = branch_picker(&list, &offers);
        let names: Vec<&str> = picker
            .sections
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.title.as_str()))
            .collect();
        assert_eq!(names, ["main", "feature"]);
        // The current one says so in words, not only by its mark.
        let says: Vec<&str> = picker.sections[0]
            .rows
            .iter()
            .map(|r| r.subtitle.as_str())
            .collect();
        assert!(says[0].starts_with("current"), "{says:?}");
        assert!(!says[1].contains("current"), "{says:?}");
        assert_eq!(screen.sections[0].rows[1].primary, "checkout");
        assert_eq!(screen.sections[1].title, "Branches on Servers");
    }

    #[test]
    fn the_changes_screen_sorts_what_git_said_into_sections() {
        let status = Status::parse(
            b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +1 -0\0\
              1 M. N... 100644 100644 100644 h h staged.txt\0\
              1 .M N... 100644 100644 100644 h h changed.txt\0\
              1 MM N... 100644 100644 100644 h h both.txt\0\
              u UU N... 100644 100644 100644 100644 h h h conflict.txt\0\
              ? new.txt\0\
              ! build/\0",
        );
        let stashes = Stash::parse("stash@{0}\u{1f}ccc333\u{1f}On main: Discarded: x\u{1f}1\n");
        let screen = changes(
            &status,
            &Outside::default(),
            "/repo",
            None,
            &stashes,
            Some("Last\n\nBody\n"),
            0,
        );
        let titles: Vec<&str> = screen.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["Conflicts", "Unstaged", "Staged", "Stashes"]);
        let rows = |i: usize| -> Vec<&str> {
            screen.sections[i]
                .rows
                .iter()
                .map(|r| r.title.as_str())
                .collect()
        };
        // New files are among the unstaged; a file staged and changed has a row on each
        // side, told apart by its id.
        assert_eq!(rows(1), vec!["changed.txt", "both.txt", "new.txt"]);
        assert_eq!(rows(2), vec!["staged.txt", "both.txt"]);
        assert_eq!(screen.sections[1].rows[1].id, "/repo/both.txt");
        assert_eq!(screen.sections[2].rows[1].id, "staged:/repo/both.txt");
        assert_eq!(screen.sections[2].rows[1].path, "/repo/both.txt");
        let new = &screen.sections[1].rows[2];
        assert_eq!(
            new.actions
                .iter()
                .map(|a| (a.id.as_str(), a.key.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("stage", "space"),
                ("ignore", ""),
                ("stash-selected", ""),
                ("discard", "delete")
            ]
        );
        assert_eq!(screen.detail, "beside");
        assert!(screen.toolbar.iter().any(|a| a.id == "undo-discard"));
        assert!(!screen.toolbar.iter().any(|a| a.id == "commit"));
        let composer = screen.composer.as_ref().unwrap();
        assert_eq!(
            (composer.send.id.as_str(), composer.blocked.as_str()),
            ("commit", "")
        );
        assert_eq!(composer.toggle.as_ref().unwrap().initial, "Last\n\nBody");
        assert_eq!(screen.rows(), 7);
        // Nothing staged: the box says so; before the first commit there's nothing to amend;
        // while a merge is stopped, its steps replace the box.
        let fresh = changes(
            &Status::parse(b"? a\0"),
            &Outside::default(),
            "/repo",
            None,
            &[],
            None,
            0,
        );
        let composer = fresh.composer.as_ref().unwrap();
        assert!(!composer.blocked.is_empty() && composer.toggle.is_none());
        assert!(
            changes(
                &status,
                &Outside::default(),
                "/repo",
                Some(InProgress::Merge),
                &[],
                None,
                0
            )
            .composer
            .is_none()
        );

        let plain = crate::flow::Conventions::parse("", "main");
        let around = Around {
            conventions: &plain,
            worktrees: false,
            pulls: false,
            issues: false,
            releases: false,
            publish: false,
            base: Some("trunk"),
            shallow: false,
            partial: false,
            outside: &Outside::default(),
        };
        let header = context(&status, None, &stashes, false, &around);
        // Worktrees isn't offered without any; the branch menu offers git flow, never assumes it.
        assert_eq!(
            header.screens.as_deref().unwrap(),
            [
                "changes",
                "history",
                "branches",
                "file",
                "search",
                "lost",
                "positions",
                "blame",
                "lines",
                "compare",
                "conflict",
                "locks"
            ]
        );
        let menu: Vec<&str> = header.menu.iter().map(|a| a.id.as_str()).collect();
        assert!(
            menu.contains(&"new-branch")
                && menu.contains(&"update-from:trunk")
                && header
                    .picker
                    .as_ref()
                    .is_some_and(|p| p.screen == "branches")
                && !menu.contains(&"flow-start-feature")
        );
        assert!(header.active && header.title == "main");
        assert_eq!(
            header.subtitle,
            "1 ahead of origin/main \u{00B7} 1 in conflict, 2 staged, 2 modified, 1 untracked"
        );
        assert_eq!(header.badges.get("changes").map(String::as_str), Some("5"));
        assert!(header.actions.iter().any(|a| a.id == "undo-discard"));
        // The counts are on the buttons; with commits to send, Push is the one to press.
        // Committing is in Changes only.
        let shown = |header: &Context| -> Vec<(String, String)> {
            header
                .actions
                .iter()
                .filter(|a| ["pull", "push", "commit"].contains(&a.id.as_str()))
                .map(|a| (format!("{}{}", a.title, a.badge), a.style.clone()))
                .collect()
        };
        let pair = |title: &str, style: &str| (title.to_owned(), style.to_owned());
        assert_eq!(
            shown(&header),
            vec![pair("Pull", ""), pair("Push1", "prominent")]
        );
        assert!(!header.actions.iter().any(|a| a.id == "commit"));
        // Ahead and behind: Push first.
        let committed = Status::parse(
            b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0",
        );
        assert_eq!(
            shown(&context(&committed, None, &[], false, &around)),
            vec![pair("Pull3", ""), pair("Push2", "prominent")]
        );
        // Behind only: Pull.
        let behind = Status::parse(
            b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +0 -3\0",
        );
        assert_eq!(
            shown(&context(&behind, None, &[], false, &around)),
            vec![pair("Pull3", "prominent"), pair("Push", "")]
        );

        let merging = context(&status, Some(InProgress::Merge), &[], false, &around);
        assert!(merging.subtitle.starts_with("merging, 1 conflict"));
        assert_eq!(
            merging
                .actions
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["continue", "abort"]
        );
        assert!(!context(&Status::default(), None, &[], false, &around).active);
    }
}

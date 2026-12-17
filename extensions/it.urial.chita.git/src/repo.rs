//! What the header, the screens, the column and the panel know about the repository, in two
//! parts kept apart:
//!
//! - [`Snapshot`], what the files are like (`git status`): read once for a folder and a
//!   revision (Chita's, which changes when something in the folder does, a command runs, or
//!   the user comes back to the folder), so asking all four together costs one `git status`.
//! - [`Refs`], what git itself keeps (branches, stashes, settings, an operation that
//!   stopped…): true while git's own files stay as they were, which Chita says without
//!   running git ([`chita_ext_sdk::repository_stamps`]). A file saved in the folder changes
//!   none of them, so it costs one `git status` and nothing else.
//!
//! Commands start from nothing kept ([`forget`]): they change it. In another host (the
//! commands' lane has its own), what's kept is checked against the stamps as here.
//!
//! The status covers the viewed folder (`-- .`): what the column shows, and what Changes
//! lists and acts on. In a big repository a deep folder costs a fraction of the whole.

use crate::flow::Conventions;
use crate::said::Trouble;
use crate::screens::{Branch, InProgress, Stash};
use crate::status::Status;
use crate::{git, git_ok};
use chita_ext_sdk::{Stamps, tr};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::ops::Deref;
use std::rc::Rc;

/// Why a folder has no repository to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not in a repository.
    None,
    /// Git won't open it: it belongs to another user (`safe.directory`). What git said.
    Unsafe(String),
    /// Git didn't end in the time it's given: its files aren't on this Mac (iCloud gets them
    /// back one at a time), or the disk doesn't answer.
    Slow,
    /// Chita doesn't run git there for extensions (the user didn't allow the programs the
    /// repository names, or its files are kept elsewhere). Why.
    Refused(String),
}

/// The repository as seen from the viewed folder: what its files are like, and what git
/// keeps ([`Refs`], which it reads as its own).
#[derive(Debug)]
pub struct Snapshot {
    folder: String,
    revision: u64,
    pub status: Status,
    /// Git said more than Chita keeps: not every change is listed.
    pub truncated: bool,
    refs: Rc<Refs>,
    /// The index when the files were looked at.
    index: Option<String>,
    pub index_file: Option<String>,
    submodules: OnceCell<Vec<String>>,
    /// The large files, and after how many lessons it was known ([`crate::large::learned`]).
    lfs: RefCell<Option<(u64, Rc<crate::lfs::State>)>>,
}

impl Deref for Snapshot {
    type Target = Refs;

    fn deref(&self) -> &Refs {
        &self.refs
    }
}

/// Something worked out of the repository with an index, kept for it: `None` is an index
/// that can't be told from another, kept only as long as its [`Refs`] are.
type ByIndex<T> = RefCell<Option<(Option<String>, T)>>;

/// What git keeps about the repository, as seen from one of its folders: where that is, and
/// what depends on it. The rest ([`Shared`], read as its own) is the same for them all.
#[derive(Debug)]
pub struct Refs {
    /// The folder below the repository's root ("" at the root, else ending in `/`).
    pub prefix: String,
    shared: Rc<Shared>,
    outside: ByIndex<Outside>,
    committed: OnceCell<Committed>,
}

impl Deref for Refs {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.shared
    }
}

/// What git keeps about the repository (its branches, stashes, settings…), whichever of its
/// folders is viewed. Read when first asked, true while [`Stamps::refs`] is the same.
#[derive(Debug)]
pub struct Shared {
    known: Known,
    /// Cloned with only the latest commits.
    pub shallow: bool,
    /// A git that reads them failed (stopped for taking too long, a file it couldn't open):
    /// what's here isn't kept for the next time.
    failed: Cell<bool>,
    in_progress: ByIndex<Option<InProgress>>,
    stashes: OnceCell<Vec<Stash>>,
    head: OnceCell<Option<String>>,
    checked_out: OnceCell<Option<String>>,
    editable: OnceCell<HashSet<String>>,
    last_commit: OnceCell<Option<(String, i64)>>,
    last_message: OnceCell<Option<String>>,
    branches: OnceCell<Vec<Branch>>,
    default_branch: OnceCell<Option<String>>,
    conventions: OnceCell<Conventions>,
    linked_worktrees: OnceCell<bool>,
    on_github: OnceCell<bool>,
    /// A remote is on GitHub, GitLab or Bitbucket; one is on GitHub.
    pulls: OnceCell<(bool, bool, bool)>,
    config: OnceCell<Config>,
}

/// What the next commit and the operation that stopped have outside the viewed folder, whose
/// files the status leaves out: paths from the root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outside {
    pub staged: Vec<String>,
    pub conflicts: Vec<String>,
}

impl Outside {
    /// `git diff --cached --name-status --no-renames -z`: a letter and a path, each ending
    /// in NUL; those of the folder at `prefix` are left out.
    pub fn parse(listed: &str, prefix: &str) -> Outside {
        let mut outside = Outside::default();
        let mut fields = listed.split('\0');
        while let (Some(what), Some(path)) = (fields.next(), fields.next()) {
            if crate::below(path, prefix).is_some() {
                continue;
            }
            if what == "U" {
                outside.conflicts.push(path.to_owned());
            } else {
                outside.staged.push(path.to_owned());
            }
        }
        // One in conflict may be listed once more, as it's staged.
        outside.staged.retain(|p| !outside.conflicts.contains(p));
        outside
    }
}

/// What says whether [`Shared`] is still true.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    /// The stamps Chita gave, for the repository.
    Stamps(String),
    /// A Chita that gives none: the folder and the revision, as the files.
    Revision(String, u64),
    /// Nothing to tell by: not kept.
    Never,
}

/// The repository's settings as git reads them (every scope, includes followed), read in
/// one `git config --list` rather than one git per key.
#[derive(Debug, Default, Clone)]
pub struct Config {
    /// Keys as git lists them (section and name in lowercase), in git's order.
    entries: Vec<(String, String)>,
}

impl Config {
    /// Reads them; none when git can't.
    pub fn read() -> Config {
        Config::asked().unwrap_or_default()
    }

    fn asked() -> Option<Config> {
        git_ok(&["config", "-z", "--list"])
            .ok()
            .map(|out| Config::parse(&out))
    }

    /// `git config -z --list`: each entry ends in NUL, its key and value apart by a newline
    /// (a key alone, without a value, is true to git, where one set to nothing is false).
    pub fn parse(listed: &str) -> Config {
        let entries = listed
            .split('\0')
            .filter(|e| !e.is_empty())
            .map(|e| match e.split_once('\n') {
                Some((key, value)) => (key.to_owned(), value.to_owned()),
                None => (e.to_owned(), "true".to_owned()),
            })
            .collect();
        Config { entries }
    }

    /// The value of `key` (lowercase), the last one set, as `git config --get` says it.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Every key set, as git lists them.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(key, _)| key.as_str())
    }

    /// The entries whose key `keep` takes, as `git config --get-regexp` lists them: a line
    /// each, the key, a space, the value.
    pub fn lines(&self, keep: impl Fn(&str) -> bool) -> String {
        self.entries
            .iter()
            .filter(|(k, _)| keep(k))
            .map(|(k, v)| format!("{k} {v}\n"))
            .collect()
    }

    /// Whether `value` is true or false, in any of the ways git reads one; `None` when it's
    /// neither.
    pub fn truth(value: &str) -> Option<bool> {
        match value.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" => Some(true),
            "false" | "no" | "off" | "" => Some(false),
            number => number
                .trim_end_matches(['k', 'm', 'g'])
                .parse::<i64>()
                .ok()
                .map(|n| n != 0),
        }
    }

    /// A remote's address setting (`remote.<name>.url`, or `pushurl` too).
    pub fn remote_url(key: &str, push: bool) -> bool {
        key.strip_prefix("remote.")
            .is_some_and(|rest| rest.ends_with(".url") || (push && rest.ends_with(".pushurl")))
    }
}

thread_local! {
    /// The last few snapshots (a window with several panes shows several folders), and what
    /// git keeps for the last few folders.
    static KEPT: RefCell<Vec<Rc<Snapshot>>> = const { RefCell::new(Vec::new()) };
    static KEPT_REFS: RefCell<Vec<Rc<Refs>>> = const { RefCell::new(Vec::new()) };
}

/// How many snapshots are kept.
const KEEP: usize = 4;

/// The repository of `folder` at `revision`: kept from before when it's the same, read
/// otherwise (and always when the revision is unknown, `0`).
pub fn snapshot(folder: Option<&str>, revision: u64) -> Result<Rc<Snapshot>, Problem> {
    let folder = folder.unwrap_or_default().trim_end_matches('/').to_owned();
    if revision != 0
        && let Some(kept) = KEPT.with(|k| {
            k.borrow()
                .iter()
                .find(|s| s.folder == folder && s.revision == revision && !s.failed())
                .cloned()
        })
    {
        return Ok(kept);
    }
    // Before anything is read: what changes meanwhile has others.
    let stamps = chita_ext_sdk::repository_stamps();
    let refs = refs_at(&folder, revision, stamps.as_ref())?;
    let read = Rc::new(read(folder, revision, refs, stamps)?);
    if revision != 0 {
        KEPT.with(|k| {
            let mut kept = k.borrow_mut();
            kept.retain(|s| s.folder != read.folder);
            kept.insert(0, Rc::clone(&read));
            kept.truncate(KEEP);
        });
    }
    Ok(read)
}

/// What git keeps about the repository of `folder`, without looking at its files: for what
/// doesn't depend on them (a diff's options, the history).
pub fn refs(folder: Option<&str>, revision: u64) -> Result<Rc<Refs>, Problem> {
    let folder = folder.unwrap_or_default().trim_end_matches('/');
    refs_at(
        folder,
        revision,
        chita_ext_sdk::repository_stamps().as_ref(),
    )
}

fn refs_at(folder: &str, revision: u64, stamps: Option<&Stamps>) -> Result<Rc<Refs>, Problem> {
    let known = match stamps {
        Some(Stamps {
            refs,
            prefix: Some(_),
            ..
        }) => Known::Stamps(refs.clone()),
        // Where the folder is isn't said: for this one alone.
        Some(stamps) => Known::Stamps(format!("{}\0{folder}", stamps.refs)),
        None if revision != 0 => Known::Revision(folder.to_owned(), revision),
        None => Known::Never,
    };
    let prefix = stamps.and_then(|s| s.prefix.as_deref());
    let mut shared = None;
    if known != Known::Never {
        let kept = KEPT_REFS.with(|k| k.borrow().clone());
        let mut kept = kept.iter().filter(|r| r.known == known && !r.failed());
        shared = kept.clone().next().map(|r| Rc::clone(&r.shared));
        if let Some(here) =
            kept.find(|r| prefix.is_none_or(|prefix| *r.prefix == *composed(prefix, &r.shared)))
        {
            return Ok(Rc::clone(here));
        }
    }
    let read = Rc::new(match (shared, prefix) {
        // Another folder of a repository known already: nothing to read.
        (Some(shared), Some(prefix)) => Refs::of(composed(prefix, &shared).into_owned(), shared),
        _ => Refs::read(known)?,
    });
    if read.known != Known::Never {
        KEPT_REFS.with(|k| {
            let mut kept = k.borrow_mut();
            kept.retain(|r| r.known != read.known || r.prefix != read.prefix);
            kept.insert(0, Rc::clone(&read));
            kept.truncate(KEEP);
        });
    }
    Ok(read)
}

/// Forgets what's kept: a command changed the repository.
pub fn forget() {
    crate::forget_screens();
    KEPT.with(|k| k.borrow_mut().clear());
    KEPT_REFS.with(|k| k.borrow_mut().clear());
}

impl Refs {
    fn of(prefix: String, shared: Rc<Shared>) -> Refs {
        Refs {
            prefix,
            shared,
            outside: RefCell::new(None),
            committed: OnceCell::new(),
        }
    }

    /// Reads where the folder is in its repository; the rest when it's asked.
    fn read(known: Known) -> Result<Refs, Problem> {
        let (shallow, prefix) =
            match git(&["rev-parse", "--is-shallow-repository", "--show-prefix"]) {
                Err(reason) => return Err(Problem::Refused(reason)),
                Ok(out) if out.succeeded() => {
                    let (shallow, prefix) =
                        out.stdout.split_once('\n').unwrap_or((&out.stdout, ""));
                    let prefix = prefix.trim_end_matches(['\n', '\r']);
                    (shallow == "true", prefix.to_owned())
                }
                Ok(out) if out.stderr.contains("dubious ownership") => {
                    return Err(Problem::Unsafe(
                        out.stderr
                            .lines()
                            .find(|l| l.contains("dubious ownership"))
                            .unwrap_or_default()
                            .trim_start_matches("fatal: ")
                            .to_owned(),
                    ));
                }
                Ok(out) if out.status < 0 => return Err(Problem::Slow),
                Ok(_) => return Err(Problem::None),
            };
        let shared = Rc::new(Shared {
            known,
            shallow,
            failed: Cell::new(false),
            in_progress: RefCell::new(None),
            stashes: OnceCell::new(),
            head: OnceCell::new(),
            checked_out: OnceCell::new(),
            editable: OnceCell::new(),
            last_commit: OnceCell::new(),
            last_message: OnceCell::new(),
            branches: OnceCell::new(),
            default_branch: OnceCell::new(),
            on_github: OnceCell::new(),
            pulls: OnceCell::new(),
            conventions: OnceCell::new(),
            config: OnceCell::new(),
            linked_worktrees: OnceCell::new(),
        });
        let prefix = composed(&prefix, &shared).into_owned();
        Ok(Refs::of(prefix, shared))
    }

    /// What the last commit has in the viewed folder itself, by name.
    pub fn committed(&self) -> &Committed {
        self.committed.get_or_init(|| {
            self.of_head(
                git_ok(&["ls-tree", "-z", "HEAD"])
                    .ok()
                    .map(|out| Committed::parse(&out)),
            )
        })
    }
}

/// The folder's path as git gives every other one: composed, where the repository composes
/// names (a Mac's own), though the disk may keep its accents apart.
fn composed<'a>(prefix: &'a str, shared: &Shared) -> Cow<'a, str> {
    let name = crate::nfc::nfc(prefix);
    if *name != *prefix && shared.config().get("core.precomposeunicode") == Some("true") {
        return name;
    }
    Cow::Borrowed(prefix)
}

/// `kept`'s value for `index`, worked out by `make` when it's for another.
fn by_index<T: Clone>(kept: &ByIndex<T>, index: &Option<String>, make: impl FnOnce() -> T) -> T {
    if let Some((at, value)) = &*kept.borrow()
        && at == index
    {
        return value.clone();
    }
    let value = make();
    *kept.borrow_mut() = Some((index.clone(), value.clone()));
    value
}

/// Reads the folder's status.
fn read(
    folder: String,
    revision: u64,
    refs: Rc<Refs>,
    stamps: Option<Stamps>,
) -> Result<Snapshot, Problem> {
    let out = git(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=normal",
        "--find-renames",
        "--",
        ".",
    ])
    .map_err(Problem::Refused)?;
    if out.status < 0 {
        return Err(Problem::Slow);
    }
    if !out.succeeded() {
        return Err(Problem::None);
    }
    // Cut short: only whole records (each ends in NUL).
    let bytes = out.stdout.as_bytes();
    let whole = if out.truncated {
        bytes
            .iter()
            .rposition(|b| *b == 0)
            .map_or(&bytes[..0], |end| &bytes[..=end])
    } else {
        bytes
    };
    let (index, index_file) = stamps.map_or((None, None), |s| (Some(s.index), Some(s.index_file)));
    Ok(Snapshot {
        folder,
        revision,
        status: Status::parse(whole),
        truncated: out.truncated,
        refs,
        index,
        index_file,
        submodules: OnceCell::new(),
        lfs: RefCell::new(None),
    })
}

impl Shared {
    /// Whether something here couldn't be read: it isn't kept, nor what was made from it.
    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// `read`, or its default noting that it failed.
    fn or_failed<T: Default>(&self, read: Option<T>) -> T {
        read.unwrap_or_else(|| {
            self.failed.set(true);
            T::default()
        })
    }

    /// [`Refs::or_failed`] for what needs a commit: before the first one it fails, rightly.
    fn of_head<T: Default>(&self, read: Option<T>) -> T {
        if read.is_none() && self.head().is_none() {
            return T::default();
        }
        self.or_failed(read)
    }

    /// The stashes, newest first.
    pub fn stashes(&self) -> &[Stash] {
        self.stashes.get_or_init(|| {
            let (stashes, whole) = read_stashes();
            if !whole {
                self.failed.set(true);
            }
            stashes
        })
    }

    /// The last commit ("abc1234 Subject") and its time, in seconds since 1970.
    pub fn last_commit(&self) -> Option<(&str, i64)> {
        self.last_commit
            .get_or_init(|| {
                let out = self.of_head(git_ok(&["log", "-1", "--format=%h%x1f%s%x1f%ct"]).ok());
                if out.is_empty() {
                    return None;
                }
                let mut parts = out.trim().split('\u{1f}');
                let hash = parts.next().unwrap_or_default();
                // The first line only, and not all of a long one.
                let subject = parts.next().unwrap_or_default();
                let subject = if subject.chars().count() > 72 {
                    format!("{}\u{2026}", subject.chars().take(71).collect::<String>())
                } else {
                    subject.to_owned()
                };
                let time = parts
                    .next()
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(0);
                Some((format!("{hash} {subject}"), time))
            })
            .as_ref()
            .map(|(text, time)| (text.as_str(), *time))
    }

    /// The commit checked out; `None` before the first one.
    pub fn head(&self) -> Option<&str> {
        self.head
            .get_or_init(|| {
                match git(&["rev-parse", "-q", "--verify", "HEAD"]) {
                    Ok(out) if out.succeeded() => Some(out.stdout.trim().to_owned()),
                    // Quietly 1: there's none yet.
                    Ok(out) if out.status == 1 => None,
                    _ => self.or_failed(None),
                }
                .filter(|h| !h.is_empty())
            })
            .as_deref()
    }

    /// The branch checked out; `None` when HEAD is detached or there's no commit yet.
    pub fn checked_out(&self) -> Option<&str> {
        self.checked_out
            .get_or_init(crate::checked_out_now)
            .as_deref()
    }

    /// The commits of the branch that can be edited ([`crate::editable_commits`]).
    pub fn editable(&self) -> &HashSet<String> {
        self.editable
            .get_or_init(|| self.of_head(crate::read_editable().ok()))
    }

    /// What tells these from another reading of the repository; `None` when nothing does.
    pub fn mark(&self) -> Option<String> {
        match &self.known {
            Known::Stamps(refs) => Some(refs.clone()),
            Known::Revision(folder, revision) => Some(format!("{revision}\0{folder}")),
            Known::Never => None,
        }
    }

    /// The last commit's whole message, for Amend to start from.
    pub fn last_message(&self) -> Option<&str> {
        self.last_message
            .get_or_init(|| self.of_head(git_ok(&["log", "-1", "--format=%B"]).ok().map(Some)))
            .as_deref()
    }

    /// The local branches, the most recently committed to first.
    pub fn branches(&self) -> &[Branch] {
        self.branches.get_or_init(|| {
            let listed = git_ok(&[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:lstrip=2)\t%(HEAD)\t%(upstream:lstrip=2)\t%(upstream:track)\t%(committerdate:unix)\t%(subject)\t%(refname)",
                "refs/heads",
            ]);
            self.or_failed(listed.ok().map(|out| Branch::parse(&out)))
        })
    }

    /// The branch work is brought together in, as the remote says (`origin/HEAD`), else main
    /// or master when there's one; `None` when nothing says.
    pub fn default_branch(&self) -> Option<&str> {
        self.default_branch
            .get_or_init(|| {
                let said = git_ok(&["rev-parse", "--symbolic-full-name", "origin/HEAD"]).ok();
                let said = said
                    .as_deref()
                    .and_then(|out| out.trim().strip_prefix("refs/remotes/origin/"))
                    .filter(|b| *b != "HEAD")
                    .map(str::to_owned);
                said.or_else(|| {
                    ["main", "master"]
                        .into_iter()
                        .find(|name| self.branches().iter().any(|b| b.name == *name))
                        .map(str::to_owned)
                })
            })
            .as_deref()
    }

    /// Cloned without the contents git can download when it needs them.
    pub fn partial(&self) -> bool {
        self.config().get("extensions.partialclone").is_some()
            // Newer git marks the remote alone (remote.<name>.promisor).
            || self
                .config()
                .lines(|k| k.starts_with("remote.") && k.ends_with(".promisor"))
                .lines()
                .any(|l| l.ends_with(" true"))
    }

    /// The repository's settings, read once.
    pub fn config(&self) -> &Config {
        self.config.get_or_init(|| self.or_failed(Config::asked()))
    }

    /// A remote is a repository on GitHub, GitLab or Bitbucket, however it's reached: it
    /// may have pull requests.
    pub fn has_pulls(&self) -> bool {
        self.sites().0
    }

    /// It has a remote of any kind: otherwise it may be published.
    pub fn has_remotes(&self) -> bool {
        !self
            .config()
            .lines(|k| Config::remote_url(k, false))
            .is_empty()
    }

    /// A remote is a repository on GitHub or GitLab: it may have issues.
    pub fn has_issues(&self) -> bool {
        self.sites().1
    }

    /// A remote is a repository on GitHub: it may have releases.
    pub fn has_releases(&self) -> bool {
        self.sites().2
    }

    fn sites(&self) -> (bool, bool, bool) {
        *self.pulls.get_or_init(|| {
            use crate::github::Site;
            let urls = self.config().lines(|k| Config::remote_url(k, false));
            let list = crate::github::Repository::list(&urls);
            (
                !list.is_empty(),
                list.iter().any(|r| r.site != Site::Bitbucket),
                list.iter().any(|r| r.site == Site::GitHub),
            )
        })
    }

    /// A remote is on github.com over HTTPS: git signs in there with an account's token, as
    /// the repository's settings say (SSH remotes sign in with a key).
    pub fn on_github(&self) -> bool {
        *self.on_github.get_or_init(|| {
            self.config()
                .lines(|k| Config::remote_url(k, true))
                .lines()
                .any(|line| github_https(line.split_once(' ').map_or("", |(_, url)| url)))
        })
    }

    /// The flow's conventions: the repository's own when it uses git flow (`configured`),
    /// else the defaults, with main or master as it has.
    pub fn conventions(&self) -> &Conventions {
        self.conventions.get_or_init(|| {
            let configured = self.config().lines(|k| k.starts_with("gitflow."));
            let has = |name: &str| self.branches().iter().any(|b| b.name == name);
            let main = if !has("main") && has("master") {
                "master"
            } else {
                "main"
            };
            Conventions::parse(&configured, main)
        })
    }

    /// More worktrees than this one, or submodules: what the Worktrees screen shows.
    pub fn has_worktrees(&self) -> bool {
        chita_ext_sdk::read_file(".gitmodules").is_ok()
            || *self.linked_worktrees.get_or_init(|| {
                let listed = git_ok(&["worktree", "list", "--porcelain"]).ok();
                let trees =
                    |out: String| out.lines().filter(|l| l.starts_with("worktree ")).count();
                self.or_failed(listed.map(|out| trees(out) > 1))
            })
    }
}

/// The files and folders of the viewed folder that the last commit has, by name, and which
/// of them are submodules.
#[derive(Debug, Default)]
pub struct Committed {
    names: HashSet<String>,
    submodules: HashSet<String>,
}

impl Committed {
    /// `git ls-tree -z HEAD` (from the folder): `mode type object TAB name NUL`.
    pub fn parse(listed: &str) -> Committed {
        let mut committed = Committed::default();
        for entry in listed.split('\0') {
            let Some((what, name)) = entry.split_once('\t') else {
                continue;
            };
            let name = crate::nfc::nfc(name).into_owned();
            if what.starts_with("160000 ") {
                committed.submodules.insert(name.clone());
            }
            committed.names.insert(name);
        }
        committed
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn is_submodule(&self, name: &str) -> bool {
        self.submodules.contains(name)
    }
}

/// The paths `.gitmodules` names, from the repository's root.
pub fn submodule_paths(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            (key.trim().eq_ignore_ascii_case("path") && !value.is_empty())
                .then(|| crate::nfc::nfc(value).into_owned())
        })
        .collect()
}

impl Snapshot {
    /// A merge, rebase, cherry-pick, revert, patch series or bisect that stopped.
    pub fn in_progress(&self) -> Option<InProgress> {
        // Conflicts left outside a merge (a stash applied) are only in the index.
        by_index(&self.refs.in_progress, &self.index, || {
            self.refs.or_failed(read_in_progress())
        })
    }

    /// What's staged and in conflict outside the viewed folder: nothing, unasked, at the
    /// repository's root.
    pub fn outside(&self) -> Outside {
        if self.prefix.is_empty() {
            return Outside::default();
        }
        by_index(&self.refs.outside, &self.index, || {
            let listed =
                crate::all_of(&["diff", "--cached", "--name-status", "--no-renames", "-z"]);
            self.refs
                .or_failed(listed.ok().map(|out| Outside::parse(&out, &self.prefix)))
        })
    }

    /// The branch the one checked out is brought up to date from: with git flow its own
    /// base (git-flow-next keeps one for each branch) or where its kind starts from (develop,
    /// main for a hotfix), else the default one. `None` on that branch itself.
    pub fn base(&self) -> Option<String> {
        let current = &self.status.branch.as_ref()?.head;
        let c = self.conventions();
        let base = if c.configured {
            match c.kind_of(current) {
                Some((kind, _)) => c.update_from(current, kind).to_owned(),
                None => c.base_of(current).unwrap_or(&c.develop).to_owned(),
            }
        } else {
            self.default_branch()?.to_owned()
        };
        (base != *current).then_some(base)
    }

    /// The viewed folder.
    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The repository's root.
    pub fn root(&self) -> &str {
        self.folder
            .strip_suffix(self.prefix.trim_end_matches('/'))
            .unwrap_or(&self.folder)
            .trim_end_matches('/')
    }

    /// The commit checked out, as the status says it; empty when it doesn't.
    pub fn commit(&self) -> &str {
        self.status.branch.as_ref().map_or("", |b| b.oid.as_str())
    }

    /// Whether the repository has Git LFS keep files: a look at the folder's
    /// `.gitattributes` (and, below the root, the root's as last committed).
    pub fn uses_lfs(&self) -> bool {
        crate::large::uses_lfs(!self.prefix.is_empty(), Some(self.commit()))
    }

    /// The large files Git LFS keeps in the folder, and which are pointers still
    /// ([`crate::large::state`]).
    pub fn lfs(&self) -> Rc<crate::lfs::State> {
        let learned = crate::large::learned();
        if let Some((at, state)) = &*self.lfs.borrow()
            && (*at == learned || **state != crate::lfs::State::Later)
        {
            return Rc::clone(state);
        }
        let state = Rc::new(crate::large::state(self));
        *self.lfs.borrow_mut() = Some((learned, Rc::clone(&state)));
        state
    }

    /// Whether an item of the folder (from the repository's root) is a submodule.
    pub fn is_submodule(&self, path: &str) -> bool {
        let modules = self.submodules.get_or_init(|| {
            // At the root only, where `.gitmodules` is read and git's paths are the folder's.
            if !self.prefix.is_empty() {
                return Vec::new();
            }
            chita_ext_sdk::read_file(".gitmodules")
                .map(|bytes| submodule_paths(&String::from_utf8_lossy(&bytes)))
                .unwrap_or_default()
        });
        // One just added isn't in the last commit yet, but it's in the changes.
        modules.iter().any(|m| m == path)
            && (self.committed().is_submodule(path)
                || self.status.changes.iter().any(|c| c.path == path))
    }
}

/// What stopped, from what `git status` says in words (LANG=C) above the changes: one run,
/// and every kind git knows (a rebase stopped at `break` has no `REBASE_HEAD`). The names
/// it's limited to can't match anything, so no file is looked at.
pub fn in_progress() -> Option<InProgress> {
    read_in_progress().flatten()
}

/// [`in_progress`]; `None` when git couldn't say.
fn read_in_progress() -> Option<Option<InProgress>> {
    stopped_status().map(|said| InProgress::read(&said))
}

/// What `git status` says in words above the changes: what stopped, and from where.
pub fn stopped_status() -> Option<String> {
    let out = git_ok(&[
        "status",
        "--long",
        "--untracked-files=no",
        "--ignore-submodules=all",
        "--no-ahead-behind",
        "--",
        ".git/chita-nothing",
    ])
    .ok()?;
    Some(crate::settings::uncolored(&out))
}

/// Where the viewed folder is below the repository's root, for a command; an error when
/// git can't say.
pub fn prefix() -> Result<String, Trouble> {
    refs(None, 0)
        .map(|refs| refs.prefix.clone())
        .map_err(|_| tr("This folder isn\u{2019}t in a repository.").into())
}

/// What's staged outside the folder at `prefix`, from the root.
pub fn staged_outside(prefix: &str) -> Result<Vec<String>, Trouble> {
    if prefix.is_empty() {
        return Ok(Vec::new());
    }
    let listed = crate::all_of(&["diff", "--cached", "--name-only", "--no-renames", "-z"])?;
    Ok(listed
        .split('\0')
        .filter(|p| !p.is_empty() && crate::below(p, prefix).is_none())
        .map(str::to_owned)
        .collect())
}

/// The stashes, newest first.
pub fn stashes() -> Vec<Stash> {
    read_stashes().0
}

/// [`stashes`], and whether git said all there is to say of them.
fn read_stashes() -> (Vec<Stash>, bool) {
    let [merges, names] = Stash::NAMES;
    let Ok(listed) = git_ok(&["stash", "list", "-z", merges, names, Stash::FORMAT]) else {
        return (Vec::new(), false);
    };
    let mut stashes = Stash::parse(&listed);
    let mut whole = true;
    // The untracked files a stash took are in a commit of their own.
    for stash in &mut stashes {
        if let Some(commit) = stash.untracked.clone() {
            match git_ok(&["show", "-z", "--name-only", "--format=", &commit]) {
                Ok(listed) => stash.add_untracked(&listed),
                Err(_) => whole = false,
            }
        }
    }
    (stashes, whole)
}

/// An address on github.com over HTTPS (`https://github.com/…`, `https://someone@github.com/…`).
pub fn github_https(url: &str) -> bool {
    url.strip_prefix("https://")
        .map(|rest| rest.split('/').next().unwrap_or_default())
        .is_some_and(|host| {
            host.rsplit('@')
                .next()
                .is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
        })
}

#[cfg(test)]
mod tests {
    use super::{Config, github_https};

    #[test]
    fn settings_are_read_from_one_list_the_last_value_winning() {
        let config = Config::parse(concat!(
            "user.name\nAda\0remote.origin.url\nhttps://github.com/a/b.git\0",
            "remote.origin.pushurl\ngit@x:y\0gitflow.branch.master\nmain\0core.bare\0",
            "pull.ff\nfalse\0pull.ff\nonly\0",
        ));
        assert_eq!(config.get("pull.ff"), Some("only"));
        assert_eq!(config.get("core.bare"), Some("true"));
        assert_eq!(config.get("user.email"), None);
        assert_eq!(
            config.lines(|k| k.starts_with("gitflow.")),
            "gitflow.branch.master main\n"
        );
        assert_eq!(
            config.lines(|k| Config::remote_url(k, false)),
            "remote.origin.url https://github.com/a/b.git\n"
        );
        assert_eq!(
            config
                .lines(|k| Config::remote_url(k, true))
                .lines()
                .count(),
            2
        );
    }

    #[test]
    fn github_over_https() {
        assert!(github_https("https://github.com/a/b.git"));
        assert!(github_https("https://someone@GitHub.com/a/b"));
        assert!(!github_https("git@github.com:a/b.git"));
        assert!(!github_https("ssh://git@github.com/a/b"));
        assert!(!github_https("https://github.com.evil.example/a"));
        assert!(!github_https("https://gitlab.com/a/b"));
    }
}

//! Which files Git LFS keeps are still pointers in the viewed folder: found once, then
//! followed, so the header never waits for it.
//!
//! Finding them takes long in a big repository ([`find`]), so it's done apart, when Chita
//! calls the extension's `later` ([`crate::find_later`]) on another host; what it found
//! ([`Found`], as text) is given to the hosts that answer the header and the column
//! ([`learn`]). Until then the header says it isn't known yet ([`State::Later`]).
//!
//! From then on ([`follow`]) only what can have changed is looked at. A file git calls
//! unchanged holds either its large file or its pointer, and its size says which: so the
//! files other commits brought and those that aren't the user's changes any more are
//! enough, with the sizes of the large files there are once git wrote its index (as it does
//! when it checks one out, and as Git LFS has it do after a download).
//!
//! All of it is about the viewed folder, as the status is.

use crate::lfs::{self, Listed, POINTER_MOST, State};
use crate::nfc::nfc;
use crate::repo::Snapshot;
use crate::status::Kind;
use crate::{git, git_ok};
use chita_ext_sdk::{list_folder, read_file_start};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// A pointer isn't shorter than this: its three lines.
const POINTER_LEAST: u64 = 100;
/// The most files read to see if they're pointers: a tenth of a millisecond each, where
/// Git LFS's own list takes one for each of its files.
const READS: usize = 100_000;
/// The most files looked at one by one to follow what changed, after which all are found
/// again.
const SUSPECTS: usize = 2000;
/// The most folders whose files' sizes are looked at each time.
const FOLDERS: usize = 2000;
/// The most entries Chita lists of a folder: one with as many may have more.
const LISTED: usize = 10_000;
/// The most text handed from one host to another.
const TEXT: usize = 12 << 20;
/// How many folders' files are kept.
const KEEP: usize = 4;

/// A file Git LFS keeps, by its path from the repository's root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct File {
    name: String,
    /// The work tree holds its pointer.
    pointer: bool,
    /// Its size in the work tree when that was seen: as long as it's the same, so is that.
    size: u64,
}

/// What was found in a folder, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Found {
    /// The viewed folder, and where it is below the repository's root.
    folder: String,
    prefix: String,
    commit: String,
    /// The index as a file then: a file's contents and its pointer change places only as
    /// git writes it, or git takes the file for changed.
    index_file: Option<String>,
    /// The user's changes then: what they'd be otherwise isn't known.
    unsure: HashSet<String>,
    what: What,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum What {
    /// Git LFS isn't installed.
    Missing,
    /// It couldn't be told: looked at again when the index or the commit changes.
    Unsure,
    Files(Vec<File>),
}

thread_local! {
    static FOUND: RefCell<Vec<Rc<Found>>> = const { RefCell::new(Vec::new()) };
    /// How often something was learned: what wasn't known is looked at again after it.
    static LEARNED: Cell<u64> = const { Cell::new(0) };
}

/// How often something was learned ([`learn`]).
pub fn learned() -> u64 {
    LEARNED.get()
}

/// What [`find`] gave, on another host or long ago: kept, for [`state`] to follow.
pub fn learn(text: &str) {
    if let Ok(found) = serde_json::from_str::<Found>(text) {
        keep(Rc::new(found));
        LEARNED.set(LEARNED.get() + 1);
    }
}

fn keep(found: Rc<Found>) {
    FOUND.with_borrow_mut(|all| {
        all.retain(|f| f.folder != found.folder);
        all.insert(0, found);
        all.truncate(KEEP);
    });
}

/// The large files as they are now, from what's known; [`State::Later`] when that has to be
/// found first.
pub fn state(repo: &Snapshot) -> State {
    if !repo.uses_lfs() {
        return State::NotUsed;
    }
    // Of this folder, else of one above it.
    let known = FOUND.with_borrow(|all| {
        let above = |f: &&Rc<Found>| {
            repo.folder() == f.folder
                || repo
                    .folder()
                    .strip_prefix(f.folder.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
                    && repo.prefix.starts_with(&f.prefix)
                    && repo.root() == root_of(f)
        };
        all.iter()
            .filter(above)
            .max_by_key(|f| f.folder.len())
            .cloned()
    });
    let Some(now) = known.and_then(|found| follow(&found, repo)) else {
        return State::Later;
    };
    let state = match &now.what {
        What::Missing => State::Missing,
        _ if !set_up(repo) => State::NotSetUp,
        What::Unsure => State::Unsure,
        What::Files(files) => State::Pointers(
            files
                .iter()
                .filter(|f| f.pointer)
                .map(|f| f.name.clone())
                .collect(),
        ),
    };
    keep(now);
    state
}

fn root_of(found: &Found) -> &str {
    found
        .folder
        .strip_suffix(found.prefix.trim_end_matches('/'))
        .unwrap_or(&found.folder)
        .trim_end_matches('/')
}

/// Whether git runs Git LFS (`filter.lfs.*` in the settings).
fn set_up(repo: &Snapshot) -> bool {
    ["filter.lfs.process", "filter.lfs.smudge"]
        .iter()
        .any(|key| repo.config().get(key).is_some_and(|v| !v.is_empty()))
}

/// Why the large files can't be downloaded, looked at now; [`State::NotUsed`] when they can.
pub fn trouble(repo: &Snapshot) -> State {
    if !repo.uses_lfs() {
        State::NotUsed
    } else if missing() {
        State::Missing
    } else if !set_up(repo) {
        State::NotSetUp
    } else {
        State::NotUsed
    }
}

/// Whether there's no Git LFS to run.
fn missing() -> bool {
    git(&["lfs", "version"]).is_ok_and(|out| lfs::missing(&out.stderr))
}

/// The files that are the user's changes, by every name they have or had.
fn changed(repo: &Snapshot) -> HashSet<&str> {
    let mut names = HashSet::new();
    for change in &repo.status.changes {
        names.insert(change.path.as_str());
        if let Kind::Tracked {
            renamed_from: Some(from),
            ..
        } = &change.kind
        {
            names.insert(from.as_str());
        }
    }
    names
}

/// The sizes of the viewed folder's files, each folder listed once.
struct Sizes<'a> {
    prefix: &'a str,
    folders: HashMap<String, Option<HashMap<String, u64>>>,
}

/// What a file's size says.
enum Size {
    /// No such file.
    None,
    /// It can't be told: the folder has more files than Chita lists, or can't be read.
    Unknown,
    Bytes(u64),
}

impl<'a> Sizes<'a> {
    fn new(prefix: &'a str) -> Self {
        Sizes {
            prefix,
            folders: HashMap::new(),
        }
    }

    /// Of the file at `name`, from the repository's root.
    fn of(&mut self, name: &str) -> Size {
        let Some(here) = name.strip_prefix(self.prefix) else {
            return Size::Unknown;
        };
        let (folder, file) = here.rsplit_once('/').unwrap_or((".", here));
        if !self.folders.contains_key(folder) {
            let files = list_folder(folder).ok().map(|entries| {
                let whole = entries.len() < LISTED;
                let mut files: HashMap<String, u64> = entries
                    .into_iter()
                    .filter(|e| !e.is_folder)
                    .map(|e| (nfc(&e.name).into_owned(), e.size))
                    .collect();
                if !whole {
                    files.insert(String::new(), 0);
                }
                files
            });
            self.folders.insert(folder.to_owned(), files);
        }
        match self.folders.get(folder) {
            Some(Some(files)) => match files.get(file) {
                Some(size) => Size::Bytes(*size),
                None if files.contains_key("") => Size::Unknown,
                None => Size::None,
            },
            // A folder that went with its files.
            _ => Size::None,
        }
    }
}

/// Whether the file at `name` (from the root) holds a pointer.
fn holds_pointer(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|here| read_file_start(here, POINTER_MOST).ok())
        .is_some_and(|bytes| lfs::pointer_size(&bytes).is_some())
}

/// The file at `name`, `size` long (0: not known), with whether it's a pointer read from it
/// when it's as short as one.
fn looked_at(name: String, size: u64, prefix: &str) -> File {
    let may_be = size == 0 || (POINTER_LEAST..POINTER_MOST).contains(&size);
    File {
        pointer: may_be && holds_pointer(&name, prefix),
        name,
        size,
    }
}

/// `then` made true now; `None` when too much changed to look at it here.
fn follow(then: &Rc<Found>, repo: &Snapshot) -> Option<Rc<Found>> {
    let commit = repo.commit();
    let files = match &then.what {
        // Installed meanwhile?
        What::Missing => return missing().then(|| Rc::clone(then)),
        What::Unsure => {
            return (then.commit == commit && then.index_file == repo.index_file)
                .then(|| Rc::clone(then));
        }
        // Not every change is known: neither is what isn't one.
        What::Files(_) if repo.truncated => return None,
        What::Files(files) => files,
    };
    let changed = changed(repo);
    let here = |name: &str| name.starts_with(&repo.prefix);
    let mut suspects: HashSet<String> = then
        .unsure
        .iter()
        .filter(|n| here(n) && !changed.contains(n.as_str()))
        .cloned()
        .collect();
    if then.commit != commit {
        let args = ["diff", "--name-only", "--no-renames", "--no-relative", "-z"];
        let names = git(&[&args[..], &[&then.commit, commit, "--", "."]].concat())
            .ok()
            .filter(|out| out.succeeded() && !out.truncated)?
            .stdout;
        suspects.extend(
            names
                .split('\0')
                .filter(|n| !n.is_empty())
                .map(|n| nfc(n).into_owned())
                .filter(|n| here(n) && !changed.contains(n.as_str())),
        );
    }
    if suspects.len() > SUSPECTS {
        return None;
    }
    let written = repo.index_file.is_none() || then.index_file != repo.index_file;
    let mut sizes = Sizes::new(&repo.prefix);
    let mut now = Vec::with_capacity(files.len() + suspects.len());
    for file in files {
        if !here(&file.name) || suspects.contains(&file.name) {
            continue;
        }
        // The user's change: looked at when it isn't any more (it's unsure until then).
        if changed.contains(file.name.as_str()) {
            continue;
        }
        if !written {
            now.push(file.clone());
            continue;
        }
        let seen = match sizes.of(&file.name) {
            // Left out of the work tree (a sparse one).
            Size::None => None,
            Size::Bytes(size) if size == file.size => None,
            Size::Bytes(size) => Some(size),
            Size::Unknown => Some(0),
        };
        if sizes.folders.len() > FOLDERS {
            return None;
        }
        now.push(match seen {
            Some(size) => looked_at(file.name.clone(), size, &repo.prefix),
            None => file.clone(),
        });
    }
    for name in suspects {
        match sizes.of(&name) {
            Size::None => {}
            Size::Bytes(size) => now.push(looked_at(name, size, &repo.prefix)),
            Size::Unknown => now.push(looked_at(name, 0, &repo.prefix)),
        }
    }
    now.sort_by(|a, b| a.name.cmp(&b.name));
    Some(Rc::new(Found {
        folder: repo.folder().to_owned(),
        prefix: repo.prefix.clone(),
        commit: commit.to_owned(),
        index_file: repo.index_file.clone(),
        unsure: changed.into_iter().map(str::to_owned).collect(),
        what: What::Files(now),
    }))
}

/// Finds the viewed folder's large files, however long it takes: as text for [`learn`], or
/// `None` when the repository keeps none.
pub fn find(repo: &Snapshot) -> Option<String> {
    if !repo.uses_lfs() {
        return None;
    }
    let changed = changed(repo);
    let what = if missing() {
        What::Missing
    } else {
        (!repo.truncated)
            .then(|| by_size(repo, &changed).or_else(|| by_asking(repo, &changed)))
            .flatten()
            // In too many folders to look at their sizes each time.
            .filter(|files| {
                let folder =
                    |f: &File| f.name.rsplit_once('/').map(|(folder, _)| folder.to_owned());
                files.iter().map(folder).collect::<HashSet<_>>().len() <= FOLDERS
            })
            .map_or_else(|| What::Unsure, What::Files)
    };
    let mut found = Found {
        folder: repo.folder().to_owned(),
        prefix: repo.prefix.clone(),
        commit: repo.commit().to_owned(),
        index_file: repo.index_file.clone(),
        unsure: changed.into_iter().map(str::to_owned).collect(),
        what,
    };
    let text = serde_json::to_string(&found).ok()?;
    if text.len() <= TEXT {
        return Some(text);
    }
    // More than a host is given at once.
    found.unsure = HashSet::new();
    found.what = What::Unsure;
    serde_json::to_string(&found).ok()
}

/// The large files without Git LFS: what git keeps of them is as short as a pointer, and a
/// file as long as that in the work tree is the pointer, if it reads as one. `None` when
/// git can't say, or there are too many to read.
fn by_size(repo: &Snapshot, changed: &HashSet<&str>) -> Option<Vec<File>> {
    // In a partial clone git would download what it has to say the size of.
    if repo.partial() {
        return None;
    }
    let out = git(&["ls-files", "-z", "--format=%(objectsize) %(path)"])
        .ok()
        .filter(|out| out.succeeded() && !out.truncated)?;
    let mut sizes = Sizes::new(&repo.prefix);
    let mut files = Vec::new();
    let mut reads = 0;
    for entry in out.stdout.split('\0') {
        let Some((kept, name)) = entry.split_once(' ') else {
            continue;
        };
        let Ok(kept) = kept.parse::<u64>() else {
            continue;
        };
        if !(POINTER_LEAST..POINTER_MOST).contains(&kept) {
            continue;
        }
        let name = format!("{}{}", repo.prefix, nfc(name));
        if changed.contains(name.as_str()) {
            continue;
        }
        let size = match sizes.of(&name) {
            Size::None => continue,
            // Not what git keeps: what that stands for.
            Size::Bytes(size) if size != kept => {
                files.push(File {
                    name,
                    pointer: false,
                    size,
                });
                continue;
            }
            Size::Bytes(size) => size,
            Size::Unknown => 0,
        };
        reads += 1;
        if reads > READS {
            return None;
        }
        // Not one, it's a small file like any other.
        let file = looked_at(name, size, &repo.prefix);
        if file.pointer {
            files.push(file);
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Some(files)
}

/// The large files as Git LFS lists them, which takes seconds when they're thousands.
/// `None` when it fails, or says more than Chita keeps of an answer.
fn by_asking(repo: &Snapshot, changed: &HashSet<&str>) -> Option<Vec<File>> {
    let out = git(&["lfs", "ls-files", "--json"])
        .ok()
        .filter(|out| !out.truncated)?;
    let listed = if out.succeeded() {
        Listed::read(Ok(&out.stdout))
    } else {
        Listed::read(Err(&out.stderr))
    };
    let Listed::Files(files) = listed else {
        return None;
    };
    let mut sizes = Sizes::new(&repo.prefix);
    let mut files: Vec<File> = files
        .into_iter()
        .map(|f| (nfc(&f.name).into_owned(), !f.present))
        .filter(|(name, _)| name.starts_with(&repo.prefix) && !changed.contains(name.as_str()))
        .map(|(name, pointer)| File {
            size: match sizes.of(&name) {
                Size::Bytes(size) => size,
                _ => 0,
            },
            name,
            pointer,
        })
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Some(files)
}

/// Whether the repository has Git LFS keep files: the folder's own `.gitattributes`, or
/// (`below`: the folder is below the repository's root) the root's as committed at `commit`
/// (`None`: read now, not kept).
pub fn uses_lfs(below: bool, commit: Option<&str>) -> bool {
    thread_local! {
        /// By the commit: it changes only with one.
        static ROOT: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
    }
    let here = chita_ext_sdk::read_file(".gitattributes")
        .is_ok_and(|bytes| lfs::uses_lfs(&String::from_utf8_lossy(&bytes)));
    if here || !below {
        return here;
    }
    let commit = commit.filter(|c| !c.is_empty());
    if let Some(commit) = commit
        && let Some(kept) = ROOT.with_borrow(|k| {
            k.as_ref()
                .filter(|(at, _)| at == commit)
                .map(|(_, uses)| *uses)
        })
    {
        return kept;
    }
    let uses = git_ok(&["show", "HEAD:.gitattributes"]).is_ok_and(|t| lfs::uses_lfs(&t));
    if let Some(commit) = commit {
        ROOT.with_borrow_mut(|k| *k = Some((commit.to_owned(), uses)));
    }
    uses
}

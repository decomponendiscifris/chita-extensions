//! What isn't git's yet, kept through what git does: files it ignores where a commit has one
//! of the same name (git writes over them without a word), and what's staged while commits
//! are made again or the branch moves. Abort's share is in [`crate::abort`].

use crate::said::{self, Trouble};
use crate::screens::InProgress;
use crate::{all_of, failure, git, git_ok, in_chunks, in_folder, listed_in_chunks, nfc, repo};
use chita_ext_sdk::{tr, tr_with};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

/// `git diff` of names alone, from the repository's root whatever folder is viewed.
pub const NAMES: [&str; 4] = ["diff", "--name-only", "--no-renames", "-z"];

/// The names in NUL-ended output.
pub fn each(listed: &str) -> Vec<String> {
    listed
        .split('\0')
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn names(more: &[&str]) -> Result<Vec<String>, Trouble> {
    Ok(each(&all_of(&[&NAMES[..], more].concat())?))
}

/// [`names`], to look them up in.
pub fn set_of(more: &[&str]) -> Result<HashSet<String>, Trouble> {
    Ok(names(more)?.into_iter().collect())
}

/// The commit `name` is, if it is one.
pub fn commit(name: &str) -> Option<String> {
    git_ok(&["rev-parse", "-q", "--verify", name])
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
}

/// The same, when git still has it: a whole hash is one to git, whether or not it does.
pub fn still_there(name: &str) -> Option<String> {
    commit(&format!("{name}^{{commit}}"))
}

thread_local! {
    /// The settings, read once for a command.
    static SETTINGS: RefCell<Option<repo::Config>> = const { RefCell::new(None) };
    /// What [`unrecorded`] found for it.
    static UNRECORDED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Forgets the settings: another command starts.
pub fn another_command() {
    SETTINGS.set(None);
    UNRECORDED.set(None);
}

/// The same for a screen, which goes by the settings kept with the repository.
pub fn a_screen(settings: &repo::Config) {
    SETTINGS.set(Some(settings.clone()));
    UNRECORDED.set(None);
}

/// Whether this repository keeps no record of where the branch checked out has been
/// (`core.logAllRefUpdates`): commits that leave it aren't found again.
pub fn unrecorded() -> bool {
    if let Some(known) = UNRECORDED.get() {
        return known;
    }
    let none = unrecorded_of(crate::checked_out_now().as_deref());
    UNRECORDED.set(Some(none));
    none
}

/// The same of `branch`, or of HEAD on none. Where HEAD has been isn't where the branch has.
pub fn unrecorded_of(branch: Option<&str>) -> bool {
    let name = branch.map_or_else(|| "HEAD".to_owned(), |b| format!("refs/heads/{b}"));
    setting("core.logallrefupdates") == Some(false)
        // One started before goes on.
        && !git_ok(&["log", "-g", "-n", "1", "--format=%H", &name, "--"])
            .is_ok_and(|log| !log.trim().is_empty())
}

/// Whether the setting `key` (lowercase) is true or false; `None` when it isn't set. One
/// that's neither is taken for true.
pub fn setting(key: &str) -> Option<bool> {
    SETTINGS.with_borrow_mut(|kept| {
        let set = kept.get_or_insert_with(repo::Config::read).get(key)?;
        Some(repo::Config::truth(set) != Some(false))
    })
}

// MARK: Files git ignores

/// A name as the disk tells it from others: in any case or form it's the same file.
pub fn same(name: &str) -> String {
    nfc::nfc(&name.to_lowercase()).into_owned()
}

/// Which of the untracked `entries` (as `git status -z` lists them, a folder with a slash at
/// its end) are where one of `written` goes: the file itself, what's in a folder a file
/// takes the place of, or a file where a folder goes. And the listed folders one goes in.
pub fn where_written(entries: &[String], written: &[String]) -> (Vec<String>, Vec<String>) {
    let files: HashSet<String> = written.iter().map(|w| same(w)).collect();
    let mut folders: HashSet<String> = HashSet::new();
    for file in &files {
        let mut at = file.as_str();
        while let Some((folder, _)) = at.rsplit_once('/') {
            if !folders.insert(folder.to_owned()) {
                break;
            }
            at = folder;
        }
    }
    let mut found = Vec::new();
    let mut inside = Vec::new();
    for entry in entries {
        let name = same(entry.trim_end_matches('/'));
        let mut above = name.as_str();
        let under_a_file = std::iter::from_fn(|| {
            above = above.rsplit_once('/')?.0;
            Some(above)
        })
        .any(|folder| files.contains(folder));
        if files.contains(&name) || under_a_file {
            found.push(entry.clone());
        } else if folders.contains(&name) {
            if entry.ends_with('/') {
                inside.push(entry.clone());
            } else {
                found.push(entry.clone());
            }
        }
    }
    (found, inside)
}

/// The untracked files, listed as `how` says, where one of `written` goes and the folders one
/// goes in ([`where_written`]), each with whether git ignores it.
fn found_where(how: &str, ignored_only: bool, written: &[String]) -> Result<[Found; 2], Trouble> {
    Ok(those_where(
        untracked(how, ignored_only, written)?.found,
        written,
    ))
}

/// The same, of those `listed`.
fn those_where(listed: Found, written: &[String]) -> [Found; 2] {
    let listed: HashMap<String, bool> = listed.into_iter().collect();
    let entries: Vec<String> = listed.keys().cloned().collect();
    let (found, inside) = where_written(&entries, written);
    [found, inside].map(|mut names| {
        names.sort();
        names.into_iter().map(|n| (n.clone(), listed[&n])).collect()
    })
}

type Found = Vec<(String, bool)>;

/// The untracked files of the repository, as [`untracked`] lists them.
struct Listed {
    found: Found,
    /// The tracked files that aren't on the disk.
    off: Vec<String>,
    /// There are too many to have them all: these are those where something is written.
    cut: bool,
}

/// Untracked files where one of `written` (paths from the root) would go, those git ignores
/// among them; only those with `ignored_only`, git itself stopping for the others. Each with
/// whether git ignores it. From the root, wherever in the repository.
fn in_the_way(written: &[String], ignored_only: bool) -> Result<Found, Trouble> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let listed = untracked("--ignored=matching", ignored_only, written)?;
    those_in_the_way(listed, written, ignored_only)
}

/// The same, with what [`untracked`] listed.
fn those_in_the_way(
    Listed { found, off, .. }: Listed,
    written: &[String],
    ignored_only: bool,
) -> Result<Found, Trouble> {
    // Where a tracked file was, git leaves an ignored folder out of the short list.
    if where_written(&off, written).0.is_empty() {
        let [found, inside] = those_where(found, written);
        if inside.is_empty() {
            return Ok(found);
        }
    }
    // An ignored folder is listed as one: what's in it, only when a file goes there. One
    // that's still a folder is a repository of its own, and git says nothing of its files.
    let [mut found, repositories] = found_where("--ignored=traditional", ignored_only, written)?;
    found.extend(repositories);
    Ok(found)
}

/// The repositories inside this one, not its submodules, where one of `written` would go: git
/// puts them in no stash, and a hard reset writes in them or deletes them whole. Not where the
/// commit `to` has a submodule: its folder is left alone.
fn repositories_in_the_way(written: &[String], to: &str) -> Result<Vec<String>, Trouble> {
    let folders = |[found, inside]: [Found; 2]| -> Vec<String> {
        let all = found.into_iter().chain(inside).map(|(name, _)| name);
        all.filter(|n| n.ends_with('/')).collect()
    };
    if written.is_empty() || folders(found_where("--ignored=matching", false, written)?).is_empty()
    {
        return Ok(Vec::new());
    }
    let mut left = Vec::new();
    for name in folders(found_where("--ignored=traditional", false, written)?) {
        let path = name.trim_end_matches('/');
        if !written.iter().any(|w| w == path)
            || !all_of(&["ls-tree", "-z", "--full-tree", to, "--", path])?.starts_with("160000 ")
        {
            left.push(name);
        }
    }
    Ok(left)
}

/// The untracked files of the repository, from its root, each with whether git ignores it:
/// those it does, listed as `ignored` says, and the others unless `ignored_only`. Of a list
/// too long to have whole, only what's at `written`. And the tracked files that aren't on the
/// disk.
fn untracked(ignored: &str, ignored_only: bool, written: &[String]) -> Result<Listed, Trouble> {
    let status = |how: &str, names: &[String]| {
        let mut args = vec![
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=all",
            how,
        ];
        if !names.is_empty() {
            args.push("--");
            args.extend(names.iter().map(String::as_str));
        }
        git(&args)
    };
    let whole = status(ignored, &[])?;
    let cut = whole.truncated;
    let listed = if !whole.succeeded() {
        return Err(failure(&whole));
    } else if !whole.truncated {
        whole.stdout
    } else {
        let here = in_folder(&written.join("\0"), &repo::prefix()?)
            .ok_or_else(|| Trouble::from(tr("Too many changes to list them all here.")))?;
        let mut listed = String::new();
        for names in here.chunks(200) {
            let some = status("--ignored=traditional", names)?;
            if !some.succeeded() {
                return Err(failure(&some));
            }
            listed.push_str(&some.stdout);
        }
        listed
    };
    let (mut found, mut off) = (Vec::new(), Vec::new());
    for entry in each(&listed) {
        let Some((marks, name)) = entry.split_at_checked(3) else {
            continue;
        };
        match marks {
            "!! " => found.push((name.to_owned(), true)),
            "?? " if !ignored_only => found.push((name.to_owned(), false)),
            marks if marks.ends_with("D ") => off.push(name.to_owned()),
            _ => {}
        }
    }
    Ok(Listed { found, off, cut })
}

/// The files git ignores, or whose folder it does (with a slash at its end), wherever in the
/// repository.
pub fn ignored() -> Result<Vec<String>, Trouble> {
    let listed = untracked("--ignored=matching", true, &[])?;
    Ok(listed.found.into_iter().map(|(name, _)| name).collect())
}

/// Each path in `git diff --raw -z` or `git log --raw -z` output with the contents it had
/// and got, those of files alone.
pub fn contents_in(raw: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut fields = raw.split('\0').map(|f| f.trim_start_matches('\n'));
    while let Some(field) = fields.next() {
        // ":100644 100755 <before> <after> M", then the path.
        let Some(about) = field.strip_prefix(':') else {
            continue;
        };
        let about: Vec<&str> = about.split(' ').collect();
        let (Some(path), [before, after, old, new, ..]) = (fields.next(), about.as_slice()) else {
            continue;
        };
        for (mode, contents) in [(before, old), (after, new)] {
            if mode.starts_with("100") && contents.bytes().any(|b| b != b'0') {
                found.push((path.to_owned(), (*contents).to_owned()));
            }
        }
    }
    found
}

/// The most files whose contents are compared: with more in the way, they're named.
const COMPARED: usize = 20;

/// Commits a command makes again one after the other, or a stash it brings back: where one
/// adds a file to a folder renamed since, git puts it in the folder's new place, which no
/// commit has and no list of names says.
#[derive(Debug, Clone)]
struct Again {
    /// What's checked out before the first.
    ours: String,
    /// What each is made against, and the commit; `None` when they can't be told.
    steps: Option<Vec<(String, String)>>,
}

/// The most commits made again in memory.
const AGAIN: usize = 300;

/// Every folder `names` are in, as the disk tells them apart.
fn folders_of(names: &[String]) -> HashSet<String> {
    let mut folders = HashSet::new();
    for name in names {
        let name = same(name);
        let mut at = name.as_str();
        while let Some((folder, _)) = at.rsplit_once('/') {
            if !folders.insert(folder.to_owned()) {
                break;
            }
            at = folder;
        }
    }
    folders
}

/// Where a folder may have been renamed to, `leaves` having gone and `added` come: the new
/// folder of a file, and those above it as long as what's below has the same names, as git
/// takes them. With too many to tell, any folder added to.
fn renamed_to(leaves: &[String], added: &[String]) -> HashSet<String> {
    let folder = |n: &String| {
        let name = same(n);
        name.rsplit_once('/')
            .map(|(f, _)| f.to_owned())
            .unwrap_or_default()
    };
    let from: HashSet<String> = leaves.iter().map(folder).collect();
    let to: HashSet<String> = added.iter().map(folder).collect();
    if from.is_empty() {
        return HashSet::new();
    }
    if from.len() * to.len() > 50_000 {
        let mut all = folders_of(added);
        all.insert(String::new());
        return all;
    }
    let mut all = HashSet::new();
    let cut = |f: &str| match f.rsplit_once('/') {
        Some((above, last)) => (above.to_owned(), last.to_owned()),
        None => (String::new(), f.to_owned()),
    };
    for to in &to {
        for from in from.iter().filter(|from| *from != to) {
            let (mut from, mut to) = (from.clone(), to.clone());
            while from != to {
                all.insert(to.clone());
                let ((a, x), (b, y)) = (cut(&from), cut(&to));
                if x != y || x.is_empty() {
                    break;
                }
                (from, to) = (a, b);
            }
        }
    }
    all
}

/// Whether `entry` (a folder git lists whole ends in a slash) is in one of the `folders`, or
/// has one in it.
fn is_among(entry: &str, folders: &HashSet<String>) -> bool {
    if folders.is_empty() {
        return false;
    }
    let name = same(entry.trim_end_matches('/'));
    let mut at = name.as_str();
    loop {
        if folders.contains(at) {
            return true;
        }
        match at.rsplit_once('/') {
            Some((above, _)) => at = above,
            None => break,
        }
    }
    let inside = format!("{name}/");
    folders.contains("") || (entry.ends_with('/') && folders.iter().any(|f| f.starts_with(&inside)))
}

/// Which of the `untracked` files may be where git puts one of `added` in another folder: in
/// any, what's below the one renamed keeps its name. Or under a name that says whose it is
/// (`name~HEAD`).
fn may_be_hit(untracked: &Found, added: &[String], known: &[String]) -> Vec<String> {
    let parts = |names: &[String]| -> HashSet<String> {
        let parts = names.iter().flat_map(|n| {
            let parts: Vec<String> = same(n).split('/').map(str::to_owned).collect();
            parts
        });
        parts.collect()
    };
    let (added, known) = (parts(added), parts(known));
    let hit = untracked.iter().filter(|(entry, _)| {
        let entry = same(entry.trim_end_matches('/'));
        let last = entry.rsplit('/').next().unwrap_or_default();
        added.contains(last) || last.split_once('~').is_some_and(|(n, _)| known.contains(n))
    });
    hit.map(|(name, _)| name.clone()).collect()
}

/// What's staged as a tree, or the last commit with nothing staged.
fn staged_tree() -> String {
    let made = git_ok(&["stash", "create"]).unwrap_or_default();
    match made.trim() {
        "" => "HEAD".to_owned(),
        made => format!("{made}^2^{{tree}}"),
    }
}

/// What a command is about to write in the work tree, as git lists it (`git diff` and `git
/// log` of names, from the root). Every command that moves the work tree asks it first what
/// isn't git's there: git stops for an untracked file, but writes over one it ignores.
#[derive(Debug, Default, Clone)]
pub struct Writes {
    /// How the paths were listed, for their contents to be.
    listings: Vec<Vec<String>>,
    paths: Vec<String>,
    /// Those, and the files that go.
    touched: Vec<String>,
    /// The paths where there was no file, or one of another kind (a link, a submodule).
    appearing: Vec<String>,
    /// The files that go, at any point.
    leaves: Vec<String>,
    /// The submodules something else takes the place of.
    submodules: Vec<String>,
    /// What's made again on the way, and the files it adds.
    again: Vec<Again>,
    added: Vec<String>,
    /// What [`Writes::made_again`] worked out.
    made: OnceCell<Option<Box<Writes>>>,
    /// Told from the index: what it has that isn't there.
    leaving: Option<Vec<String>>,
    /// There's no commit yet.
    unborn: bool,
    /// A folder may have been renamed before what's listed.
    renamed_before: bool,
    /// What goes isn't listed: any untracked file may be where something made again goes.
    anywhere: bool,
    /// Git couldn't say how it would merge: where it writes is taken from what was changed.
    guessed: bool,
    /// Those written on the way, by one commit of several: another may take them away.
    passing: HashSet<String>,
    /// The untracked files git doesn't ignore count too: it would stop for them halfway.
    every: bool,
}

impl Writes {
    fn listed(args: &[&str]) -> Result<Writes, Trouble> {
        let listings = vec![args.iter().map(|a| (*a).to_owned()).collect()];
        // What goes is asked for too: what takes its place may be another kind of thing.
        let raw: Vec<&str> = args
            .iter()
            .filter(|a| !matches!(**a, "--diff-filter=d" | "--diff-filter=a"))
            .map(|a| if *a == "--name-only" { "--raw" } else { a })
            .collect();
        if let Ok(raw) = all_of(&raw) {
            let back = args
                .iter()
                .any(|a| matches!(*a, "--diff-filter=a" | "--diff-filter=D"));
            return Ok(Writes {
                listings,
                ..Writes::changes(&raw, back)
            });
        }
        // Too long with all it says, or git says why here.
        let mut paths = each(&all_of(args)?);
        for path in &mut paths {
            // In a log, a line of its own ends each commit's.
            *path = path.trim_start_matches('\n').to_owned();
        }
        Ok(Writes {
            listings,
            touched: paths.clone(),
            appearing: paths.clone(),
            leaves: paths.clone(),
            paths,
            ..Writes::default()
        })
    }

    /// The changes in `git diff --raw -z` or `git log --raw -z` output, made or, with `back`,
    /// taken back.
    fn changes(raw: &str, back: bool) -> Writes {
        let mut all = Writes::default();
        let mut fields = raw.split('\0').map(|f| f.trim_start_matches('\n'));
        while let Some(field) = fields.next() {
            // ":100644 100755 <before> <after> M", then the path.
            let Some(about) = field.strip_prefix(':') else {
                continue;
            };
            let mut modes = about.split(' ');
            let (Some(old), Some(new), Some(path)) = (modes.next(), modes.next(), fields.next())
            else {
                continue;
            };
            let (from, to) = if back { (new, old) } else { (old, new) };
            let (from, to) = (from.get(..3), to.get(..3));
            all.touched.push(path.to_owned());
            if from == Some("160") && to != from {
                all.submodules.push(path.to_owned());
            }
            if to != Some("000") {
                all.paths.push(path.to_owned());
                if from != to {
                    all.appearing.push(path.to_owned());
                }
            } else {
                all.leaves.push(path.to_owned());
            }
        }
        // One that only goes keeps its folder: git deletes what's in it for something else.
        if !all.submodules.is_empty() {
            let entries: Vec<String> = all.submodules.iter().map(|n| format!("{n}/")).collect();
            let (over, inside) = where_written(&entries, &all.appearing);
            all.submodules = [over, inside].concat();
        }
        all
    }

    /// Going from `ours` to what git makes of merging `theirs` into it, from `base` or where
    /// they parted, and the tree of that: a file may go where no commit has it, in a folder
    /// renamed since or under a name that says whose it is. `None` when git can't tell.
    fn merged(ours: &str, theirs: &str, base: Option<&str>) -> Option<(String, Writes)> {
        let base = base.map(|b| format!("--merge-base={b}"));
        let mut args = vec![
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
        ];
        args.extend(base.as_deref());
        args.extend([ours, theirs]);
        let out = git(&args).ok()?;
        // 1: with conflicts, which are in the tree as git would leave them.
        if !matches!(out.status, 0 | 1) {
            return None;
        }
        let tree = out.stdout.split('\0').next().filter(|t| !t.is_empty())?;
        let writes = Writes::between(ours, tree).ok()?;
        Some((tree.to_owned(), writes))
    }

    /// The same, with what's made again.
    fn then(mut self, ours: &str, steps: Option<Vec<(String, String)>>) -> Writes {
        self.made.take();
        if steps.as_ref().is_none_or(|s| !s.is_empty()) {
            self.added.extend(self.appearing.iter().cloned());
            self.again.push(Again {
                ours: ours.to_owned(),
                steps,
            });
        }
        self
    }

    /// The same, where git puts what isn't committed aside and brings it back at the end, in
    /// what `ours` becomes: the files staged as new are added then, and what was brought
    /// meanwhile follows a folder whose new name is staged.
    pub fn and_back(mut self, ours: Option<&str>) -> Result<Writes, Trouble> {
        self.made.take();
        let new = names(&["--cached", "--diff-filter=A"])?;
        if new.is_empty() {
            return Ok(self);
        }
        self.added.extend(new);
        self.added.extend(self.appearing.iter().cloned());
        self.leaves.extend(names(&["--cached", "--diff-filter=D"])?);
        // `git add -N` has git make no stash: not known then.
        let made = git_ok(&["stash", "create"]).unwrap_or_default();
        let made = Some(made.trim().to_owned()).filter(|m| !m.is_empty());
        let step = made.map(|made| (format!("{made}^1"), made));
        match (self.again.last_mut(), ours) {
            (Some(again), None) => match (&mut again.steps, step) {
                (Some(steps), Some(step)) => steps.push(step),
                (steps, _) => *steps = None,
            },
            (_, ours) => self.again.push(Again {
                ours: ours.unwrap_or("HEAD").to_owned(),
                steps: step.map(|step| vec![step]),
            }),
        }
        Ok(self)
    }

    /// Everything written by what's made again, worked out in memory; `None` when it can't
    /// be.
    fn made_again(&self) -> Option<&Writes> {
        let made = || self.make_again().map(Box::new);
        self.made.get_or_init(made).as_deref()
    }

    fn make_again(&self) -> Option<Writes> {
        let mut all = Writes::default();
        for again in &self.again {
            let steps = again.steps.as_ref().filter(|s| s.len() <= AGAIN)?;
            let mut ours = again.ours.clone();
            for (base, theirs) in steps {
                let (tree, writes) = Writes::merged(&ours, theirs, Some(base))?;
                all = all.and(writes);
                ours = tree;
            }
        }
        Some(all)
    }

    /// The untracked files that may be where something made again goes, `listed` being all
    /// there are, and whether it's worth working out: most often it isn't. A file added to a
    /// folder goes to where this side renamed it, and those this side has go where a commit
    /// renames theirs.
    fn may_hit(&self, listed: &Listed) -> (Vec<String>, bool) {
        let Listed { found, off, cut } = listed;
        if self.again.is_empty() || (found.is_empty() && off.is_empty() && !cut) {
            return (Vec::new(), false);
        }
        let to = renamed_to(&self.leaves, &self.added);
        let mut added = self.added.clone();
        if !self.renamed_before {
            // A folder renamed has lost a file, here or on the way.
            let left = folders_of(&self.leaves);
            added.retain(|name| {
                let folders = folders_of(std::slice::from_ref(name));
                folders.iter().any(|folder| left.contains(folder))
            });
        }
        let known = [&self.added[..], &self.touched[..]].concat();
        let mut hit = may_be_hit(found, &added, &known);
        let there = found.iter().filter(|(entry, _)| is_among(entry, &to));
        hit.extend(there.map(|(name, _)| name.clone()));
        hit.sort();
        hit.dedup();
        // An ignored folder where a tracked file was isn't listed.
        let hidden = || off.iter().any(|name| is_among(name, &to));
        let worth_it = !hit.is_empty() || self.anywhere || *cut || hidden();
        (hit, worth_it)
    }

    /// `paths` (from the root), all of which git would stop for.
    pub fn files(paths: Vec<String>) -> Writes {
        Writes {
            paths,
            every: true,
            ..Writes::default()
        }
    }

    /// Moving the work tree from `from` to `to`.
    pub fn between(from: &str, to: &str) -> Result<Writes, Trouble> {
        Writes::listed(
            &[
                &NAMES[..],
                &["--diff-filter=d", "--end-of-options", from, to, "--"],
            ]
            .concat(),
        )
    }

    /// Moving the work tree to `to`, told from the index: for what git doesn't stop for
    /// ([`Writes::refused_beyond_git`]).
    pub fn from_the_index(to: &str) -> Result<Writes, Trouble> {
        let args = ["diff", "--raw", "--no-renames", "-z", "--cached"];
        let raw = all_of(&[&args[..], &["--end-of-options", to, "--"]].concat())?;
        let mut writes = Writes::changes(&raw, true);
        let written: HashSet<&String> = writes.paths.iter().collect();
        let leaving = writes.touched.iter().filter(|n| !written.contains(n));
        writes.leaving = Some(leaving.cloned().collect());
        Ok(writes)
    }

    /// Going back to `to`, for what isn't in the index any more.
    pub fn back_to(to: &str) -> Result<Writes, Trouble> {
        Writes::listed(&[&NAMES[..], &["--cached", "--diff-filter=D", to, "--"]].concat())
    }

    /// Merging `other` into what's checked out: what it changed since the two parted.
    pub fn merge(other: &str) -> Result<Writes, Trouble> {
        if let Some((tree, writes)) = Writes::merged("HEAD", other, None) {
            if setting("merge.autostash") == Some(true) {
                return writes.and_back(Some(&tree));
            }
            return Ok(writes);
        }
        if crate::unborn() {
            let args = ["ls-tree", "-r", "--full-tree", "--name-only", "-z", other];
            return Ok(Writes {
                unborn: true,
                ..Writes::files(each(&all_of(&args)?))
            });
        }
        let range = format!("HEAD...{other}");
        let args = [&NAMES[..], &["--diff-filter=d", &range, "--"]].concat();
        let mut writes = Writes::listed(&args).or_else(|why| {
            // Histories with nothing in common: everything it has.
            if why.details.contains("no merge base") || why.text.contains("no merge base") {
                Writes::between("HEAD", other)
            } else {
                Err(why)
            }
        })?;
        writes.guessed = true;
        Ok(writes)
    }

    /// Bringing back the stash at `place`, the files git had.
    pub fn stashed(place: &str) -> Result<Writes, Trouble> {
        let base = format!("{place}^1");
        let writes = Writes::between(&base, place)?;
        // Git merges it into what's staged: a folder may be renamed there alone.
        let staged = !names(&["--cached"])?.is_empty();
        let ours = if staged { staged_tree() } else { "HEAD".into() };
        Ok(match Writes::merged(&ours, place, Some(&base)) {
            Some((_, merged)) => writes.and(merged),
            None => writes,
        })
    }

    fn log(which: &[&str]) -> Result<Writes, Trouble> {
        let mut args = vec![
            "log",
            "--format=",
            "--name-only",
            "--no-renames",
            "--diff-merges=first-parent",
            "-z",
        ];
        args.extend(which);
        args.push("--");
        Writes::listed(&args)
    }

    /// The changes of `commits` brought in again, or taken back, in this order. Of several,
    /// git would stop halfway for an untracked file too, and go past that commit when it
    /// continues.
    pub fn commits(commits: &[String], back: bool) -> Result<Writes, Trouble> {
        if commits.is_empty() {
            return Ok(Writes::default());
        }
        // What's deleted isn't written; taken back, what was added goes.
        let filter = if back {
            "--diff-filter=a"
        } else {
            "--diff-filter=d"
        };
        let mut which = vec!["--no-walk=unsorted", filter, "--end-of-options"];
        which.extend(commits.iter().map(String::as_str));
        let mut writes = Writes::log(&which)?;
        writes.renamed_before = true;
        writes.anywhere = true;
        let mut steps = Writes::steps(commits);
        for step in steps.iter_mut().flatten().filter(|_| back) {
            std::mem::swap(&mut step.0, &mut step.1);
        }
        let writes = writes.then("HEAD", steps);
        Ok(if commits.len() > 1 {
            writes.every().passing()
        } else {
            writes
        })
    }

    /// The commits of the branch that `onto` hasn't made again on it, the work tree moved
    /// there first. What isn't committed is put aside meanwhile.
    pub fn rebase(onto: &str) -> Result<Writes, Trouble> {
        let not = format!("^{onto}");
        let range = ["HEAD", &not];
        let listed = [
            &["rev-list", "--reverse", "--topo-order", "--no-merges"],
            &range[..],
        ];
        let commits: Vec<String> = all_of(&[&listed.concat()[..], &["--"]].concat())?
            .lines()
            .map(str::to_owned)
            .collect();
        Writes::rebase_listed(Some(onto), &commits)
    }

    /// `commits` made again in this order on `onto` (from the first, with none), where the
    /// work tree goes first.
    pub fn rebase_listed(onto: Option<&str>, commits: &[String]) -> Result<Writes, Trouble> {
        let not = onto.map(|onto| format!("^{onto}"));
        let range: Vec<&str> = ["HEAD"].into_iter().chain(not.as_deref()).collect();
        let writes = Writes::log(&range)?.passing();
        let writes = match onto {
            Some(onto) => writes.and(Writes::between("HEAD", onto)?),
            None => writes,
        };
        let empty;
        let ours = match onto {
            Some(onto) => onto,
            None => {
                empty = crate::empty_tree();
                &empty
            }
        };
        // With no commit to make again, it comes back where the branch goes.
        let back = commits.is_empty().then_some(ours);
        writes
            .then(ours, Writes::steps(commits))
            .and_back(back)
            .map(Writes::every)
    }

    /// Each of `commits` against the one it was made on. Asked of git together; `None` when
    /// it doesn't know one.
    fn steps(commits: &[String]) -> Option<Vec<(String, String)>> {
        if commits.is_empty() || commits.len() > AGAIN {
            return commits.is_empty().then(Vec::new);
        }
        let args = [
            "rev-list",
            "--parents",
            "--no-walk=unsorted",
            "--end-of-options",
        ];
        let names: Vec<&str> = commits.iter().map(String::as_str).collect();
        let listed = all_of(&[&args[..], &names, &["--"]].concat()).ok()?;
        let parents: HashMap<&str, Option<&str>> = listed
            .lines()
            .filter_map(|line| {
                let mut words = line.split(' ');
                Some((words.next()?, words.next()))
            })
            .collect();
        let made_on = |commit: &String| {
            let parent = parents.get(commit.as_str())?;
            Some(parent.map_or_else(crate::empty_tree, str::to_owned))
        };
        commits
            .iter()
            .map(|c| Some((made_on(c)?, c.clone())))
            .collect()
    }

    /// The rest of a rebase that stopped, of the branch at `from`: `commits` still to make
    /// again, when git's list of them can be read, and `aside`, what it put aside before.
    pub fn rest_of_rebase(
        from: &str,
        commits: Option<&[String]>,
        aside: Option<&str>,
    ) -> Result<Writes, Trouble> {
        let mut writes = Writes::log(&["--end-of-options", from, "^HEAD"])?.passing();
        writes.renamed_before = true;
        let mut steps = commits.and_then(Writes::steps);
        if let Some(aside) = aside {
            let base = format!("{aside}^1");
            writes
                .added
                .extend(names(&["--diff-filter=A", &base, aside, "--"])?);
            if let Some(steps) = &mut steps {
                steps.push((base, aside.to_owned()));
            }
        }
        Ok(writes.then(&staged_tree(), steps).every())
    }

    /// Trying any commit of `range` (as `git log` takes it), which a bisect picks itself:
    /// whatever they changed, and what those they were made on have.
    pub fn any_of(range: &[&str]) -> Result<Writes, Trouble> {
        let listed = all_of(&[&["log", "--boundary", "--format=%m%H"], range].concat())?;
        let mut writes = Writes::log(range)?.passing();
        for edge in listed.lines().filter_map(|l| l.strip_prefix('-')) {
            writes = writes.and(Writes::between("HEAD", edge)?);
        }
        Ok(writes)
    }

    /// Any commit a series may have: one the branch hasn't, to bring in, or one it has, to
    /// take back.
    pub fn any_picked(back: bool) -> Result<Writes, Trouble> {
        let writes = if back {
            Writes::log(&["--diff-filter=a", "HEAD"])
        } else {
            Writes::log(&["--diff-filter=d", "--all", "--reflog", "--not", "HEAD"])
        };
        let mut writes = writes?.passing();
        writes.renamed_before = true;
        Ok(writes.then("HEAD", None))
    }

    /// Both.
    pub fn and(mut self, other: Writes) -> Writes {
        self.listings.extend(other.listings);
        self.paths.extend(other.paths);
        self.touched.extend(other.touched);
        self.appearing.extend(other.appearing);
        self.leaves.extend(other.leaves);
        self.submodules.extend(other.submodules);
        self.made.take();
        self.again.extend(other.again);
        self.added.extend(other.added);
        self.renamed_before |= other.renamed_before;
        self.anywhere |= other.anywhere;
        self.passing.extend(other.passing);
        self.guessed |= other.guessed;
        self.unborn |= other.unborn;
        self.leaving = None;
        self.every |= other.every;
        self
    }

    fn passing(mut self) -> Writes {
        self.passing = self.paths.iter().cloned().collect();
        self
    }

    /// The same, the untracked files git would stop for said too.
    pub fn every(mut self) -> Writes {
        self.every = true;
        self
    }

    /// The same without `paths`.
    pub fn except(mut self, paths: &HashSet<String>) -> Writes {
        self.paths.retain(|p| !paths.contains(p));
        self
    }

    /// The files in the way, from the root. One git ignores that's the same as what's
    /// written there isn't: nothing of it goes.
    pub fn in_the_way(&self) -> Result<Vec<String>, Trouble> {
        Ok(self.compared()?.0)
    }

    /// [`Writes::in_the_way`], and the files that aren't for being the same as what's written.
    pub fn compared(&self) -> Result<(Vec<String>, HashSet<String>), Trouble> {
        if self.paths.is_empty() && self.again.is_empty() {
            return Ok((self.submodules_there()?, HashSet::new()));
        }
        let listed = untracked("--ignored=matching", false, &self.paths)?;
        let (may_hit, worth_it) = self.may_hit(&listed);
        let mut found = those_in_the_way(listed, &self.paths, false)?;
        // Those of a commit on the way count as they are: nothing is compared with them.
        let mut also = Vec::new();
        if worth_it {
            match self.made_again() {
                Some(writes) => {
                    also = in_the_way(&writes.paths, !self.every)?;
                    also.retain(|(name, _)| !found.iter().any(|(n, _)| n == name));
                }
                None => found.extend(may_hit.into_iter().map(|name| (name, true))),
            }
        }
        let sparse = !self.every && found.iter().any(|(_, ignored)| !ignored) && is_sparse();
        if !self.every && !sparse {
            // Git stops for the others itself.
            found.retain(|(_, ignored)| *ignored);
        }
        let ignored = found.iter().filter(|(_, i)| *i || sparse);
        let ignored: Vec<&String> = ignored.map(|(n, _)| n).collect();
        let same = if ignored.is_empty() || ignored.len() > COMPARED {
            HashSet::new()
        } else {
            self.unchanged(&ignored)
        };
        let left = found.into_iter().map(|(name, _)| name);
        let mut left: Vec<String> = left.filter(|n| !same.contains(n)).collect();
        left.extend(also.into_iter().map(|(name, _)| name));
        left.extend(self.submodules_there()?);
        Ok((left, same))
    }

    /// The submodules something else takes the place of, with anything in their folder: git
    /// deletes it whole, the repository in it too.
    pub fn submodules_there(&self) -> Result<Vec<String>, Trouble> {
        if self.submodules.is_empty() {
            return Ok(Vec::new());
        }
        let prefix = repo::prefix()?;
        let mut there = self.submodules.clone();
        there.retain(|name| {
            crate::below(name, &prefix).is_none_or(|here| {
                chita_ext_sdk::list_folder(here.trim_end_matches('/')).is_ok_and(|l| !l.is_empty())
            })
        });
        there.sort();
        there.dedup();
        Ok(there)
    }

    /// The staged files that would go with the folder they're in, or under another case of
    /// their name: git stops for one it would write over, not for these.
    fn staged_there(&self) -> Result<Vec<String>, Trouble> {
        let none_leaves = self
            .leaving
            .as_ref()
            .is_some_and(|leaving| where_written(leaving, &self.appearing).0.is_empty());
        if self.appearing.is_empty() || none_leaves {
            return Ok(Vec::new());
        }
        let staged = names(&["--cached", "--diff-filter=d"])?;
        let own: HashSet<&String> = staged.iter().collect();
        let others = self.appearing.iter().filter(|n| !own.contains(n));
        let others: Vec<String> = others.cloned().collect();
        Ok(where_written(&staged, &others).0)
    }

    /// Why the work tree can't be moved there with what's staged: what isn't git's is in the
    /// way, or what's staged would go.
    pub fn refused(&self) -> Option<Trouble> {
        refused_for(self.in_the_way()).or_else(|| self.staged_refused())
    }

    /// The same, only where git wouldn't stop by itself.
    pub fn refused_beyond_git(&self) -> Option<Trouble> {
        refused_for(self.submodules_there()).or_else(|| self.staged_refused())
    }

    fn staged_refused(&self) -> Option<Trouble> {
        match self.staged_there() {
            Ok(files) if files.is_empty() => None,
            Ok(files) => Some(said::commit_or_stash(&files)),
            Err(why) => Some(why),
        }
    }

    /// Those of `files` whose contents are, byte for byte, what one of the commits has there;
    /// not those that can't be read from the viewed folder.
    fn unchanged(&self, files: &[&String]) -> HashSet<String> {
        let mut same = HashSet::new();
        let Ok(prefix) = repo::prefix() else {
            return same;
        };
        let here: HashMap<&str, &str> = files
            .iter()
            .filter(|f| !self.passing.contains(**f))
            .filter_map(|f| Some((f.as_str(), crate::below(f, &prefix)?)))
            .collect();
        if here.is_empty() {
            return same;
        }
        for listing in &self.listings {
            let mut args: Vec<&str> = Vec::new();
            for arg in listing {
                match arg.as_str() {
                    "--name-only" => args.extend(["--raw", "--no-abbrev"]),
                    arg => args.push(arg),
                }
            }
            args.extend(here.values());
            for (path, contents) in all_of(&args).map(|r| contents_in(&r)).unwrap_or_default() {
                if same.contains(&path) {
                    continue;
                }
                let Some(Ok(now)) = here.get(path.as_str()).map(|f| chita_ext_sdk::read_file(f))
                else {
                    continue;
                };
                if chita_ext_sdk::run_tool_bytes("git", &["show", &contents])
                    .is_ok_and(|out| out.succeeded() && !out.truncated && out.bytes == now)
                {
                    same.insert(path);
                }
            }
        }
        same
    }
}

/// Whether only some folders are checked out: git then writes over any file that isn't its
/// own, untracked or ignored, where it would stop otherwise.
pub fn is_sparse() -> bool {
    setting("core.sparsecheckout") == Some(true)
}

/// Why commits can't be picked or reverted: git takes nothing staged, and past the first of
/// several it would stop halfway at a file with changes.
pub fn pick_refused(commits: &[String], writes: &Writes) -> Option<Trouble> {
    let found = || -> Result<Vec<String>, Trouble> {
        let mut staged = names(&["--cached"])?;
        // Named in the index alone (`git add -N`).
        staged.extend(names(&["--diff-filter=A"])?);
        if !staged.is_empty() || commits.len() < 2 || commit("HEAD").is_none() {
            return Ok(staged);
        }
        let mut changed = names(&["HEAD", "--"])?;
        // A file may have another name here than where the commit was made.
        if !changed.is_empty()
            && let Some(again) = writes.made_again()
        {
            let touched = writes.touched.iter().chain(&again.touched);
            let touched: HashSet<&String> = touched.collect();
            changed.retain(|n| touched.contains(n));
        }
        Ok(changed)
    };
    match found() {
        Ok(files) if files.is_empty() => None,
        Ok(files) => Some(said::commit_or_stash(&files)),
        Err(why) => Some(why),
    }
}

/// Why a command that `writes` can't go on: what isn't git's is in the way; `None` when
/// nothing is.
pub fn refused(writes: Result<Writes, Trouble>) -> Option<Trouble> {
    refused_for(writes.and_then(|w| w.in_the_way()))
}

/// The same, of the files found in the way.
pub fn refused_for(found: Result<Vec<String>, Trouble>) -> Option<Trouble> {
    match found {
        Ok(files) if files.is_empty() => None,
        Ok(files) => Some(said::untracked_in_the_way(&files, "")),
        Err(why) => Some(why),
    }
}

// MARK: Hard resets

/// What isn't on the disk as git has it, or is something else there.
fn missing(than: &[&str]) -> Result<String, Trouble> {
    let args = ["diff", "--raw", "--no-renames", "--diff-filter=DT", "-z"];
    all_of(&[&args[..], than].concat())
}

/// Why some files can't go in a stash: where one that's staged was, there's a folder now with
/// files git ignores, which would go with it.
pub fn staged_replaced_refused(intended: &Intended) -> Option<Trouble> {
    let gone = Writes::changes(&intended.changed, true).paths;
    let found = in_the_way(&gone, true);
    refused_for(found.map(|found| found.into_iter().map(|(name, _)| name).collect()))
}

/// The last commit's files that aren't where it has them, and the folders that are
/// repositories of their own now where it has a file.
fn gone(intended: Option<&Intended>) -> Result<(Vec<String>, Vec<String>), Trouble> {
    // Nor those only staged: the last commit may not have them.
    let staged = match intended {
        Some(intended) => intended.changed.clone(),
        None => missing(&[])?,
    };
    let raw = [missing(&["HEAD", "--"])?, staged].concat();
    let (mut gone, mut repositories) = (Vec::new(), Vec::new());
    let mut fields = raw.split('\0');
    while let (Some(about), Some(path)) = (fields.next(), fields.next()) {
        // ":100644 000000 <before> <after> D". A submodule's folder stays.
        let mut modes = about.trim_start_matches(':').split(' ');
        match (modes.next(), modes.next()) {
            (Some("160000" | "000000"), _) => {}
            (_, Some("160000")) => repositories.push(format!("{path}/")),
            (_, Some("000000")) => gone.push(path.to_owned()),
            _ => {}
        }
    }
    Ok((gone, repositories))
}

/// What git would delete when it puts what isn't committed aside for a while (`--autostash`,
/// a stash of the whole repository): it goes back to the last commit, over whatever is where
/// a file of that commit was, a folder in its place or a file in its folder's. One of the
/// same name goes aside with the rest. With `saved`, the untracked files are put away too,
/// and only those git ignores would go.
fn lost_when_put_aside(saved: bool, intended: Option<&Intended>) -> Result<Vec<String>, Trouble> {
    let (gone, mut found) = gone(intended)?;
    let there: HashSet<String> = gone.iter().map(|n| same(n)).collect();
    for (name, _) in in_the_way(&gone, saved)? {
        if name.ends_with('/') || !there.contains(&same(&name)) {
            found.push(name);
        }
    }
    if saved {
        found.extend(repositories_in_the_way(&gone, "HEAD")?);
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// Why git can't put what isn't committed aside while it rebases or merges.
pub fn aside_refused(intended: Option<&Intended>) -> Option<Trouble> {
    refused_for(lost_when_put_aside(false, intended))
}

/// Why a merge of `name` can't go on: what isn't git's is where it writes, or would go in a
/// hard reset. Git makes one to put what isn't committed aside, with the user's settings, and
/// whenever it stops a merge for a file with changes, before it brings those back.
/// `args`: the merge's.
pub fn merge_refused(args: &[&str], name: &str) -> Option<Trouble> {
    let writes = match Writes::merge(name) {
        Ok(writes) => writes,
        Err(why) => return Some(why),
    };
    let refused = writes.refused();
    if refused.is_some() || writes.unborn {
        return refused;
    }
    // One that goes through takes them along too.
    let along = takes_submodules_along();
    if along && let Some(refused) = left_in_submodules() {
        return Some(refused);
    }
    // Most often there's nothing to lose, and git may stop as it likes.
    let found = aside_refused(None);
    let is_aside = found.is_some();
    let found = found
        .or_else(unseen_refused)
        .or_else(|| along.then(|| submodules_in_the_way(name, true)).flatten())?;
    let aside = !args.contains(&"--no-autostash") && setting("merge.autostash") == Some(true);
    // Not known, it's taken to stop.
    let lost = (aside && is_aside) || merge_stops(args, name, writes, aside).unwrap_or(true);
    lost.then_some(found)
}

/// Whether git would stop a merge of `name` for files with changes, or not tracked, where it
/// writes; what's only changed isn't there with `aside`.
fn merge_stops(args: &[&str], name: &str, writes: Writes, aside: bool) -> Result<bool, Trouble> {
    let writes = writes.every();
    if writes.guessed || !writes.in_the_way()?.is_empty() {
        return Ok(true);
    }
    let (hidden, unread) = unseen()?;
    let mut changed: HashSet<String> = hidden.into_iter().chain(unread).collect();
    if !aside {
        // Anything staged stops one that isn't only a move forward.
        let never = |key: &str| setting(key) == Some(false);
        let forward = !args.contains(&"--no-ff")
            && !never("merge.ff")
            && !never("pull.ff")
            && all_of(&["rev-list", "-n", "1", &format!("{name}..HEAD"), "--"])?
                .trim()
                .is_empty();
        if !forward && !names(&["--cached"])?.is_empty() {
            return Ok(true);
        }
        changed.extend(names(&["HEAD", "--"])?);
    }
    if changed.is_empty() {
        return Ok(false);
    }
    Ok(writes.touched.iter().any(|n| changed.contains(n)))
}

/// Why the whole repository can't go in a stash, its untracked files too.
pub fn whole_stash_refused(intended: &Intended) -> Option<Trouble> {
    refused_for(lost_when_put_aside(true, Some(intended))).or_else(unseen_refused)
}

/// Why the work tree can't be made as `to` has it (a hard reset), once everything git puts in
/// a stash is in one: what no stash takes is in the way.
pub fn hard_reset_refused(to: &str) -> Option<Trouble> {
    let found = Writes::between("HEAD", to).and_then(|writes| {
        let (gone, mut found) = gone(None)?;
        found.extend(writes.submodules_there()?);
        found.extend(repositories_in_the_way(&[writes.paths, gone].concat(), to)?);
        Ok(found)
    });
    refused_for(found).or_else(unseen_refused)
}

/// Why `path` (from the root) can't be written over: it's in a repository of its own, which
/// this one puts in no stash.
pub fn in_another_repository(path: &str) -> Option<Trouble> {
    refused_for(repositories_in_the_way(&[path.to_owned()], "HEAD"))
}

/// Why a hard reset can't go: files git was told not to look at
/// (`update-index --assume-unchanged`) have changed, and it would write over them without a
/// word.
pub fn unseen_refused() -> Option<Trouble> {
    match unseen() {
        Ok((files, unread)) if files.is_empty() && unread.is_empty() => None,
        Ok((files, unread)) if files.is_empty() => Some(Trouble::titled(
            tr("Open the repository\u{2019}s top folder first"),
            format!(
                "{}\n{}",
                tr(
                    "Git was told not to look at these files (`--assume-unchanged`), and from this folder Chita can\u{2019}t tell whether they have changes that would be lost:",
                ),
                said::list(&unread)
            ),
            "",
        )),
        Ok((files, _)) => Some(not_looked_at(&files)),
        Err(why) => Some(why),
    }
}

/// Those files, from the root, wherever they are in the repository, and those outside the
/// viewed folder, which can't be read from there: they may have changed.
fn unseen() -> Result<(Vec<String>, Vec<String>), Trouble> {
    let prefix = repo::prefix()?;
    let listed = git(&["ls-files", "--full-name", "-v", "-z", "--", ":/"])?;
    let listed = if listed.succeeded() && !listed.truncated {
        listed.stdout
    } else {
        // Too long to have whole: a folder after the other, of those in view.
        let folders = each(&all_of(&["ls-tree", "-z", "--name-only", "HEAD"])?);
        let parts = folders
            .iter()
            .map(|f| all_of(&["ls-files", "--full-name", "-v", "-z", "--", f]));
        parts.collect::<Result<Vec<_>, _>>()?.concat()
    };
    let marked: Vec<String> = each(&listed)
        .into_iter()
        // In lower case; "s" is also left out of the work tree, which git respects.
        .filter(|e| e.starts_with(|c: char| c.is_ascii_lowercase() && c != 's'))
        .filter_map(|e| e.get(2..).map(str::to_owned))
        .collect();
    let (mut changed, mut unread) = (Vec::new(), Vec::new());
    for name in marked {
        match crate::below(&name, &prefix).map(str::to_owned) {
            Some(here) if hides_a_change(&here)? => changed.push(name),
            Some(_) => {}
            None => unread.push(name),
        }
    }
    Ok((changed, unread))
}

/// Whether `name` (in the viewed folder), which git doesn't look at, isn't as the index has
/// it. One that isn't there has nothing to lose.
fn hides_a_change(name: &str) -> Result<bool, Trouble> {
    Ok(!as_staged(name) && crate::in_the_way(&[name.to_owned()])?)
}

/// Those of `names` (in the viewed folder) that git was told not to look at
/// (`--assume-unchanged`, `--skip-worktree`) and that have changes.
pub fn hidden(names: &[String]) -> Result<Vec<String>, Trouble> {
    let mut found = Vec::new();
    for entry in each(&listed_in_chunks(&["ls-files", "-v", "-z"], names)?) {
        let mut letters = entry.chars();
        if letters
            .next()
            .is_some_and(|tag| tag == 'S' || tag.is_ascii_lowercase())
            && let Some(name) = entry.get(2..)
            && hides_a_change(name)?
        {
            found.push(name.to_owned());
        }
    }
    Ok(found)
}

/// The files git was told not to look at that have changes, of those `which` picks. Most of
/// them are only left out, with some folders checked out, and aren't on the disk.
pub fn marked_and_changed(
    which: impl FnOnce(&[String]) -> Vec<String>,
) -> Result<Vec<String>, Trouble> {
    let marked: Vec<String> = each(&all_of(&["ls-files", "-v", "-z"])?)
        .iter()
        .filter(|e| e.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase()))
        .filter_map(|e| e.get(2..).map(str::to_owned))
        .collect();
    let mut left = which(&marked);
    if !crate::in_the_way(&left)? {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for name in left.drain(..) {
        if crate::in_the_way(std::slice::from_ref(&name))? && !as_staged(&name) {
            found.push(name);
        }
    }
    Ok(found)
}

/// Why `name` (in the viewed folder) can't be written over once git says it has nothing to
/// put away there: it doesn't look at the file, or knows it by a name in another case.
pub fn unkept(name: &str) -> Option<Trouble> {
    let names = [name.to_owned()];
    let found =
        hidden(&names).and_then(|hidden| {
            if !hidden.is_empty() {
                return Ok(Some(not_looked_at(&hidden)));
            }
            let tracked = !all_of(&["ls-files", "-z", "--", name])?.is_empty();
            Ok((!tracked && crate::in_the_way(&names)?)
                .then(|| said::untracked_in_the_way(&names, "")))
        });
    found.unwrap_or_else(Some)
}

pub fn not_looked_at(files: &[String]) -> Trouble {
    Trouble::titled(
        tr("Your changes would be lost"),
        format!(
            "{}\n{}",
            tr(
                "Git was told not to look at these files (`--assume-unchanged`, `--skip-worktree`), and would write over them. Move them out of the folder first:",
            ),
            said::list(files)
        ),
        "",
    )
}

/// Whether the file `name` has the contents the index has, line endings aside; not when that
/// can't be told.
fn as_staged(name: &str) -> bool {
    let (Ok(now), Ok(staged)) = (
        chita_ext_sdk::read_file(name),
        chita_ext_sdk::run_tool_bytes("git", &["show", &format!(":./{name}")]),
    ) else {
        return false;
    };
    staged.succeeded()
        && !staged.truncated
        && (now == staged.bytes
            || String::from_utf8_lossy(&now)
                .replace("\r\n", "\n")
                .as_bytes()
                == staged.bytes)
}

/// Why the work tree can't go to `to`: with `submodule.recurse` git takes the submodules
/// along, over what isn't committed in them. `hard`: wherever they are.
pub fn submodules_in_the_way(to: &str, hard: bool) -> Option<Trouble> {
    if !takes_submodules_along() {
        return None;
    }
    if let Some(refused) = modules_in_conflict() {
        return Some(refused);
    }
    let mut edited = match git_ok(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--no-renames",
        "--ignore-submodules=none",
        "--untracked-files=no",
    ]) {
        Ok(listed) => crate::status::edited_submodules(&listed),
        Err(why) => return Some(why),
    };
    if !hard && !edited.is_empty() {
        match set_of(&["--cached", to, "--"]) {
            Ok(moved) => edited.retain(|n| moved.contains(n)),
            Err(why) => return Some(why),
        }
    }
    if edited.is_empty() {
        return left_in_submodules()
            .or_else(|| crate::history::in_the_way_of_update(Some(to), &[]));
    }
    Some(said::commit_or_stash(&edited))
}

/// Whether the user has git take the submodules along (`submodule.recurse`).
pub fn takes_submodules_along() -> bool {
    setting("submodule.recurse") == Some(true)
}

/// Why the submodules can't be taken along: one has commits made on no branch, staged or
/// not, which git would leave there.
pub fn left_in_submodules() -> Option<Trouble> {
    commits_left_in_submodules("HEAD")
}

/// The same where the branch goes back to `to`: the commit that recorded theirs goes too.
pub fn left_in_submodules_at(to: &str) -> Option<Trouble> {
    takes_submodules_along()
        .then(|| commits_left_in_submodules(to))
        .flatten()
}

fn commits_left_in_submodules(since: &str) -> Option<Trouble> {
    // No commit yet, and none recorded.
    commit(since)?;
    if let Some(refused) = modules_in_conflict() {
        return Some(refused);
    }
    match crate::history::on_no_branch(Some(since), &[]) {
        Ok(None) => None,
        Ok(Some(name)) => Some(Trouble::titled(
            tr_with("Commits in “{name}” are on no branch", &[("name", &name)]),
            tr(
                "Git takes the submodules along (`submodule.recurse`) and would leave them there. Make a branch in the submodule first.",
            ),
            "",
        )),
        Err(why) => Some(why),
    }
}

/// Git reads `.gitmodules` before it takes the submodules anywhere, an abort included, and
/// can't while it's in conflict.
fn modules_in_conflict() -> Option<Trouble> {
    let unmerged = names(&["--diff-filter=U"]).ok()?;
    unmerged.iter().any(|n| n == ".gitmodules").then(|| {
        Trouble::titled(
            tr("`.gitmodules` is in conflict"),
            tr("Resolve it first: git is set to take the submodules along (`submodule.recurse`), and needs it for that."),
            "",
        )
    })
}

// MARK: What git took out and didn't bring back

/// What isn't committed, kept by a stash commit that no list has, before a command of git's
/// that goes back to the last commit on its way and then brings it all back: where one file
/// can't be written (locked, in a folder of another's) or never comes out clean (line
/// endings, a filter), that stops halfway and leaves the rest nowhere.
pub struct Before {
    /// The stash, and the trees of it, of what's staged and of the commit it was made on.
    stash: Option<(String, Vec<String>)>,
    newest: Option<String>,
    /// Staged as new, and not on the disk: a stash has them as if they were.
    gone: HashSet<String>,
    dropped: HashSet<String>,
}

/// The files whose removal is staged while they're still on the disk (Stop Tracking), from
/// the root: untracked by now, and in no stash.
pub fn dropped() -> HashSet<String> {
    let removed = names(&["--cached", "--diff-filter=D"]).unwrap_or_default();
    if removed.is_empty() {
        return HashSet::new();
    }
    let Ok(prefix) = repo::prefix() else {
        return removed.into_iter().collect();
    };
    // Those outside the viewed folder, or that can't be told, are taken to be there.
    removed
        .into_iter()
        .filter(|name| {
            crate::below(name, &prefix)
                .is_none_or(|here| crate::in_the_way(&[here.to_owned()]).unwrap_or(true))
        })
        .collect()
}

/// The trees of `stash`, of what it has staged and of the commit it was made on.
fn trees(stash: &str) -> Option<Vec<String>> {
    let of = ["", "^2", "^1"].map(|part| format!("{stash}{part}^{{tree}}"));
    let listed = git_ok(&["rev-parse", &of[0], &of[1], &of[2], &format!("{stash}^1")]).ok()?;
    Some(listed.lines().map(str::to_owned).collect())
}

/// The tracked files that aren't on the disk, of a stash with `trees`: asked about only when
/// something is staged, others being in the stash as deleted.
fn off_disk(trees: &[String]) -> Result<HashSet<String>, Trouble> {
    if trees.get(1) == trees.get(2) {
        return Ok(HashSet::new());
    }
    set_of(&["--diff-filter=D"])
}

impl Before {
    pub fn now() -> Before {
        let made = git_ok(&["stash", "create"]).unwrap_or_default();
        let made = Some(made.trim().to_owned()).filter(|s| !s.is_empty());
        let stash = made.map(|made| {
            let trees = trees(&made).unwrap_or_default();
            (made, trees)
        });
        let (mut newest, mut gone) = (None, HashSet::new());
        let mut dropped = HashSet::new();
        if let Some((_, trees)) = &stash {
            newest = commit("refs/stash");
            gone = off_disk(trees).unwrap_or_default();
            if trees.get(1) != trees.get(2) {
                dropped = self::dropped();
            }
        }
        Before {
            stash,
            newest,
            gone,
            dropped,
        }
    }

    /// Whether there's anything kept.
    pub fn holds(&self) -> bool {
        self.stash.is_some()
    }

    /// After a command that failed with nothing in progress: everything is as it was, or
    /// it's in a stash of the list and this is what to tell the user.
    pub fn back(self) -> Option<String> {
        let (stash, trees) = self.stash.as_ref()?;
        // Conflicts are what it was to leave.
        if crate::unmerged() || crate::in_progress().is_some_and(|w| w != InProgress::Bisect) {
            return None;
        }
        if commit("MERGE_AUTOSTASH").is_some() {
            // In the list then.
            let _ = git(&["merge", "--quit"]);
        }
        let listed = commit("refs/stash").filter(|now| Some(now) != self.newest.as_ref());
        if listed.is_none() && self.untouched(trees) {
            return None;
        }
        back_with(stash, listed.as_deref(), &self.gone, &self.dropped)
    }

    /// Whether what's staged and what's changed is all as it was, with `before` the trees:
    /// most often, git stopped before it did anything.
    fn untouched(&self, before: &[String]) -> bool {
        let now = git_ok(&["stash", "create"]).unwrap_or_default();
        let now = now.trim();
        !now.is_empty()
            && !before.is_empty()
            && trees(now).is_some_and(|now| now == before)
            && off_disk(before).is_ok_and(|gone| gone == self.gone)
    }
}

/// Puts what `stash` holds back where a command of git's took it out; `listed`, the stash
/// git left in the list for it, goes once all is back. Else it stays there, or `stash` goes
/// there, and this is what to tell the user. `dropped`: as [`dropped`] had them before.
pub fn back_from(stash: &str, listed: Option<&str>, dropped: &HashSet<String>) -> Option<String> {
    back_with(stash, listed, &HashSet::new(), dropped)
}

/// [`back_from`]; `gone`: what wasn't on the disk before either.
fn back_with(
    stash: &str,
    listed: Option<&str>,
    gone: &HashSet<String>,
    dropped: &HashSet<String>,
) -> Option<String> {
    if put_back(stash, gone, dropped).unwrap_or(false) {
        if let Some(listed) = listed
            && commit("refs/stash").as_deref() == Some(listed)
            && commit(&format!("{listed}^{{tree}}")) == commit(&format!("{stash}^{{tree}}"))
        {
            let _ = git(&["stash", "drop", "-q", "stash@{0}"]);
        }
        return None;
    }
    Some(match listed {
        Some(_) => tr(
            "What you hadn\u{2019}t committed is in a stash. Take it back from **Stashes**, in **Changes**.",
        ),
        None => self::listed(stash),
    })
}

/// Puts `stash`, which no list has, in the list of stashes, and says where it is.
pub fn listed(stash: &str) -> String {
    let message = "--message=Changes git took out";
    if git_ok(&["stash", "store", "-q", message, stash]).is_err() {
        return tr_with(
            "What you hadn\u{2019}t committed is in the commit {commit}: make a branch of it to keep it.",
            &[("commit", stash)],
        );
    }
    tr(
        "What you hadn\u{2019}t committed is in a stash. Take it back from **Stashes**, in **Changes**.",
    )
}

/// Whether what `stash` holds is all where it was, the files git took out written again.
/// Nothing is written over: where a file is neither as it was nor as the last commit has it,
/// or is outside the viewed folder, it's false.
fn put_back(
    stash: &str,
    never: &HashSet<String>,
    dropped: &HashSet<String>,
) -> Result<bool, Trouble> {
    let (base, index) = (format!("{stash}^1"), format!("{stash}^2"));
    // The command may have done what it was for, then failed: nothing is brought to another
    // commit, but all may be where it was.
    let moved = commit("HEAD") != commit(&base);
    let prefix = repo::prefix()?;
    let held = (
        set_of(&[&base, stash, "--"])?,
        set_of(&[&base, &index, "--"])?,
    );
    let new = set_of(&["--diff-filter=A", &base, stash, "--"])?;
    let untracked = format!("{stash}^3");
    let mut kept = HashSet::new();
    if commit(&untracked).is_some() {
        let args = [
            "ls-tree",
            "-r",
            "--full-tree",
            "--name-only",
            "-z",
            &untracked,
        ];
        kept.extend(each(&all_of(&args)?));
    }
    // Those no longer tracked are in the stash as they were, or with the untracked files, or
    // nowhere.
    let deleted = match dropped.is_empty() {
        true => HashSet::new(),
        false => set_of(&["--diff-filter=D", &base, stash, "--"])?,
    };
    let no_more: Vec<String> = dropped
        .iter()
        .filter(|n| deleted.contains(*n) && kept.contains(*n))
        .cloned()
        .collect();
    let Some(no_more) = in_folder(&no_more.join("\0"), &prefix) else {
        return Ok(false);
    };
    // As git would keep it now: filters and line endings make no difference then.
    let missing = || -> Result<(Vec<String>, Vec<String>, String), Trouble> {
        let now = git_ok(&["stash", "create"])?.trim().to_owned();
        let (now, now_index) = if now.is_empty() {
            ("HEAD".to_owned(), "HEAD".to_owned())
        } else {
            (now.clone(), format!("{now}^2"))
        };
        let mut files = names(&[&now, stash, "--"])?;
        files.retain(|n| held.0.contains(n) && !(dropped.contains(n) && deleted.contains(n)));
        if !no_more.is_empty() {
            let paths = no_more.iter().map(String::as_str);
            let from = [now.as_str(), &untracked, "--"].into_iter();
            files.extend(names(&from.chain(paths).collect::<Vec<_>>())?);
        }
        // One that's new, staged still and not on the disk any more: git takes it for there.
        let off = names(&["--diff-filter=D"])?;
        files.extend(
            off.into_iter()
                .filter(|n| new.contains(n) && !never.contains(n)),
        );
        files.sort();
        files.dedup();
        let mut staged = names(&[&now_index, &index, "--"])?;
        // A stash of some files stages them on its way.
        staged.retain(|n| held.0.contains(n) || held.1.contains(n) || kept.contains(n));
        Ok((files, staged, now))
    };
    let (files, staged, now) = missing()?;
    let kept: Vec<String> = kept.iter().cloned().collect();
    let Some(kept) = in_folder(&kept.join("\0"), &prefix) else {
        return Ok(false);
    };
    // Those not on the disk: staged on the way, they may be in the index alone.
    let off_disk = || -> Result<Vec<String>, Trouble> {
        let listed = |what: &[&str]| -> Result<HashSet<String>, Trouble> {
            let listed = listed_in_chunks(&[&["ls-files"], what, &["-z"]].concat(), &kept)?;
            Ok(each(&listed).into_iter().collect())
        };
        let (there, deleted) = (listed(&["--others", "--cached"])?, listed(&["--deleted"])?);
        let gone = kept.iter().cloned();
        Ok(gone
            .filter(|n| !there.contains(n) || deleted.contains(n))
            .collect())
    };
    let gone = off_disk()?;
    if files.is_empty() && staged.is_empty() && gone.is_empty() {
        return Ok(true);
    }
    if moved {
        return Ok(false);
    }
    let mut edited = set_of(&[&base, &now, "--"])?;
    for off in names(&["--diff-filter=D"])? {
        edited.remove(&off);
    }
    if files.iter().any(|n| edited.contains(n)) {
        return Ok(false);
    }
    // New files left the disk: nothing is to be in their place.
    let made: Vec<String> = files.iter().filter(|n| new.contains(*n)).cloned().collect();
    let here = |names: &[String]| in_folder(&names.join("\0"), &prefix);
    let (Some(files), Some(staged), Some(made)) = (here(&files), here(&staged), here(&made)) else {
        return Ok(false);
    };
    if crate::in_the_way(&[&made[..], &gone[..]].concat())? {
        return Ok(false);
    }
    let restore = |from: &str, to: &str, names: &[String]| {
        in_chunks(&["restore", &format!("--source={from}"), to], names)
    };
    let (untracked_then, files): (Vec<String>, Vec<String>) =
        files.into_iter().partition(|n| no_more.contains(n));
    // A file whose removal is staged, on the disk again as the last commit has it: neither the
    // index nor the stash has it.
    let removed = set_of(&["--relative", "--diff-filter=D", &base, stash, "--"])?;
    let (removed, files): (Vec<String>, Vec<String>) =
        files.into_iter().partition(|n| removed.contains(n));
    let indexed = listed_in_chunks(&["ls-files", "-z", "--cached"], &removed)?;
    let indexed: HashSet<&str> = indexed.split('\0').collect();
    let (tracked, untracked_again): (Vec<String>, Vec<String>) = removed
        .into_iter()
        .partition(|n| indexed.contains(n.as_str()));
    restore(stash, "--worktree", &[files, tracked].concat())?;
    in_chunks(&["clean", "-f", "-q"], &untracked_again)?;
    restore(&index, "--staged", &staged)?;
    restore(&untracked, "--worktree", &[gone, untracked_then].concat())?;
    let (files, staged, _) = missing()?;
    Ok(files.is_empty() && staged.is_empty() && off_disk()?.is_empty())
}

/// Ends a rebase that stopped before it began, where git couldn't take out what isn't
/// committed: it leaves only what it had put aside, and neither goes on nor aborts. `None`
/// when that's not what's in progress; else what to tell the user, if anything.
pub fn end_unstarted_rebase(dropped: &HashSet<String>) -> Option<Option<String>> {
    let tree = Tree::now().ok()?;
    tree.put_aside()?;
    let began = ["rebase-merge/orig-head", "rebase-apply/orig-head"];
    if began.iter().any(|name| tree.commit(name).is_some()) {
        return None;
    }
    let before = commit("refs/stash");
    if !git(&["rebase", "--quit"]).is_ok_and(|out| out.succeeded()) {
        return None;
    }
    let listed = commit("refs/stash").filter(|now| Some(now) != before.as_ref());
    Some(listed.and_then(|stash| back_from(&stash, Some(&stash), dropped)))
}

// MARK: Files only meant to be added

/// Files the index only names (`git add -N`): git can neither stash nor reset anything with
/// one there. Taken out of it, untracked meanwhile, and named again when this goes.
pub struct Intended {
    names: Vec<String>,
    /// What isn't on the disk as the index has it, or is something else there, with them
    /// (`git diff --raw -z`).
    changed: String,
}

impl Intended {
    pub fn aside() -> Result<Intended, Trouble> {
        // Those in the viewed folder; for others, git says what stops it.
        let changed = all_of(&["diff", "--raw", "--no-renames", "--diff-filter=ADT", "-z"])?;
        let new = Writes::changes(&changed, false);
        let gone: HashSet<String> = Writes::changes(&changed, true).paths.into_iter().collect();
        let mut names: Vec<String> = new.paths;
        names.retain(|n| !gone.contains(n));
        if !names.is_empty() {
            let prefix = repo::prefix()?;
            let here = names.iter().filter_map(|n| crate::below(n, &prefix));
            names = here.map(str::to_owned).collect();
            in_chunks(&["rm", "--cached", "-q", "-f"], &names)?;
        }
        Ok(Intended { names, changed })
    }

    /// Left untracked: what stopped goes on with no such file only.
    pub fn leave(&mut self) {
        self.names.clear();
    }
}

impl Drop for Intended {
    fn drop(&mut self) {
        // Those still there.
        if let Ok(left) = listed_in_chunks(&["ls-files", "-z", "--others"], &self.names) {
            let _ = in_chunks(&["add", "-f", "-N", "-v"], &each(&left));
        }
    }
}

// MARK: What's staged

/// Where the viewed folder's work tree is: the repository's own, or one of its others
/// (`git worktree`), which keeps its operations apart.
pub struct Tree {
    /// Where its own files are in the repository's, for git to find them by name: nothing,
    /// for the main one.
    own: String,
    /// The setting that remembers what was staged there.
    aside: String,
}

impl Tree {
    pub fn now() -> Result<Tree, Trouble> {
        // Each has its own index, and they share the settings.
        let files = git_ok(&["rev-parse", "--git-path", "index", "--git-path", "config"])?;
        let folder = |line: Option<&str>| Some(line?.rsplit_once('/')?.0.to_owned());
        let mut files = files.lines();
        let (own, shared) = (folder(files.next()), folder(files.next()));
        let name = own
            .as_ref()
            .filter(|_| own != shared)
            .and_then(|own| own.rsplit('/').next());
        Ok(Tree {
            own: name.map_or_else(String::new, |n| format!("worktrees/{n}/")),
            aside: format!(
                "chita.{}.stagedAside",
                name.map_or_else(|| "main".to_owned(), |n| format!("worktree-{n}"))
            ),
        })
    }

    pub fn own(&self) -> &str {
        &self.own
    }

    /// The commit that the file `name` of this work tree's own holds (`sequencer/head`).
    pub fn commit(&self, name: &str) -> Option<String> {
        commit(&format!("{}{name}", self.own))
    }

    /// What git put aside for the rebase that stopped: no two have the same.
    pub fn put_aside(&self) -> Option<String> {
        self.commit("rebase-merge/autostash")
            .or_else(|| self.commit("rebase-apply/autostash"))
    }
}

/// Whether what was staged is put aside until what stopped here is over ([`Staged`]).
pub fn staged_aside() -> bool {
    crate::in_progress().is_some()
        && Tree::now().is_ok_and(|tree| git_ok(&["config", "--get", &tree.aside]).is_ok())
}

/// What's staged, kept by a stash commit (made with `stash create`, which touches nothing)
/// while git puts it aside or moves the branch.
pub struct Staged {
    /// None when all that's staged is submodules' commits, which git puts in no stash.
    stash: Option<String>,
    /// From the root.
    listed: Vec<String>,
    /// Those that aren't on the disk: the stash has them as if they were.
    off: HashSet<String>,
}

impl Staged {
    /// What's staged now; `None` with nothing staged. An error when it couldn't be put back
    /// as it is: staged outside the viewed folder, and changed again since.
    pub fn now() -> Result<Option<Staged>, Trouble> {
        let listed = names(&["--cached"])?;
        if listed.is_empty() {
            return Ok(None);
        }
        if in_folder(&listed.join("\0"), &repo::prefix()?).is_none() {
            let edited = set_of(&[])?;
            if listed.iter().any(|n| edited.contains(n)) {
                return Err(staged_outside());
            }
        }
        let stash = git_ok(&["stash", "create"])?.trim().to_owned();
        Ok(Some(Staged {
            stash: (!stash.is_empty()).then_some(stash),
            listed,
            off: set_of(&["--diff-filter=D"])?,
        }))
    }

    /// The submodules staged, when nothing else is: git puts those aside for no rebase, and
    /// stops halfway.
    pub fn only_submodules(&self) -> Option<&[String]> {
        self.stash.is_none().then_some(&self.listed)
    }

    /// What was staged as `stash` (a stash commit) has it.
    pub fn of(stash: String) -> Option<Staged> {
        let (base, index) = (format!("{stash}^1"), format!("{stash}^2"));
        let listed = names(&[&base, &index]).ok()?;
        (!listed.is_empty()).then_some(Staged {
            stash: Some(stash),
            listed,
            off: HashSet::new(),
        })
    }

    /// The same without `names` (from the root).
    pub fn except(mut self, names: &HashSet<String>) -> Staged {
        self.listed.retain(|n| !names.contains(n));
        self
    }

    /// Stages it again, but for the files that changed where the branch went; what to tell
    /// the user when not everything is. What had been edited after it was staged is nowhere
    /// else then: its stash is kept, as it is whenever git stops.
    pub fn back(self) -> Option<String> {
        self.staged_again()
            .unwrap_or_else(|why| Some(format!("{}\n\n{why}", self.stashed())))
    }

    /// What to tell the user once nothing of it is staged any more, as asked: what had been
    /// edited since it was staged is kept in a stash.
    pub fn unstaged(self) -> Option<String> {
        let edited = self.edited_since(&self.listed);
        edited.unwrap_or(true).then(|| self.stashed())
    }

    /// Whether one of `names` was edited after it was staged.
    fn edited_since(&self, names: &[String]) -> Result<bool, Trouble> {
        let Some(stash) = &self.stash else {
            return Ok(false);
        };
        let later = set_of(&[&format!("{stash}^2"), stash, "--"])?;
        Ok(names
            .iter()
            .any(|n| later.contains(n) || self.off.contains(n)))
    }

    /// Keeps its stash in the list, and says so.
    fn stashed(&self) -> String {
        let Some(stash) = &self.stash else {
            return not_staged_any_more();
        };
        match git_ok(&["stash", "store", "-q", "--message=What was staged", stash]) {
            Ok(_) => tr(
                "Some files aren\u{2019}t staged any more. As they were staged, they\u{2019}re kept in a stash.",
            ),
            Err(_) => tr_with(
                "Some files aren\u{2019}t staged any more. As they were staged, they\u{2019}re in the commit {commit}: make a branch of it to keep them.",
                &[("commit", stash)],
            ),
        }
    }

    fn staged_again(&self) -> Result<Option<String>, Trouble> {
        let prefix = repo::prefix()?;
        let here = |names: &[String]| -> (Vec<String>, bool) {
            let here: Vec<String> = names
                .iter()
                .filter_map(|n| crate::below(n, &prefix).map(str::to_owned))
                .collect();
            let all = here.len() == names.len();
            (here, all)
        };
        let Some(stash) = &self.stash else {
            let (names, all) = here(&self.listed);
            in_chunks(&["add"], &names)?;
            return Ok((!all).then(not_staged_any_more));
        };
        let (base, index) = (format!("{stash}^1"), format!("{stash}^2"));
        let moved = set_of(&[&base, "HEAD", "--"])?;
        let (mut left, mut fits): (Vec<String>, Vec<String>) =
            self.listed.iter().cloned().partition(|n| moved.contains(n));
        // Not those that are as they were: git stops at a name neither side has.
        let differ = set_of(&["--cached", &index, "--"])?;
        fits.retain(|n| differ.contains(n));
        let (names, _) = here(&fits);
        in_chunks(
            &["restore", &format!("--source={index}"), "--staged"],
            &names,
        )?;
        // Nor are those outside the viewed folder staged from here.
        fits.retain(|n| crate::below(n, &prefix).is_none());
        left.extend(fits);
        if left.is_empty() {
            return Ok(None);
        }
        Ok(Some(if self.edited_since(&left)? {
            self.stashed()
        } else {
            not_staged_any_more()
        }))
    }

    /// Remembered until the rebase that stopped, started at the commit `from`, ends;
    /// nothing, when nothing was staged.
    pub fn until_it_ends(staged: Option<&Staged>, from: &str) {
        let tree = Tree::now();
        let Some((staged, stash)) = staged.and_then(|s| Some((s, s.stash.as_deref()?))) else {
            if let Ok(tree) = tree {
                Staged::forget(&tree);
            }
            return;
        };
        let kept = tree.ok().is_some_and(|tree| {
            tree.put_aside().is_some_and(|aside| {
                let all = format!("{stash} {from} {aside}");
                git_ok(&["config", "--local", &tree.aside, &all]).is_ok()
            })
        });
        if !kept {
            let _ = staged.stashed();
        }
    }

    /// What was remembered in `tree` for the rebase that stopped there, started at the commit
    /// `from`; not what another left behind, ended in Terminal.
    pub fn remembered(tree: &Tree, from: &str) -> Option<Staged> {
        let set = git_ok(&["config", "--local", "--get", &tree.aside]).ok()?;
        let mut parts = set.trim().split(' ');
        let (stash, at, aside) = (parts.next()?, parts.next()?, parts.next()?);
        (at == from && tree.put_aside().as_deref() == Some(aside))
            // The other is git's own, of the same moment: it keeps that one for the rebase,
            // and may have deleted this one, which nothing refers to.
            .then(|| still_there(stash).or_else(|| still_there(aside)))
            .flatten()
            .and_then(Staged::of)
    }

    /// Forgets what was remembered in `tree`: the rebase ended.
    pub fn forget(tree: &Tree) {
        let _ = git(&["config", "--local", "--unset", &tree.aside]);
    }
}

pub fn staged_outside() -> Trouble {
    tr("Something staged is outside this folder. Open the repository\u{2019}s top folder to do this.")
        .into()
}

pub fn not_staged_any_more() -> String {
    tr("What was staged isn\u{2019}t staged any more: the changes themselves are all still there.")
}

#[cfg(test)]
mod tests {
    use super::{contents_in, where_written};

    #[test]
    fn contents_are_read_with_their_paths() {
        let zeros = "0".repeat(40);
        let raw = format!(
            ":100644 100755 aa bb M\0a b\0\0\n:000000 100644 {zeros} cc A\0n\0:160000 120000 dd ee T\0s\0"
        );
        let of = |p: &str, c: &str| (p.to_owned(), c.to_owned());
        assert_eq!(
            contents_in(&raw),
            [of("a b", "aa"), of("a b", "bb"), of("n", "cc")]
        );
    }

    #[test]
    fn files_folders_and_names_in_another_case_are_in_the_way() {
        let of = |entries: &[&str], written: &[&str]| {
            let own = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
            where_written(&own(entries), &own(written))
        };
        assert_eq!(of(&["a", "b"], &["a"]), (vec!["a".into()], vec![]));
        assert_eq!(
            of(&["Read.ME"], &["read.me"]),
            (vec!["Read.ME".into()], vec![])
        );
        // A file where a folder goes, and a folder where a file goes.
        assert_eq!(of(&["d"], &["d/x/y"]), (vec!["d".into()], vec![]));
        assert_eq!(of(&["d/x"], &["d"]), (vec!["d/x".into()], vec![]));
        assert_eq!(of(&["d/"], &["d"]), (vec!["d/".into()], vec![]));
        // An ignored folder may hold it, or not.
        assert_eq!(of(&["d/"], &["d/x"]), (vec![], vec!["d/".into()]));
        assert_eq!(of(&["dd/"], &["d/x"]), (vec![], vec![]));
    }
}

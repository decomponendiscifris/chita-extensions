//! Git LFS: the large files a repository keeps on its server, which the work tree holds as
//! small pointer files until they're downloaded. What the repository's `.gitattributes`
//! say, what `git lfs ls-files --json` lists, and how a kind of file is kept with it. Pure:
//! no git here.

use chita_ext_sdk::{Action, Context, tr, tr_with};
use serde::Deserialize;

/// Whether `.gitattributes` text has Git LFS keep some files (`filter=lfs`).
pub fn uses_lfs(attributes: &str) -> bool {
    attributes
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .any(|line| line.split_whitespace().skip(1).any(|a| a == "filter=lfs"))
}

/// A file Git LFS keeps, by its path from the repository's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeFile {
    pub name: String,
    pub size: u64,
    /// The work tree holds the file itself, not its pointer.
    pub present: bool,
}

/// `git lfs ls-files --json`: `{"files": [...]}`, or `null` for none.
pub fn parse(json: &str) -> Option<Vec<LargeFile>> {
    #[derive(Deserialize)]
    struct Listed {
        files: Option<Vec<File>>,
    }
    #[derive(Deserialize)]
    struct File {
        name: String,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        checkout: bool,
    }
    let listed: Listed = serde_json::from_str(json).ok()?;
    Some(
        listed
            .files
            .unwrap_or_default()
            .into_iter()
            .map(|f| LargeFile {
                name: f.name,
                size: f.size,
                present: f.checkout,
            })
            .collect(),
    )
}

/// A file locked on the server, so only its owner pushes changes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    /// Its path from the repository's root.
    pub path: String,
    pub owner: String,
    /// When, as the server says it (`2026-12-13T10:00:00Z`).
    pub locked_at: String,
    /// The user's own, when the server could tell (`--verify`).
    pub ours: Option<bool>,
}

/// `git lfs locks --json`: a list, or with `--verify` `{"ours": [...], "theirs": [...]}`.
pub fn parse_locks(json: &str) -> Option<Vec<Lock>> {
    #[derive(Deserialize)]
    struct Owner {
        #[serde(default)]
        name: String,
    }
    #[derive(Deserialize)]
    struct Listed {
        path: String,
        owner: Option<Owner>,
        #[serde(default)]
        locked_at: String,
    }
    #[derive(Deserialize)]
    struct Verified {
        #[serde(default)]
        ours: Vec<Listed>,
        #[serde(default)]
        theirs: Vec<Listed>,
    }
    let lock = |l: Listed, ours: Option<bool>| Lock {
        path: l.path,
        owner: l.owner.map(|o| o.name).unwrap_or_default(),
        locked_at: l.locked_at,
        ours,
    };
    if let Ok(verified) = serde_json::from_str::<Verified>(json) {
        let mut locks: Vec<Lock> = verified
            .ours
            .into_iter()
            .map(|l| lock(l, Some(true)))
            .collect();
        locks.extend(verified.theirs.into_iter().map(|l| lock(l, Some(false))));
        locks.sort_by(|a, b| a.path.cmp(&b.path));
        return Some(locks);
    }
    let listed: Vec<Listed> = serde_json::from_str(json).ok()?;
    Some(listed.into_iter().map(|l| lock(l, None)).collect())
}

/// The Locked Files screen: who holds which file; the user's own (or any, when the server
/// can't tell whose) can be unlocked. `root` is the repository's root.
pub fn locks_screen(locks: &[Lock], root: &str) -> chita_ext_sdk::Screen {
    use chita_ext_sdk::{Screen, ScreenRow, Section};
    let root = root.trim_end_matches('/');
    let mut section = Section::new("locks", tr("Locked Files"));
    for lock in locks {
        let date = lock.locked_at.split('T').next().unwrap_or_default();
        let mut subtitle = match lock.ours {
            Some(true) => tr("Locked by you"),
            _ if lock.owner.is_empty() => tr("Locked"),
            _ => tr_with("Locked by {name}", &[("name", &lock.owner)]),
        };
        if !date.is_empty() {
            subtitle.push_str(&format!(" \u{00B7} {date}"));
        }
        let mut row = ScreenRow::new(format!("{root}/{}", lock.path), lock.path.clone())
            .subtitle(subtitle)
            .symbol(
                "lock.fill",
                if lock.ours == Some(true) {
                    "accent"
                } else {
                    "orange"
                },
            );
        if lock.ours != Some(false) {
            row = row.action(Action::new("lfs-unlock", tr("Unlock")).symbol("lock.open"));
        }
        section = section.row(row);
    }
    Screen::new()
        .multiple()
        .empty(tr("No file is locked."))
        .section(section)
}

/// What git said when there's no Git LFS to run.
pub fn missing(stderr: &str) -> bool {
    stderr.contains("'lfs' is not a git command")
}

/// The repository and Git LFS.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum State {
    /// The repository keeps no files with it.
    #[default]
    NotUsed,
    /// It does, and Git LFS isn't installed: its files are pointers.
    Missing,
    /// Installed, but git doesn't run it (`git lfs install` never ran): downloaded files
    /// stay pointers in the work tree.
    NotSetUp,
    /// The files it keeps whose pointers are in the work tree, by their names from the
    /// repository's root, in order.
    Pointers(Vec<String>),
    /// Not found out yet: that takes long, and the header doesn't wait for it.
    Later,
    /// It couldn't be told (Git LFS failed, or said more than Chita keeps): there may be
    /// some to download.
    Unsure,
}

/// A pointer is shorter than this, as Git LFS reads them.
pub const POINTER_MOST: u64 = 1024;

/// The size of the file a pointer stands for; `None` when `bytes` (a file's start) aren't
/// one.
pub fn pointer_size(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?;
    text.strip_prefix("version https://git-lfs.github.com/spec/")?;
    text.lines()
        .find_map(|l| l.strip_prefix("size "))?
        .trim()
        .parse()
        .ok()
}

/// What `git lfs ls-files --json` said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    /// Git LFS isn't installed.
    Missing,
    /// It failed another way, or said what doesn't read (cut short): nothing is known.
    Failed,
    /// Every file it keeps.
    Files(Vec<LargeFile>),
}

impl Listed {
    /// From what git gave (`Err`: what it said when it failed).
    pub fn read(listed: Result<&str, &str>) -> Listed {
        match listed {
            Err(said) if missing(said) => Listed::Missing,
            Err(_) => Listed::Failed,
            Ok(json) => parse(json).map_or(Listed::Failed, Listed::Files),
        }
    }
}

impl State {
    /// Whether the file at `name` (from the repository's root) is a pointer still.
    pub fn is_pointer(&self, name: &str) -> bool {
        matches!(self, State::Pointers(files)
            if files.binary_search_by(|f| f.as_str().cmp(name)).is_ok())
    }

    /// The header with what's left to download, or what's missing to do it.
    pub fn header(&self, mut context: Context) -> Context {
        let (part, action) = match self {
            State::NotUsed => return context,
            State::Pointers(files) if files.is_empty() => return context,
            State::Later => return context.later(),
            // Not "clean": they can be downloaded, however many they are.
            State::Unsure => {
                context
                    .actions
                    .push(Action::new("lfs-pull", tr("Download")).symbol("arrow.down.circle"));
                return context;
            }
            State::Pointers(files) => {
                let count = files.len();
                let part = if count == 1 {
                    tr("1 large file not downloaded")
                } else {
                    tr_with(
                        "{count} large files not downloaded",
                        &[("count", &count.to_string())],
                    )
                };
                let action = Action::new("lfs-pull", tr("Download"))
                    .symbol("arrow.down.circle")
                    .badge(count.to_string());
                (part, action)
            }
            State::Missing => (
                tr("Git LFS isn\u{2019}t installed"),
                Action::new("lfs-help", tr("Large Files\u{2026}")).symbol("arrow.down.circle"),
            ),
            State::NotSetUp => (
                tr("Git LFS isn\u{2019}t set up"),
                Action::new("lfs-help", tr("Large Files\u{2026}")).symbol("arrow.down.circle"),
            ),
        };
        context.subtitle = if context.subtitle.is_empty() {
            part
        } else {
            format!("{} \u{00B7} {part}", context.subtitle)
        };
        context.actions.push(action);
        context
    }

    /// What Large Files… says: how to install or set up Git LFS.
    pub fn help(&self) -> String {
        match self {
            State::Missing => tr(
                "This repository keeps its large files with Git LFS, which isn\u{2019}t installed. Install it in Terminal with `brew install git-lfs`, then run `git lfs install` once.",
            ),
            State::NotSetUp => tr(
                "Git LFS is installed, but git doesn\u{2019}t use it yet: run `git lfs install` once in Terminal, then download the large files.",
            ),
            _ => tr("Every large file of this repository is downloaded."),
        }
    }
}

/// `--include=` for these paths (from the repository's root), or the first Git LFS would
/// read as more than its own name (its patterns are separated by commas, with wildcards).
pub fn include(names: &[String]) -> Result<String, String> {
    if let Some(odd) = names
        .iter()
        .find(|n| n.is_empty() || n.contains([',', '*', '?', '[', ']', '{', '}', '\\', '!']))
    {
        return Err(odd.clone());
    }
    Ok(format!("--include={}", names.join(",")))
}

/// The kind of file to keep with Git LFS, from a name: its extension, when it's a plain one.
pub fn kind(name: &str) -> Option<String> {
    let file = name.rsplit('/').next()?;
    let (stem, extension) = file.rsplit_once('.')?;
    let plain = !stem.is_empty()
        && !extension.is_empty()
        && extension.len() <= 16
        && extension
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    plain.then(|| extension.to_owned())
}

/// `.gitattributes` with Git LFS keeping `*.{kind}` as `git lfs track` writes it, or `None`
/// when it already does. What it held stays byte for byte, whatever it's written in: the
/// line is added after it.
pub fn keep(attributes: &[u8], kind: &str) -> Option<Vec<u8>> {
    let pattern = format!("*.{kind}");
    let kept = String::from_utf8_lossy(attributes).lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some(pattern.as_str()) && words.any(|w| w == "filter=lfs")
    });
    if kept {
        return None;
    }
    let mut text = attributes.to_owned();
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend(format!("{pattern} filter=lfs diff=lfs merge=lfs -text\n").into_bytes());
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_that_use_it() {
        assert!(uses_lfs("*.psd filter=lfs diff=lfs merge=lfs -text\n"));
        assert!(uses_lfs("*.txt text\n  assets/** filter=lfs\n"));
        assert!(!uses_lfs("# *.psd filter=lfs\n*.txt text eol=lf\n"));
        assert!(!uses_lfs("filter=lfs\n"));
        assert!(!uses_lfs(""));
    }

    #[test]
    fn a_pointer_says_its_file_s_size() {
        let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:ab\nsize 5000\n";
        assert_eq!(pointer_size(pointer.as_bytes()), Some(5000));
        assert_eq!(pointer_size(b"size 5000\n"), None);
        assert_eq!(pointer_size(&[0xff, 0x00]), None);
        assert_eq!(pointer_size(b""), None);
    }

    #[test]
    fn listed_files_and_the_state() {
        let json = r#"{"files":[
            {"name":"big.bin","size":300000,"checkout":true,"downloaded":true},
            {"name":"art/a.psd","size":20,"checkout":false,"downloaded":false},
            {"name":"edited.psd","size":5,"checkout":false,"downloaded":true}]}"#;
        let files = parse(json).unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(
            files[1],
            LargeFile {
                name: "art/a.psd".into(),
                size: 20,
                present: false
            }
        );
        assert_eq!(parse(r#"{"files":null}"#), Some(vec![]));
        assert_eq!(parse("not json"), None);
        assert_eq!(Listed::read(Ok(json)), Listed::Files(files));
        assert_eq!(
            Listed::read(Err("git: 'lfs' is not a git command. See 'git --help'.")),
            Listed::Missing
        );
        // What failed, or was cut, says nothing: not that there are none.
        assert_eq!(Listed::read(Err("fatal: something else")), Listed::Failed);
        assert_eq!(Listed::read(Ok(&json[..json.len() / 2])), Listed::Failed);
        let state = State::Pointers(vec!["art/a.psd".into(), "b.psd".into()]);
        assert!(state.is_pointer("b.psd") && !state.is_pointer("big.bin"));
        let said = |state: State| state.header(Context::active("main").subtitle("clean"));
        let download = |c: &Context| {
            c.actions
                .iter()
                .find(|a| a.id == "lfs-pull")
                .map(|a| a.badge.clone())
        };
        assert_eq!(download(&said(state)).as_deref(), Some("2"));
        assert_eq!(download(&said(State::Pointers(vec![]))), None);
        // Not known: neither a number nor nothing to download.
        assert_eq!(download(&said(State::Unsure)).as_deref(), Some(""));
        let later = said(State::Later);
        assert!(later.later && later.actions.is_empty() && later.subtitle == "clean");
        assert!(!said(State::NotUsed).later);
    }

    #[test]
    fn locks_are_read_with_whose_they_are_and_only_ours_unlock() {
        let verified = r#"{"ours":[{"id":"1","path":"b.psd","owner":{"name":"Ann"},"locked_at":"2026-12-13T10:00:00Z"}],"theirs":[{"id":"2","path":"a.psd","owner":{"name":"Bo"},"locked_at":"2026-12-12T09:00:00Z"}]}"#;
        let locks = parse_locks(verified).unwrap();
        assert_eq!(
            locks
                .iter()
                .map(|l| (l.path.as_str(), l.ours))
                .collect::<Vec<_>>(),
            [("a.psd", Some(false)), ("b.psd", Some(true))]
        );
        let plain = r#"[{"id":"2","path":"a.psd","owner":{"name":"Bo"},"locked_at":"2026-12-12T09:00:00Z"}]"#;
        assert_eq!(parse_locks(plain).unwrap()[0].ours, None);
        assert_eq!(parse_locks("[]").unwrap(), vec![]);
        assert!(parse_locks("not json").is_none());
        let screen = locks_screen(&locks, "/r/");
        let rows = &screen.sections[0].rows;
        assert_eq!(rows[0].id, "/r/a.psd");
        assert_eq!(rows[0].subtitle, "Locked by Bo \u{00B7} 2026-12-12");
        assert!(rows[0].actions.is_empty());
        assert_eq!(rows[1].subtitle, "Locked by you \u{00B7} 2026-12-13");
        assert_eq!(rows[1].actions[0].id, "lfs-unlock");
    }

    #[test]
    fn the_header_says_what_is_left() {
        let base = Context::active("main").subtitle("clean");
        assert_eq!(State::NotUsed.header(base.clone()), base);
        assert_eq!(State::Pointers(vec![]).header(base.clone()), base);
        let two = State::Pointers(vec!["a".into(), "b".into()]);
        let header = two.header(base.clone());
        assert_eq!(
            header.subtitle,
            "clean \u{00B7} 2 large files not downloaded"
        );
        assert_eq!(header.actions.last().unwrap().id, "lfs-pull");
        let missing = State::Missing.header(base);
        assert_eq!(missing.actions.last().unwrap().id, "lfs-help");
        assert!(State::Missing.help().contains("brew install git-lfs"));
    }

    #[test]
    fn included_paths() {
        assert_eq!(
            include(&["art/a b.psd".into(), "c.bin".into()]),
            Ok("--include=art/a b.psd,c.bin".into())
        );
        assert_eq!(include(&["a,b.bin".into()]), Err("a,b.bin".into()));
        assert_eq!(include(&["x*.bin".into()]), Err("x*.bin".into()));
    }

    #[test]
    fn kinds_kept() {
        assert_eq!(kind("art/Logo.PSD"), Some("PSD".into()));
        assert_eq!(kind("archive.tar.gz"), Some("gz".into()));
        assert_eq!(kind(".gitignore"), None);
        assert_eq!(kind("Makefile"), None);
        assert_eq!(kind("odd.p d"), None);
        assert_eq!(
            keep(b"*.txt text", "psd").unwrap(),
            b"*.txt text\n*.psd filter=lfs diff=lfs merge=lfs -text\n"
        );
        assert_eq!(
            keep(b"", "bin").unwrap(),
            b"*.bin filter=lfs diff=lfs merge=lfs -text\n"
        );
        assert_eq!(
            keep(b"*.psd filter=lfs diff=lfs merge=lfs -text\n", "psd"),
            None
        );
        // Not UTF-8, and with Windows' line endings: kept as it is.
        assert_eq!(
            keep(b"# caf\xe9\r\n*.txt text\r\n", "psd").unwrap(),
            b"# caf\xe9\r\n*.txt text\r\n*.psd filter=lfs diff=lfs merge=lfs -text\n"
        );
    }
}

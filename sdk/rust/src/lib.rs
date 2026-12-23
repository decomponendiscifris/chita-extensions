//! What a Chita extension is written with.
//!
//! An extension is a WebAssembly module (`wasm32-unknown-unknown`, a `cdylib`) that Chita
//! runs in its confined host. It can't open files, use the network or run programs: it asks
//! Chita, which answers from what the user granted ([`ask`], [`read_file`], [`list_folder`],
//! [`run_tool`], [`Connection`]). Chita calls into it for what its manifest contributes: a command
//! (`command`, with a [`CommandArgument`], giving back a [`CommandResult`]), a column
//! (`column`, [`ColumnArgument`] → one text per path), a panel (`panel`,
//! [`PanelArgument`] → [`Panel`]), a context it owns (`context`, [`ContextArgument`] →
//! [`Context`]: the header's line and actions for a kind of folder, a git repository) and a
//! screen of it (`screen`, [`ScreenArgument`] → [`Screen`]: sections of rows with actions,
//! drawn by Chita in place of the file list). A language extension colors code instead
//! (`highlight`, [`HighlightArgument`] → runs); Chita installs those on its own and doesn't
//! list them in the store. The [`extension!`] macro writes those entry
//! points and the memory function the host needs, from plain Rust functions.
//!
//! Natively (tests), nothing is imported: [`testing::answer_with`] installs what answers the
//! asks, and [`testing::logged`] / [`testing::taken`] show what the extension logged and gave
//! back.

use serde::{Deserialize, Serialize};

/// The README's example builds.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

/// The requests and answers between an extension and Chita (JSON, externally tagged).
pub mod protocol {
    use serde::{Deserialize, Serialize};

    /// What an extension asks Chita for.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub enum Ask {
        /// A file's contents: a path relative to the viewed folder, or absolute.
        ReadFile {
            path: String,
            /// Only the first bytes, this many.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            most: Option<u64>,
        },
        /// A folder's entries.
        ListFolder {
            path: String,
        },
        /// A tool from the manifest, run in the viewed folder. With `raw`, what it prints
        /// comes back as bytes (`Answer::Tool`'s `bytes`), not as text.
        RunTool {
            tool: String,
            args: Vec<String>,
            #[serde(default, skip_serializing_if = "crate::is_false")]
            raw: bool,
            /// What the tool reads (a patch for `git apply -`); nothing when empty.
            #[serde(
                default,
                skip_serializing_if = "Vec::is_empty",
                serialize_with = "crate::bytes::serialize",
                deserialize_with = "crate::bytes::deserialize"
            )]
            input: Vec<u8>,
        },
        /// What git keeps about the viewed folder's repository, as marks that change when it
        /// does ([`Answer::Stamps`]), without running git. Needs the `git` tool.
        /// ([`crate::repository_stamps`] is the easy way.)
        RepositoryStamps {},
        /// Copies what isn't committed in the viewed folder's repository ([`crate::Work`] is
        /// the easy way). Needs the `git` tool.
        KeepWork {},
        WorkChanged {
            ticket: String,
        },
        PutBack {
            ticket: String,
            names: Vec<String>,
        },
        ForgetWork {
            ticket: String,
        },
        /// Writes a file whole, where the manifest's grant says `write`.
        WriteFile {
            path: String,
            #[serde(
                serialize_with = "crate::bytes::serialize",
                deserialize_with = "crate::bytes::deserialize"
            )]
            contents: Vec<u8>,
        },
        /// Clones a repository into the viewed folder from an address the user types into
        /// Chita's own prompt. Needs the `git` tool.
        CloneRepository {
            /// Only the latest commits, this many (`git clone --depth`).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            depth: Option<u32>,
            /// Only the branch the server calls its own (`git clone --single-branch`).
            #[serde(default, skip_serializing_if = "crate::is_false")]
            single_branch: bool,
            /// The branch checked out, instead of the server's own (`--branch`).
            #[serde(default, skip_serializing_if = "Option::is_none")]
            branch: Option<String>,
            /// Its submodules cloned with it (`--recurse-submodules`).
            #[serde(default, skip_serializing_if = "crate::is_false")]
            submodules: bool,
            /// Files' contents downloaded when first needed (`--filter=blob:none`).
            #[serde(default, skip_serializing_if = "crate::is_false")]
            files_when_needed: bool,
        },
        /// Adds a submodule at `path`, inside the viewed folder, from an address the user
        /// types into Chita's own prompt. Needs the `git` tool.
        AddSubmodule {
            path: String,
        },
        /// Adds the server `name` to the viewed repository (`add`), or changes its address,
        /// to an address the user types into Chita's own prompt. Needs the `git` tool.
        SetRemote {
            name: String,
            add: bool,
        },
        /// Adds the server `name` to the viewed repository at `url`, a repository of the
        /// account Chita signs in as on its site (a fork's or a new repository's address).
        /// Needs the `git` tool and the `account_wide` permission.
        AddOwnRemote {
            name: String,
            url: String,
        },
        /// The user's GitHub accounts and which one the viewed repository signs in as.
        /// Needs the `accounts` permission.
        Accounts {},
        /// Who Chita signs in as on GitLab, Bitbucket, Codeberg or a server the user added
        /// (`host`, the API's), with the token the user gave it. Needs the `accounts`
        /// permission and the host in `network` (or a server, with `servers`).
        SiteAccount {
            host: String,
        },
        /// The servers the user added in Settings › Accounts. Needs the `servers`
        /// permission.
        Servers {},
        /// Has the viewed repository sign in as `login` and commit as its identity, in the
        /// repository's own settings. Needs the `accounts` permission.
        UseAccount {
            login: String,
        },
        /// Has Chita connect to a site of the manifest's `network`: it asks the user first,
        /// showing the address, `reason` and what's sent. Only `https`, and no redirect is
        /// followed. ([`crate::Connection`] is the easy way.)
        Connect {
            url: String,
            /// What for, in a line for the user ("Post your review to owner/repo").
            reason: String,
            /// GET when empty.
            #[serde(default, skip_serializing_if = "String::is_empty")]
            method: String,
            /// `accept`, `accept-language`, `content-type`, `if-modified-since`,
            /// `if-none-match` and `x-github-api-version` only.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            headers: Vec<(String, String)>,
            #[serde(default, skip_serializing_if = "String::is_empty")]
            body: String,
            /// Signed in by Chita as the viewed repository's GitHub account: for that
            /// repository, and changing only its pull requests and issues. Needs the
            /// `accounts` permission.
            #[serde(default, skip_serializing_if = "crate::is_false")]
            sign_in: bool,
        },
    }

    /// Chita's answer.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub enum Answer {
        File {
            #[serde(deserialize_with = "crate::bytes::deserialize")]
            contents: Vec<u8>,
        },
        Written {},
        Folder {
            entries: Vec<Entry>,
        },
        Tool {
            status: i32,
            stdout: String,
            stderr: String,
            /// What the tool printed, byte for byte, when the ask was `raw`.
            #[serde(
                default,
                skip_serializing_if = "Vec::is_empty",
                deserialize_with = "crate::bytes::deserialize"
            )]
            bytes: Vec<u8>,
            /// More was printed than Chita keeps: the end is missing.
            #[serde(default, skip_serializing_if = "crate::is_false")]
            truncated: bool,
            /// The repository's hooks that would have run; git runs none for an extension.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            hooks_not_run: Vec<String>,
        },
        Refused {
            reason: String,
        },
        /// Marks to compare with the last ones. `refs` changes with the commit and branch
        /// checked out, the branches, tags and servers' branches, the stashes, an operation
        /// that stopped, the linked worktrees and the settings; `index` with what's staged;
        /// `index_file` whenever git writes the index, also when only the times it keeps of
        /// the files change. Files of the work tree changed without git are in none. The
        /// same for every folder of the repository; `prefix` is where the viewed one is.
        Stamps {
            refs: String,
            index: String,
            index_file: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            prefix: Option<String>,
        },
        Kept {
            ticket: String,
            files: usize,
            #[serde(default)]
            missed: Vec<String>,
            #[serde(default)]
            stopped: bool,
        },
        WorkChanged {
            files: Vec<crate::WorkChange>,
        },
        PutBack {
            left: Vec<crate::WorkLeft>,
        },
        Accounts {
            accounts: Vec<Account>,
        },
        Servers {
            servers: Vec<Server>,
        },
        /// What a site answered, whatever its status.
        Response {
            status: u16,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            headers: Vec<(String, String)>,
            #[serde(default, skip_serializing_if = "String::is_empty")]
            text: String,
            /// Instead of `text`, when it isn't text.
            #[serde(
                default,
                skip_serializing_if = "Vec::is_empty",
                deserialize_with = "crate::bytes::deserialize"
            )]
            bytes: Vec<u8>,
        },
    }

    /// A server the user added in Settings › Accounts: its host (where its repositories and
    /// its API are) and what it runs: "github" (GitHub Enterprise Server), "gitlab" (GitLab
    /// Self-Managed) or "gitea" (Gitea and Forgejo).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Server {
        pub host: String,
        pub api: String,
    }

    /// A GitHub account of the user's: never a token.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Account {
        pub login: String,
        /// The commit identity that goes with it.
        #[serde(default)]
        pub name: String,
        #[serde(default)]
        pub email: String,
        /// The one the viewed repository signs in as now.
        #[serde(default)]
        pub current: bool,
        /// The repository's own settings choose it (Chita's, made from Settings or the
        /// header); otherwise it signs in as the default.
        #[serde(default)]
        pub chosen: bool,
        /// The one git signs in as where no repository chooses (gh's active account).
        #[serde(default)]
        pub default: bool,
        /// Git can sign in as it; otherwise only another app knows it (GitHub Desktop),
        /// until the user adds it in Chita's settings.
        #[serde(default)]
        pub usable: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Entry {
        pub name: String,
        pub is_folder: bool,
        pub size: u64,
        /// Seconds since 1970.
        pub modified: i64,
        /// A file its owner may run.
        #[serde(default)]
        pub executable: bool,
    }
}

pub use protocol::{Account, Answer, Ask, Entry, Server};

pub mod l10n;
pub use l10n::{tr, tr_in, tr_in_with, tr_with};

fn is_false(value: &bool) -> bool {
    !*value
}

/// What a tool printed, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolOutput {
    /// The exit status (`-1` when stopped for taking too long, 128 and the signal's number
    /// when a signal ended it).
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    /// What it printed, byte for byte ([`run_tool_bytes`]); empty otherwise.
    pub bytes: Vec<u8>,
    /// It printed more than Chita keeps: the end is missing.
    pub truncated: bool,
    /// The repository's hooks that would have run (git runs none for an extension).
    pub hooks_not_run: Vec<String>,
}

impl ToolOutput {
    pub fn succeeded(&self) -> bool {
        self.status == 0
    }
}

// MARK: What Chita calls with

/// What a command gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandArgument {
    /// The command's id from the manifest.
    pub command: String,
    /// The folder being viewed, when it's one on this Mac.
    #[serde(default)]
    pub folder: Option<String>,
    /// The selected items (or what was right-clicked), as full paths.
    #[serde(default)]
    pub selection: Vec<String>,
    /// What the user typed, when the command asked for it with a [`Prompt`] the time before.
    #[serde(default)]
    pub input: Option<String>,
    /// The screen the command came from, when it did (an action of a row, a section or the
    /// toolbar), and the rows it applies to (their ids).
    #[serde(default)]
    pub screen: Option<String>,
    #[serde(default)]
    pub rows: Vec<String>,
    /// Items Chita just moved or renamed, for a context's `on_move` command: full paths,
    /// from and to.
    #[serde(default)]
    pub moves: Vec<Move>,
    /// What the screen is about, when it's about one thing (`show-screen:<id>/<item>`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// What the user filled in, by field, when the command asked with a form
    /// ([`Prompt::fields`]) the time before.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fields: std::collections::BTreeMap<String, String>,
    /// The lines of the diff a [`LineAction`] was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<DiffPlace>,
    /// Changes whenever Chita saw something change in the folder, a command ran, or the
    /// user came to the folder: what an extension worked out about the folder (a
    /// repository's status, say) may be kept and used again while it's the same, so the
    /// header, a screen, the column and a panel asked together cost one look. `0`: unknown,
    /// keep nothing.
    #[serde(default)]
    pub revision: u64,
}

/// Lines of a diff: one, or from `start` to `line`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPlace {
    /// The file, as the diff names it after the change (before it, for a deleted file).
    pub file: String,
    /// The (last) line's number.
    pub line: u32,
    /// The number is the one before the change: the line was removed.
    #[serde(default)]
    pub old: bool,
    /// The first line's number and side, when there's more than one line.
    #[serde(default)]
    pub start: Option<u32>,
    #[serde(default)]
    pub start_old: bool,
}

/// An item moved or renamed by Chita.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub from: String,
    pub to: String,
}

/// What a command gives back: a short message (shown as an alert), output (shown in full),
/// or a prompt (Chita asks the user, then calls the command again with their `input`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The title of the alert showing `message`: what happened, in a few words ("The
    /// remote branch has commits you don't have"). Without one, an alert with `details`
    /// is titled after the command ("Push didn't work"), and one without after the
    /// extension.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    /// What a tool said, as it said it: shown under `message`, folded, in a fixed-width
    /// font. Keep `message` to plain words about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// `message` is inline Markdown: `**bold**` for names of places in Chita, `` `code` ``
    /// for commands. Escape what's put in it from elsewhere ([`markdown_escape`]).
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub markdown: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Prompt>,
    /// A unified diff, shown coloured (the preview, for a screen's selection).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// A title for the output or the diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A screen of the folder's context to show (one the manifest marks `shown: false`
    /// too: History of This File opens the file's history); `<id>/<item>` for a screen
    /// about one thing ([`ScreenArgument::item`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// The text it was given went where it should (a commit was made from a screen's
    /// [`Composer`]): Chita empties the box it came from.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub clear_input: bool,
    /// What can be done with part of the `diff` (a block of changes, or lines chosen in it):
    /// staged, unstaged, discarded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patch_actions: Vec<PatchAction>,
    /// The whole text of files in the `diff`, before and after: Chita colors a file's code
    /// from it, read as a whole, rather than from the diff's parts (where a comment or a
    /// string begun above a part isn't seen). Optional; text files up to 1 MiB a side.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<DiffSource>,
    /// Pictures shown with the diff, side by side (an image before and after it changed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Picture>,
    /// Versions of a file Chita opens in the user's compare app (Settings › Extensions):
    /// two to compare, or with a common one and the file to merge them into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<Compare>,
    /// What people wrote, oldest first (a conversation): shown for a screen's selected row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<Post>,
    /// What people wrote about lines of the `diff`, shown under them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<DiffNote>,
    /// What can be done with any line of the `diff`, or lines chosen in it (commenting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_action: Option<LineAction>,
}

/// Something a person wrote: a comment, a review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub author: String,
    /// What they did, after their name ("approved these changes").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub did: String,
    /// In seconds since 1970; Chita writes it in the user's language.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: i64,
    /// Markdown. Links are shown; pictures and HTML aren't.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What it's about (the lines of code commented on), in a fixed-width font.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quote: String,
    /// An SF Symbol, in a row's colors.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// What answers it, under it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Post>,
    /// What can be done about it (Reply…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
}

impl Post {
    pub fn new(author: impl Into<String>, text: impl Into<String>) -> Self {
        Post {
            author: author.into(),
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn did(mut self, what: impl Into<String>) -> Self {
        self.did = what.into();
        self
    }

    pub fn time(mut self, seconds: i64) -> Self {
        self.time = seconds;
        self
    }

    pub fn symbol(mut self, name: impl Into<String>, color: impl Into<String>) -> Self {
        self.symbol = name.into();
        self.color = color.into();
        self
    }

    pub fn quote(mut self, text: impl Into<String>) -> Self {
        self.quote = text.into();
        self
    }

    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }
}

/// A [`Post`] (with its replies) about a line of a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffNote {
    /// The file, as the diff names it after the change.
    pub file: String,
    pub line: u32,
    /// The line's number is the one before the change.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub old: bool,
    pub post: Post,
}

/// An action on lines of a diff, changed or not: Chita calls the command `id` with the
/// lines ([`CommandArgument::place`]) and the screen's selected rows. What it answers with
/// a [`Prompt`] comes back with the same lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineAction {
    pub id: String,
    /// "Comment…".
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
}

/// The most bytes of one picture or version given to Chita.
pub const VERSION_BYTES: usize = 16 << 20;

/// A picture of [`CommandResult::pictures`]: its bytes (PNG, JPEG, GIF, HEIC, TIFF, PDF…)
/// in base64, and what it is ("Before").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub label: String,
    pub data: String,
}

impl Picture {
    pub fn new(label: impl Into<String>, bytes: &[u8]) -> Picture {
        Picture {
            label: label.into(),
            data: base64(bytes),
        }
    }
}

/// A version of a file for [`Compare`]: its bytes in base64 (Chita writes them to a file of
/// its own named `name`), or a file of the folder being viewed (`path`), as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// What it is ("HEAD", "Staged", "Theirs").
    pub label: String,
    /// The file's name, which says its kind to the compare app.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
}

impl Version {
    pub fn bytes(label: impl Into<String>, name: impl Into<String>, bytes: &[u8]) -> Version {
        Version {
            label: label.into(),
            name: name.into(),
            data: base64(bytes),
            path: String::new(),
        }
    }

    pub fn file(label: impl Into<String>, path: impl Into<String>) -> Version {
        let path = path.into();
        Version {
            label: label.into(),
            name: path.rsplit('/').next().unwrap_or(&path).to_owned(),
            data: String::new(),
            path,
        }
    }
}

/// [`CommandResult::compare`]: `left` and `right` compared; with `base` (what both came
/// from) and `merged` (a file of the viewed folder), merged into it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compare {
    pub left: Version,
    pub right: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Version>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merged: String,
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(LETTERS[(n >> shift) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 read back; `None` when it isn't.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let last = (text.len() / 4).saturating_sub(1);
    for (i, quad) in text.chunks(4).enumerate() {
        let padding = quad.iter().rev().take_while(|c| **c == b'=').count();
        if padding > 2 || (padding > 0 && i != last) {
            return None;
        }
        let mut n = 0;
        for c in &quad[..4 - padding] {
            n = n << 6 | value(*c)?;
        }
        n <<= 6 * padding;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - padding]);
    }
    Some(out)
}

/// Bytes in the messages with Chita: as base64 where this Chita reads it (a list of numbers
/// is three and a half times the size, and slow to read), and read either way.
mod bytes {
    use serde::de::{Deserializer, SeqAccess, Visitor};
    use serde::{Serialize, Serializer};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The Chita this runs in reads base64 ([`accept_text`], called by it).
    static TEXT: AtomicBool = AtomicBool::new(false);

    pub fn accept_text() {
        TEXT.store(true, Ordering::Relaxed);
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        if TEXT.load(Ordering::Relaxed) {
            serializer.serialize_str(&super::base64(bytes))
        } else {
            bytes.serialize(serializer)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct Bytes;
        impl<'de> Visitor<'de> for Bytes {
            type Value = Vec<u8>;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bytes as base64 or a list of numbers")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Vec<u8>, E> {
                super::from_base64(text).ok_or_else(|| E::custom("not base64"))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
                let mut bytes = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1 << 20));
                while let Some(byte) = seq.next_element::<u8>()? {
                    bytes.push(byte);
                }
                Ok(bytes)
            }
        }
        deserializer.deserialize_any(Bytes)
    }
}

/// What the `extension!` macro exports so Chita gives bytes as base64, and knows this reads
/// them so (Chita calls it once, when it can).
#[doc(hidden)]
pub fn accept_text_bytes() {
    bytes::accept_text();
}

/// Marks of what git keeps about the viewed folder's repository ([`repository_stamps`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stamps {
    /// The commit and branch checked out, the branches, tags and servers' branches, the
    /// stashes, an operation that stopped, the linked worktrees, the settings.
    pub refs: String,
    /// What's staged.
    pub index: String,
    /// The index as a file: git also writes it when only the times it keeps of the files
    /// were out of date (after Git LFS downloaded some, say).
    pub index_file: String,
    /// Where the viewed folder is in the repository: empty at its top, else ending in `/`,
    /// as `git rev-parse --show-prefix` says it. The marks are the same for every folder of
    /// the repository. `None` when Chita can't tell.
    pub prefix: Option<String>,
}

/// What git keeps about the viewed folder's repository, as marks that change when it does,
/// without running git: what was read of the repository with the same marks is still true.
/// They're of now, so they're asked before reading, never after. `None` when Chita can't say
/// (not a repository, an earlier Chita).
pub fn repository_stamps() -> Option<Stamps> {
    match ask(&Ask::RepositoryStamps {}) {
        Answer::Stamps {
            refs,
            index,
            index_file,
            prefix,
        } => Some(Stamps {
            refs,
            index,
            index_file,
            prefix,
        }),
        _ => None,
    }
}

/// Copies of the files of the viewed folder's repository that aren't as the last commit has
/// them, or that git doesn't have, taken before a command that may change them: whatever it
/// does, what they held is there. Chita holds them, for an hour or until this is dropped;
/// taking them costs next to nothing, however large the files. Those git ignores and those in
/// submodules aren't in it.
///
/// ```no_run
/// let work = chita_ext_sdk::Work::keep()?;
/// let out = chita_ext_sdk::run_tool("git", &["merge", "topic"])?;
/// if !out.succeeded() {
///     let changed = work.changed()?;
///     let lost = changed.into_iter().filter(|file| file.lost());
///     let names: Vec<String> = lost.map(|file| file.name).collect();
///     let left = work.put_back(&names)?;
/// }
/// # Ok::<(), String>(())
/// ```
#[derive(Debug)]
pub struct Work {
    ticket: String,
    files: usize,
    missed: Vec<String>,
    stopped: bool,
}

/// A file that isn't as it was when [`Work`] was kept, by its name from the repository's top.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkChange {
    pub name: String,
    /// Nothing is there any more.
    #[serde(default)]
    pub gone: bool,
    /// Git has what it held: in the last commit, staged, in one of the last stashes, or put
    /// aside for what's in progress.
    #[serde(default)]
    pub in_git: bool,
    /// What's there now is git's: nobody else wrote it since.
    #[serde(default)]
    pub by_git: bool,
    /// Some of it was staged then.
    #[serde(default)]
    pub staged: bool,
    /// It was in conflict then.
    #[serde(default)]
    pub in_conflict: bool,
    /// Git didn't know the file then.
    #[serde(default)]
    pub untracked: bool,
}

impl WorkChange {
    /// Whether what it held is in the copy alone, and putting it back writes over nothing
    /// anyone else wrote.
    pub fn lost(&self) -> bool {
        !self.in_git && (self.gone || self.by_git)
    }
}

/// A file that couldn't be put back: something else is there since, or nothing can be
/// written there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkLeft {
    pub name: String,
    /// Where what it held is now; `None` when that couldn't be written anywhere.
    #[serde(default)]
    pub copy: Option<String>,
}

impl Work {
    /// Copies them. An error says why they couldn't all be, also with a Chita that has no
    /// copies yet.
    pub fn keep() -> Result<Work, String> {
        match ask(&Ask::KeepWork {}) {
            Answer::Kept {
                ticket,
                files,
                missed,
                stopped,
            } => Ok(Work {
                ticket,
                files,
                missed,
                stopped,
            }),
            answer => Err(refused(answer)),
        }
    }

    /// How many files were copied.
    pub fn files(&self) -> usize {
        self.files
    }

    /// The ones that couldn't be.
    pub fn missed(&self) -> &[String] {
        &self.missed
    }

    /// Whether a merge, a rebase or the like had stopped halfway then: what it changed is
    /// among them, staged or in conflict.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// Which of them aren't as they were: gone, or with something else in them.
    pub fn changed(&self) -> Result<Vec<WorkChange>, String> {
        let ticket = self.ticket.clone();
        match ask(&Ask::WorkChanged { ticket }) {
            Answer::WorkChanged { files } => Ok(files),
            answer => Err(refused(answer)),
        }
    }

    /// Puts back those in `names`, of the ones [`Work::changed`] last said. A file anything
    /// changed since stays as it is, and is among those returned.
    pub fn put_back(&self, names: &[String]) -> Result<Vec<WorkLeft>, String> {
        let (ticket, names) = (self.ticket.clone(), names.to_vec());
        match ask(&Ask::PutBack { ticket, names }) {
            Answer::PutBack { left } => Ok(left),
            answer => Err(refused(answer)),
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let ticket = std::mem::take(&mut self.ticket);
        ask(&Ask::ForgetWork { ticket });
    }
}

/// Why an ask came to nothing.
fn refused(answer: Answer) -> String {
    match answer {
        Answer::Refused { reason } => reason,
        other => format!("unexpected answer: {other:?}"),
    }
}

/// A file of a diff as a whole, before and after ([`CommandResult::sources`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSource {
    /// Its name as the diff gives it after the change (`+++ b/NAME`).
    pub file: String,
    /// The text before the change; none for a new file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    /// The text after it; none for a deleted file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
}

/// An action on part of a diff a screen shows (a block of changes, or lines the user chose
/// in it). Chita makes a patch of that part from the diff's own lines, headed like the
/// diff's file (paths as the diff gives them), and calls `command` with the action's `id`,
/// the screen's selected rows, and the patch as `input`. Offered on files whose diff only
/// changes lines: not on new, deleted, renamed or binary files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchAction {
    pub id: String,
    /// Its title on a block of changes ("Stage Block").
    pub block: String,
    /// Its title on lines the user chose ("Stage Lines").
    pub lines: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    /// "destructive" asks `confirm` first.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub confirm: String,
    /// The patch is to go in backwards (`git apply --reverse`: taking out what's staged,
    /// discarding a change): lines not chosen keep the diff's new side, not its old.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub reverse: bool,
}

impl PatchAction {
    pub fn new(id: impl Into<String>, block: impl Into<String>, lines: impl Into<String>) -> Self {
        PatchAction {
            id: id.into(),
            block: block.into(),
            lines: lines.into(),
            ..Default::default()
        }
    }

    pub fn symbol(mut self, name: impl Into<String>) -> Self {
        self.symbol = name.into();
        self
    }

    pub fn destructive(mut self, confirm: impl Into<String>) -> Self {
        self.style = "destructive".into();
        self.confirm = confirm.into();
        self
    }

    /// The patch goes in backwards.
    pub fn reversed(mut self) -> Self {
        self.reverse = true;
        self
    }
}

/// `text` as it is, in a message read as Markdown ([`CommandResult::markdown`]): what
/// Markdown would read as styling (`*`, `_`, backticks, brackets) is escaped.
pub fn markdown_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '#'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl CommandResult {
    /// Shows the context's screen `id`.
    pub fn screen(id: impl Into<String>) -> Self {
        CommandResult {
            screen: Some(id.into()),
            ..Default::default()
        }
    }

    pub fn message(text: impl Into<String>) -> Self {
        CommandResult {
            message: Some(text.into()),
            ..Default::default()
        }
    }

    /// A message under a title of its own (`headline`); `text` is inline Markdown
    /// (`markdown`).
    pub fn alert(headline: impl Into<String>, text: impl Into<String>) -> Self {
        CommandResult {
            headline: Some(headline.into()),
            message: Some(text.into()),
            markdown: true,
            ..Default::default()
        }
    }

    /// What the tool said, folded under the message.
    pub fn with_details(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.details = (!text.trim().is_empty()).then_some(text);
        self
    }

    pub fn output(text: impl Into<String>) -> Self {
        CommandResult {
            output: Some(text.into()),
            ..Default::default()
        }
    }

    pub fn prompt(prompt: Prompt) -> Self {
        CommandResult {
            prompt: Some(prompt),
            ..Default::default()
        }
    }

    /// A diff to show (the preview).
    pub fn diff(title: impl Into<String>, text: impl Into<String>) -> Self {
        CommandResult {
            diff: Some(text.into()),
            title: Some(title.into()),
            ..Default::default()
        }
    }

    /// Nothing to show.
    pub fn nothing() -> Self {
        Self::default()
    }

    /// Empties the box the text came from (a [`Composer`]'s) as well.
    pub fn clearing_input(mut self) -> Self {
        self.clear_input = true;
        self
    }

    /// Offers an action on part of the diff.
    pub fn patch_action(mut self, action: PatchAction) -> Self {
        self.patch_actions.push(action);
        self
    }

    /// A conversation, oldest first.
    pub fn posts(title: impl Into<String>, posts: Vec<Post>) -> Self {
        CommandResult {
            title: Some(title.into()),
            posts,
            ..Default::default()
        }
    }

    /// Gives a file of the diff whole, before and after, for its colors.
    pub fn with_source(mut self, source: DiffSource) -> Self {
        self.sources.push(source);
        self
    }

    /// A picture shown with the diff.
    pub fn with_picture(mut self, picture: Picture) -> Self {
        self.pictures.push(picture);
        self
    }

    /// Versions of a file opened in the user's compare app.
    pub fn compare(compare: Compare) -> Self {
        CommandResult {
            compare: Some(compare),
            ..Default::default()
        }
    }
}

/// Text asked of the user: one line, or a text (`multiline`) with something to start from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub placeholder: String,
    /// The line may be left empty: the command then gets an empty `input`. Otherwise an empty
    /// answer is none, and nothing runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// The button, "OK" when empty.
    #[serde(default)]
    pub action: String,
    /// A text editor instead of one line (a file's contents).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    /// What the field holds to begin with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub initial: String,
    /// The command the answer goes to (as its `input`); the same command when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// Texts the editor offers to insert (templates), by title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inserts: Vec<Insert>,
    /// A form of these instead: the answer is the command's `fields`. It stays, filled in,
    /// when the command comes back with a message (it didn't work).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// Only a question, with `action` and Cancel: the answer is the input "yes".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm: bool,
    /// The question's button does something that can't easily be taken back (in red).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}

/// One of a form's fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    pub label: String,
    /// "text" (one line), "editor" (several; the prompt's inserts go there), "choice" (one
    /// of `choices`) or "toggle" ("true" or "false").
    pub kind: String,
    /// What it holds to begin with.
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

impl Field {
    fn new(
        kind: &str,
        id: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
    ) -> Field {
        Field {
            id: id.into(),
            label: label.into(),
            kind: kind.into(),
            value: value.into(),
            ..Default::default()
        }
    }

    pub fn text(
        id: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
    ) -> Field {
        Field::new("text", id, label, value)
    }

    pub fn editor(
        id: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
    ) -> Field {
        Field::new("editor", id, label, value)
    }

    pub fn choice(
        id: impl Into<String>,
        label: impl Into<String>,
        choices: Vec<String>,
        value: impl Into<String>,
    ) -> Field {
        Field {
            choices,
            ..Field::new("choice", id, label, value)
        }
    }

    pub fn toggle(id: impl Into<String>, label: impl Into<String>, on: bool) -> Field {
        Field::new("toggle", id, label, on.to_string())
    }

    /// What the empty field shows.
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }
}

/// A text the editor can insert at the end, chosen by its title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Insert {
    pub title: String,
    pub text: String,
}

impl Prompt {
    pub fn line(
        title: impl Into<String>,
        message: impl Into<String>,
        action: impl Into<String>,
    ) -> Prompt {
        Prompt {
            title: title.into(),
            message: message.into(),
            action: action.into(),
            ..Default::default()
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// The line may be left empty ([`Prompt::optional`]).
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// A question asked once what it's about is known (what Undo would take back): the
    /// command (or [`Prompt::next`]) runs again with the input "yes" if `action` is pressed.
    pub fn confirm(
        title: impl Into<String>,
        message: impl Into<String>,
        action: impl Into<String>,
    ) -> Prompt {
        Prompt {
            confirm: true,
            ..Prompt::line(title, message, action)
        }
    }

    /// The question's button in red.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// A text editor, starting from `initial`.
    pub fn editor(mut self, initial: impl Into<String>) -> Self {
        self.multiline = true;
        self.initial = initial.into();
        self
    }

    /// A form's next field.
    pub fn field(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }

    /// The answer goes to another command.
    pub fn next(mut self, command: impl Into<String>) -> Self {
        self.next = command.into();
        self
    }

    /// A text the editor offers to insert.
    pub fn insert(mut self, title: impl Into<String>, text: impl Into<String>) -> Self {
        self.inserts.push(Insert {
            title: title.into(),
            text: text.into(),
        });
        self
    }
}

/// A column's cell with more than text: a symbol in a colour before it, or dimmed (an
/// item that doesn't count, like one git ignores). `column` may answer these instead of
/// plain texts (the `cells` entry point).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnCell {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dim: bool,
}

impl ColumnCell {
    pub fn text(text: impl Into<String>) -> ColumnCell {
        ColumnCell {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn symbol(mut self, name: impl Into<String>, color: impl Into<String>) -> Self {
        self.symbol = name.into();
        self.color = color.into();
        self
    }

    pub fn dim(mut self) -> Self {
        self.dim = true;
        self
    }
}

// MARK: Contexts and screens

/// What `context` gets: which context, where the user is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextArgument {
    pub context: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub selection: Vec<String>,
    /// Changes whenever Chita saw something change in the folder, a command ran, or the
    /// user came to the folder: what an extension worked out about the folder (a
    /// repository's status, say) may be kept and used again while it's the same, so the
    /// header, a screen, the column and a panel asked together cost one look. `0`: unknown,
    /// keep nothing.
    #[serde(default)]
    pub revision: u64,
}

/// What the header shows for a context: whether the folder is one at all, a title line (the
/// branch), a subtitle (the state), the actions, and badges on the screens (a count).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub active: bool,
    /// The extension couldn't tell now (git didn't answer): what's shown stays.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub unknown: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Screen id → text on its segment ("3").
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub badges: std::collections::BTreeMap<String, String>,
    /// The menu on the header's title (a branch menu: switch, start, finish), in groups
    /// ([`Action::group`]) with a line between them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<Action>,
    /// The title opens a list to choose from instead of the menu, whose items go below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picker: Option<Picker>,
    /// The screens that apply to this folder now (Worktrees only when there are some);
    /// `None`: all of the manifest's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screens: Option<Vec<String>>,
    /// A command Chita runs on its own every so often while the folder is shown (a fetch):
    /// quietly, as nobody pressed anything. It can't ask the user anything (a password
    /// asked for is refused, a site not allowed yet isn't asked about), and what it says
    /// isn't shown; the header is read again after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<Every>,
    /// Something about the folder isn't known yet because it takes long to find out, and
    /// the header doesn't wait for it: Chita shows this one, calls the extension's `later`
    /// with the same argument on a host nobody waits for, gives what it returned to `learn`
    /// on the hosts that answer about the folder, then asks for the header again.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub later: bool,
}

/// What `learn` gets: what the extension's `later` returned about a folder, on another host.
/// It's kept as it is and given again to each host before its next call about the folder or
/// one in it, so it has to say what it was true of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearnArgument {
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub text: String,
}

/// A command run quietly every `minutes` ([`Context::every`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Every {
    pub command: String,
    pub minutes: u32,
}

/// What the header's title opens (a repository's branches): a field to find something in
/// the rows of one of the context's screens, which is asked for with the item "picker". A
/// row chosen runs its `primary` action; its other actions are in its menu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picker {
    pub screen: String,
    /// In the empty field ("Find a branch").
    #[serde(default)]
    pub placeholder: String,
    /// Makes what's typed when nothing is called that: "{text}" in its title stands for
    /// it, and the command gets it as its `input`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<Action>,
}

impl Context {
    /// Not this kind of folder after all.
    pub fn inactive() -> Context {
        Context::default()
    }

    /// It can't be told now: the header stays as it was.
    pub fn unknown() -> Context {
        Context {
            unknown: true,
            ..Default::default()
        }
    }

    pub fn active(title: impl Into<String>) -> Context {
        Context {
            active: true,
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn subtitle(mut self, text: impl Into<String>) -> Self {
        self.subtitle = text.into();
        self
    }

    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }

    pub fn badge(mut self, screen: impl Into<String>, text: impl Into<String>) -> Self {
        self.badges.insert(screen.into(), text.into());
        self
    }

    /// An item of the title's menu.
    pub fn menu_item(mut self, action: Action) -> Self {
        self.menu.push(action);
        self
    }

    /// The title opens the rows of `picker`'s screen.
    pub fn picker(mut self, picker: Picker) -> Self {
        self.picker = Some(picker);
        self
    }

    /// `command` runs quietly every `minutes` while the folder is shown (none when 0).
    pub fn every(mut self, command: impl Into<String>, minutes: u32) -> Self {
        self.every = (minutes > 0).then(|| Every {
            command: command.into(),
            minutes,
        });
        self
    }

    /// Something isn't known yet: Chita asks `later` for it ([`Context::later`]).
    pub fn later(mut self) -> Self {
        self.later = true;
        self
    }

    /// Only these screens apply here (the others aren't offered).
    pub fn screens<I: IntoIterator<Item = S>, S: Into<String>>(mut self, ids: I) -> Self {
        self.screens = Some(ids.into_iter().map(Into::into).collect());
        self
    }
}

/// A button: in the header, a screen's toolbar, a section, or a row. Pressed, Chita calls
/// `command` with the action's `id` (and, from a screen, the screen and the rows).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    /// "default", "prominent" (the one to press) or "destructive" (red; asks first when
    /// `confirm` says what).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    /// The question asked before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub confirm: String,
    /// In a menu: actions with the same group sit together, a line between groups.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// A row's action pressed from the keyboard on the selected rows: "space" (Stage, say)
    /// or "delete" (Discard; a destructive one still asks first). When the selection holds
    /// rows with different actions for the key, the first row's runs, on the rows that
    /// have it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// A header's or a toolbar's action that opens a menu of these instead (an account to
    /// choose); the item chosen runs as its own action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<Action>,
    /// In a menu: shown with a checkmark (the one in use).
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub checked: bool,
    /// After the title, and beside the symbol where the title doesn't fit: a count.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub badge: String,
    /// A row's action offered only for one row chosen ("one"), or only for several
    /// ("several", which then runs once on them all); any number when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rows: String,
}

impl Action {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Action {
        Action {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn symbol(mut self, name: impl Into<String>) -> Self {
        self.symbol = name.into();
        self
    }

    /// A row's action offered only when one row is chosen.
    pub fn for_one(mut self) -> Self {
        self.rows = "one".into();
        self
    }

    /// A row's action offered only when several rows are chosen.
    pub fn for_several(mut self) -> Self {
        self.rows = "several".into();
        self
    }

    /// Opens a menu of `items` instead of running itself (a header's action).
    pub fn menu(mut self, items: Vec<Action>) -> Self {
        self.menu = items;
        self
    }

    /// A count beside it.
    pub fn badge(mut self, text: impl Into<String>) -> Self {
        self.badge = text.into();
        self
    }

    /// With a checkmark, in a menu.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn prominent(mut self) -> Self {
        self.style = "prominent".into();
        self
    }

    pub fn destructive(mut self, confirm: impl Into<String>) -> Self {
        self.style = "destructive".into();
        self.confirm = confirm.into();
        self
    }

    /// Asks `question` before it runs.
    pub fn asking(mut self, question: impl Into<String>) -> Self {
        self.confirm = question.into();
        self
    }

    pub fn group(mut self, name: impl Into<String>) -> Self {
        self.group = name.into();
        self
    }

    /// A row's action the selected rows get from a key: "space" or "delete".
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    /// An action Chita runs itself: shows the context's screen `id`, about `item`.
    pub fn show_item(id: &str, item: &str, title: impl Into<String>) -> Action {
        Action::new(format!("{SHOW_SCREEN}{id}/{item}"), title)
    }

    /// An action Chita runs itself: opens a pull request of `repository` ("owner/name")
    /// on GitHub, in the browser.
    pub fn open_pull_request(repository: &str, number: u64, title: impl Into<String>) -> Action {
        Action::new(format!("{OPEN_ON_GITHUB}{repository}/pull/{number}"), title)
    }

    /// An action Chita runs itself: opens the issue `number` of `repository` on GitHub.
    pub fn open_issue(repository: &str, number: u64, title: impl Into<String>) -> Action {
        Action::new(
            format!("{OPEN_ON_GITHUB}{repository}/issues/{number}"),
            title,
        )
    }

    /// An action Chita runs itself: opens the release of the tag `tag` on GitHub.
    pub fn open_release(repository: &str, tag: &str, title: impl Into<String>) -> Action {
        Action::new(
            format!("{OPEN_ON_GITHUB}{repository}/releases/{tag}"),
            title,
        )
    }

    /// An action Chita runs itself: shows the context's screen `id`.
    pub fn show_screen(id: &str, title: impl Into<String>) -> Action {
        Action::new(format!("{SHOW_SCREEN}{id}"), title)
    }
}

/// An action id Chita handles itself: `show-screen:<id>` shows that screen, and
/// `show-screen:<id>/<item>` shows it about one thing (a pull request, by its number).
pub const SHOW_SCREEN: &str = "show-screen:";

/// An action id Chita handles itself: `open-on-github:<owner>/<name>/pull/<number>` opens
/// the pull request in the browser (`issues/<number>` an issue, `releases/<tag>` a
/// release), when the viewed repository names that one as a remote.
pub const OPEN_ON_GITHUB: &str = "open-on-github:";

/// An action id Chita handles itself: the screen is read again.
pub const REFRESH: &str = "refresh";

/// An action id Chita handles itself: opens the extension's page in Settings › Extensions
/// (what it may do, its sites).
pub const EXTENSION_SETTINGS: &str = "extension-settings";

/// An action id Chita handles itself: opens Settings › Accounts (the user's GitHub
/// accounts, adding one).
pub const ACCOUNTS_SETTINGS: &str = "accounts-settings";

/// What `highlight` gets, in a language extension (one whose manifest contributes
/// `languages`): a file's name and text, or part of it (`fragment`: a side of a diff's
/// hunk, which may start anywhere). It gives back the text's colored runs, as
/// `chita-highlight` encodes them, or nothing to leave the text plain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HighlightArgument {
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub fragment: bool,
}

/// What `screen` gets: which screen, where the user is, what's selected in the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenArgument {
    pub screen: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub selection: Vec<String>,
    /// Changes whenever Chita saw something change in the folder, a command ran, or the
    /// user came to the folder: what an extension worked out about the folder (a
    /// repository's status, say) may be kept and used again while it's the same, so the
    /// header, a screen, the column and a panel asked together cost one look. `0`: unknown,
    /// keep nothing.
    #[serde(default)]
    pub revision: u64,
    /// How many times the user asked for more since the screen was shown: an action with
    /// the id [`MORE`] is Chita's own, and asks for the screen again with this one higher
    /// (older commits, say). `0` the first time.
    #[serde(default)]
    pub more: u32,
    /// What it's about, for a screen about one thing (`show-screen:<id>/<item>`); empty
    /// when the user went to it some other way.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// The window is in Focus: the sidebar and every bar are put away, so the screen has
    /// more room (rows with more in them, say). One that changes with it says so
    /// ([`Screen::follows_focus`]), to be asked for again when the user goes in or out.
    /// Always `false` before Chita 0.3.0.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub focus: bool,
}

/// The id of an action Chita handles itself: the screen it's on is asked again with
/// [`ScreenArgument::more`] one higher.
pub const MORE: &str = "more";

/// A screen: sections of rows, drawn by Chita in place of the file list, with a toolbar, a
/// search over the rows (Chita's), a selection, and the preview showing what `inspector`
/// (a command id) gives back for the selected rows (a diff, output), or the screen itself
/// beside the rows (`detail`). A [`Composer`] under the rows takes a text (a commit message)
/// to a command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// What it's about, above everything (a pull request's title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<Heading>,
    /// The sides of the screen, at the start of its toolbar (open and closed pull
    /// requests): each is the screen about its `item`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub toolbar: Vec<Action>,
    #[serde(default)]
    pub sections: Vec<Section>,
    /// Shown when there are no rows at all.
    #[serde(default)]
    pub empty: String,
    /// The SF Symbol over it, when there being no rows isn't good news (a site that
    /// can't be reached); a checkmark otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty_symbol: String,
    /// "single" (the default), "multiple" or "none".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub selection: String,
    /// The command Chita calls for the selected rows, whose result the preview shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspector: Option<String>,
    /// Where that result shows: "inspector" (the default), or "beside" the rows in the
    /// screen itself (to the right, or below them when the pane is narrow), so a diff is
    /// there without opening the preview.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// A box under the rows for a text that goes to a command (a commit message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer: Option<Composer>,
    /// It's laid out for Focus ([`ScreenArgument::focus`]): Chita asks for it again when the
    /// user goes in or out of it. Left `false`, Focus costs the extension nothing.
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub follows_focus: bool,
}

/// A side of a screen: what it's about ([`ScreenArgument::item`]; empty for the one shown
/// first) and what it's called.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub item: String,
    pub title: String,
}

/// What a screen is about: a title, a line under it, a symbol in one of the rows' colors.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heading {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

/// A box under a screen's rows: a text field, a button that sends what's typed to a
/// command (as its `input`; ⌘Return presses it), and a checkbox that sends it to another
/// command instead (Amend). The text stays while the screen is read again, and goes when
/// the command says so ([`CommandResult::clearing_input`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Composer {
    #[serde(default)]
    pub placeholder: String,
    /// The button: its command gets the text.
    pub send: Action,
    /// Why the button can't send now ("Stage something to commit it"), shown under the
    /// field; the checkbox's command still can.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blocked: String,
    /// A command Chita calls as the user types (with the text as `input`, only to look):
    /// its message is shown under the field, and the button waits until it says nothing
    /// (a commit message convention).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub check: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle: Option<ComposerToggle>,
}

/// The composer's checkbox: while it's on, the button says `title` and sends to `command`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerToggle {
    pub title: String,
    pub command: String,
    /// What fills an empty field when it's turned on (the last commit's message).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub initial: String,
    /// What it does, on hover.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
}

impl Composer {
    pub fn new(placeholder: impl Into<String>, send: Action) -> Composer {
        Composer {
            placeholder: placeholder.into(),
            send,
            ..Default::default()
        }
    }

    pub fn blocked(mut self, why: impl Into<String>) -> Self {
        self.blocked = why.into();
        self
    }

    pub fn check(mut self, command: impl Into<String>) -> Self {
        self.check = command.into();
        self
    }

    pub fn toggle(
        mut self,
        title: impl Into<String>,
        command: impl Into<String>,
        initial: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        self.toggle = Some(ComposerToggle {
            title: title.into(),
            command: command.into(),
            initial: initial.into(),
            help: help.into(),
        });
        self
    }
}

impl Screen {
    pub fn new() -> Screen {
        Screen::default()
    }

    pub fn toolbar(mut self, action: Action) -> Self {
        self.toolbar.push(action);
        self
    }

    pub fn choice(mut self, item: impl Into<String>, title: impl Into<String>) -> Self {
        self.choices.push(Choice {
            item: item.into(),
            title: title.into(),
        });
        self
    }

    pub fn heading(
        mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        symbol: impl Into<String>,
        color: impl Into<String>,
    ) -> Self {
        self.heading = Some(Heading {
            title: title.into(),
            subtitle: subtitle.into(),
            symbol: symbol.into(),
            color: color.into(),
        });
        self
    }

    pub fn section(mut self, section: Section) -> Self {
        self.sections.push(section);
        self
    }

    pub fn empty(mut self, text: impl Into<String>) -> Self {
        self.empty = text.into();
        self
    }

    pub fn empty_symbol(mut self, name: impl Into<String>) -> Self {
        self.empty_symbol = name.into();
        self
    }

    /// Asked for again when the user goes in or out of Focus ([`ScreenArgument::focus`]).
    pub fn follows_focus(mut self) -> Self {
        self.follows_focus = true;
        self
    }

    pub fn multiple(mut self) -> Self {
        self.selection = "multiple".into();
        self
    }

    pub fn inspector(mut self, command: impl Into<String>) -> Self {
        self.inspector = Some(command.into());
        self
    }

    /// The `inspector` command's result beside the rows, in the screen.
    pub fn detail_beside(mut self) -> Self {
        self.detail = "beside".into();
        self
    }

    pub fn composer(mut self, composer: Composer) -> Self {
        self.composer = Some(composer);
        self
    }

    pub fn rows(&self) -> usize {
        self.sections.iter().map(|s| s.rows.len()).sum()
    }
}

/// A section of a screen: a title, rows, and actions on the section as a whole.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub rows: Vec<ScreenRow>,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// What the section holds, in a sentence: shown on hover over its title (and read by
    /// VoiceOver), for words a newcomer may not know ("Staged: what goes into the next
    /// commit").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    /// What rows dragged here from another section, or files dropped from elsewhere, get:
    /// Chita runs the action with them (the rows' ids, or the files' paths). Rows dropped
    /// back on their own section are left alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<Action>,
    /// How many things the section has, when `rows` are only the first of them ([`MORE`]
    /// asks for others): what its title counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    /// Actions many of its rows have, written once: a row names them by their place here
    /// ([`ScreenRow::shared`]). Filled in by [`Section::sharing_row`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<Action>,
}

impl Section {
    /// The most actions shared: what's only a row's own would fill it otherwise.
    const SHARED_MOST: usize = 64;

    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Section {
        Section {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn row(mut self, row: ScreenRow) -> Self {
        self.rows.push(row);
        self
    }

    /// [`Section::row`], for a section of thousands of rows that offer much the same: the
    /// actions another row has too are kept and sent once for the section, and only the
    /// row's own with it. The ones shared come first in the row's menu.
    pub fn sharing_row(mut self, mut row: ScreenRow) -> Self {
        let mut own = Vec::new();
        for action in std::mem::take(&mut row.actions) {
            let at = match self.shared.iter().position(|a| *a == action) {
                Some(at) => at,
                // Named after its row (a screen about it): nobody else's.
                None if self.shared.len() >= Self::SHARED_MOST || action.id.contains(&row.id) => {
                    own.push(action);
                    continue;
                }
                None => {
                    self.shared.push(action);
                    self.shared.len() - 1
                }
            };
            row.shared.push(at as u32);
        }
        row.actions = own;
        self.rows.push(row);
        self
    }

    /// Everything a row of the section offers: what it shares, then its own.
    pub fn actions_of<'a>(&'a self, row: &'a ScreenRow) -> impl Iterator<Item = &'a Action> {
        row.shared
            .iter()
            .filter_map(|at| self.shared.get(*at as usize))
            .chain(&row.actions)
    }

    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }

    /// What the section holds, in a sentence, shown on hover over its title.
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = text.into();
        self
    }

    /// What rows or files dropped on the section get.
    pub fn on_drop(mut self, action: Action) -> Self {
        self.drop = Some(action);
        self
    }
}

/// A row: a title, a subtitle, an icon (an SF Symbol in a colour, or the file at `path`), a
/// badge, its actions (in its menu and on hover), and the `primary` one (double-click,
/// Return).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRow {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    /// "red", "orange", "yellow", "green", "blue", "purple", "gray" or "accent".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// A file: Chita shows its icon, and Reveal in the row's menu.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub badge: String,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// The actions it has in common with other rows, by their place in its section's
    /// [`Section::shared`]: before `actions`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub primary: String,
    /// A folder on this Mac: Chita offers Open (here, or in a new tab), and opens it on a
    /// double click when there's no primary action.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Its place in a graph of rows (a commit history): drawn before the icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<GraphCell>,
    /// When what the row stands for happened (a commit), in seconds since 1970; 0: none.
    /// Chita writes it after the subtitle in the user's language ("2 hours ago", then the
    /// date), with the full date and time on hover.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: i64,
    /// Rows under this one (a stash's files), shown when the user opens it: selectable, with
    /// their own actions; their ids are unique across the screen too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<ScreenRow>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A row's cell of a graph: lanes are columns, numbered from 0. The row's own dot sits in
/// `lane`; `above` are the lines from the row above (lane there → lane here, where a line
/// may bend into this row's lane), `below` the lines to the row below.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphCell {
    pub lane: u32,
    #[serde(default)]
    pub above: Vec<(u32, u32)>,
    #[serde(default)]
    pub below: Vec<(u32, u32)>,
}

impl ScreenRow {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> ScreenRow {
        ScreenRow {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    /// A row for a file (its icon, Reveal), with its full `path`.
    pub fn file(path: impl Into<String>, title: impl Into<String>) -> ScreenRow {
        let path = path.into();
        ScreenRow {
            id: path.clone(),
            title: title.into(),
            path,
            ..Default::default()
        }
    }

    pub fn subtitle(mut self, text: impl Into<String>) -> Self {
        self.subtitle = text.into();
        self
    }

    pub fn symbol(mut self, name: impl Into<String>, color: impl Into<String>) -> Self {
        self.symbol = name.into();
        self.color = color.into();
        self
    }

    pub fn badge(mut self, text: impl Into<String>) -> Self {
        self.badge = text.into();
        self
    }

    pub fn action(mut self, action: Action) -> Self {
        self.actions.push(action);
        self
    }

    /// The action for a double click or Return.
    pub fn primary(mut self, id: impl Into<String>) -> Self {
        self.primary = id.into();
        self
    }

    /// A folder on this Mac the row stands for.
    pub fn folder(mut self, path: impl Into<String>) -> Self {
        self.folder = path.into();
        self
    }

    pub fn graph(mut self, cell: GraphCell) -> Self {
        self.graph = Some(cell);
        self
    }

    /// When it happened, in seconds since 1970: Chita writes it in the user's language.
    pub fn time(mut self, seconds: i64) -> Self {
        self.time = seconds;
        self
    }

    /// A row under this one.
    pub fn child(mut self, row: ScreenRow) -> Self {
        self.children.push(row);
        self
    }
}

/// What a column gets: the column's id, the folder, and the paths to give a text for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnArgument {
    pub column: String,
    pub folder: String,
    pub paths: Vec<String>,
    /// Changes whenever Chita saw something change in the folder, a command ran, or the
    /// user came to the folder: what an extension worked out about the folder (a
    /// repository's status, say) may be kept and used again while it's the same, so the
    /// header, a screen, the column and a panel asked together cost one look. `0`: unknown,
    /// keep nothing.
    #[serde(default)]
    pub revision: u64,
}

/// What a panel gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelArgument {
    pub panel: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub selection: Vec<String>,
    /// Changes whenever Chita saw something change in the folder, a command ran, or the
    /// user came to the folder: what an extension worked out about the folder (a
    /// repository's status, say) may be kept and used again while it's the same, so the
    /// header, a screen, the column and a panel asked together cost one look. `0`: unknown,
    /// keep nothing.
    #[serde(default)]
    pub revision: u64,
}

/// What a panel shows: a title (the manifest's when empty), rows, text under them. With no
/// rows and no text, Chita shows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub rows: Vec<Row>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub label: String,
    pub value: String,
    /// A moment the value is about, in seconds since 1970; 0: none. Chita writes it after
    /// the value in the user's language.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: i64,
}

impl Panel {
    pub fn row(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.rows.push(Row {
            label: label.into(),
            value: value.into(),
            time: 0,
        });
        self
    }

    /// A row whose value is about a moment, in seconds since 1970: Chita writes it after
    /// the value in the user's language ("abc1234 Fix it · 2 hours ago").
    pub fn timed_row(
        mut self,
        label: impl Into<String>,
        value: impl Into<String>,
        seconds: i64,
    ) -> Self {
        self.rows.push(Row {
            label: label.into(),
            value: value.into(),
            time: seconds,
        });
        self
    }

    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }
}

// MARK: Talking to Chita

/// Logs a line (Settings › Extensions shows the last ones).
pub fn log(text: &str) {
    host::log(text);
}

/// Asks Chita for something; what it answered.
pub fn ask(ask: &Ask) -> Answer {
    let json = serde_json::to_vec(ask).unwrap_or_default();
    let answer = host::ask(&json);
    serde_json::from_slice(&answer).unwrap_or_else(|e| Answer::Refused {
        reason: format!("not an answer the extension understands: {e}"),
    })
}

/// A file's contents, or why not.
pub fn read_file(path: &str) -> Result<Vec<u8>, String> {
    read(path, None)
}

/// The first `most` bytes of a file (all of them from a Chita that can't stop there), or
/// why not: for what only looks at the start, or has no use for a file larger than that.
pub fn read_file_start(path: &str, most: u64) -> Result<Vec<u8>, String> {
    read(path, Some(most))
}

fn read(path: &str, most: Option<u64>) -> Result<Vec<u8>, String> {
    match ask(&Ask::ReadFile {
        path: path.to_owned(),
        most,
    }) {
        Answer::File { contents } => Ok(contents),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// A folder's entries, or why not.
pub fn list_folder(path: &str) -> Result<Vec<Entry>, String> {
    match ask(&Ask::ListFolder {
        path: path.to_owned(),
    }) {
        Answer::Folder { entries } => Ok(entries),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Writes a file whole (the manifest's grant must say `write`), or says why not.
pub fn write_file(path: &str, contents: &[u8]) -> Result<(), String> {
    match ask(&Ask::WriteFile {
        path: path.to_owned(),
        contents: contents.to_vec(),
    }) {
        Answer::Written {} => Ok(()),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Clones a repository into the viewed folder: Chita asks the user for the address and
/// runs git. What git said, or why not (`"cancelled"` when the user didn't answer).
pub fn clone_repository() -> Result<ToolOutput, String> {
    clone_repository_with(None, false)
}

/// [`clone_repository`], keeping only the latest `depth` commits and, with
/// `single_branch`, only the branch the server calls its own.
pub fn clone_repository_with(
    depth: Option<u32>,
    single_branch: bool,
) -> Result<ToolOutput, String> {
    clone_repository_as(&CloneChoices {
        depth,
        single_branch,
        ..Default::default()
    })
}

/// How much of a repository [`clone_repository_as`] brings, and how.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloneChoices {
    /// Only the latest commits, this many.
    pub depth: Option<u32>,
    /// Only the branch the server calls its own (or `branch`).
    pub single_branch: bool,
    /// The branch checked out, instead of the server's own.
    pub branch: Option<String>,
    /// Its submodules cloned with it.
    pub submodules: bool,
    /// Every commit, but files' contents downloaded when first needed.
    pub files_when_needed: bool,
}

/// [`clone_repository`], as `choices` say.
pub fn clone_repository_as(choices: &CloneChoices) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::CloneRepository {
        depth: choices.depth,
        single_branch: choices.single_branch,
        branch: choices.branch.clone(),
        submodules: choices.submodules,
        files_when_needed: choices.files_when_needed,
    }))
}

/// Adds a submodule at `path` (inside the viewed folder): Chita asks the user for the
/// address and runs git. What git said, or why not (`"cancelled"` when the user didn't
/// answer).
pub fn add_submodule(path: &str) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::AddSubmodule {
        path: path.to_owned(),
    }))
}

/// Adds the server `name` to the viewed repository (`add`) or changes its address: Chita
/// asks the user for the address and runs git. What git said, or why not (`"cancelled"`
/// when the user didn't answer).
pub fn set_remote(name: &str, add: bool) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::SetRemote {
        name: name.to_owned(),
        add,
    }))
}

/// Adds the server `name` to the viewed repository at `url`, without asking the user for
/// the address: one of a repository of the account Chita signs in as on its site
/// (`https://github.com/<login>/<name>.git`, as forking or making a repository answers).
/// Needs the `account_wide` permission. What git said, or why not.
pub fn add_own_remote(name: &str, url: &str) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::AddOwnRemote {
        name: name.to_owned(),
        url: url.to_owned(),
    }))
}

/// The user's GitHub accounts, the viewed repository's marked `current`, or why not (the
/// manifest needs the `accounts` permission).
pub fn accounts() -> Result<Vec<Account>, String> {
    match ask(&Ask::Accounts {}) {
        Answer::Accounts { accounts } => Ok(accounts),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// The servers the user added in Settings › Accounts (GitHub Enterprise Server, GitLab
/// Self-Managed, Gitea, Forgejo), which an extension with the `servers` permission connects
/// to and is signed in at as at the sites of its `network`.
pub fn servers() -> Result<Vec<Server>, String> {
    match ask(&Ask::Servers {}) {
        Answer::Servers { servers } => Ok(servers),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Who Chita signs in as on a site besides GitHub (`host`, the API's: "gitlab.com",
/// "api.bitbucket.org", "codeberg.org" or a server's): `None` when the user gave Chita no
/// token for it, so only what's public is read. Never the token.
pub fn site_account(host: &str) -> Result<Option<Account>, String> {
    match ask(&Ask::SiteAccount {
        host: host.to_owned(),
    }) {
        Answer::Accounts { accounts } => Ok(accounts.into_iter().next()),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Has the viewed repository sign in as `login` and commit as its identity, in its own
/// settings (nothing is pushed), or says why not.
pub fn use_account(login: &str) -> Result<(), String> {
    match ask(&Ask::UseAccount {
        login: login.to_owned(),
    }) {
        Answer::Written {} => Ok(()),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// A connection to a site of the manifest's `network`, made by Chita once the user agrees:
///
/// ```no_run
/// # use chita_ext_sdk::Connection;
/// let pulls = Connection::get("https://api.github.com/repos/o/r/pulls", "See its pull requests")
///     .header("accept", "application/vnd.github+json")
///     .signed_in()
///     .send();
/// ```
///
/// Chita asks from a command or a screen, where the user is doing something. From a column,
/// a panel or a header it connects only to sites the user always allows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use = "nothing is sent until `send`"]
pub struct Connection {
    pub url: String,
    pub reason: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub sign_in: bool,
}

/// What a site answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
    /// The site's, or 0 when no answer came to a request that changes something (not a `GET`):
    /// it may have been done all the same, and `text` says what went wrong.
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub text: String,
    /// Instead of `text`, when it isn't text.
    pub bytes: Vec<u8>,
}

impl Connection {
    /// Fetches `url`; `reason` is what the user reads before agreeing.
    pub fn get(url: impl Into<String>, reason: impl Into<String>) -> Self {
        Connection::new("GET", url, reason)
    }

    /// Sends `body` to `url`.
    pub fn post(
        url: impl Into<String>,
        body: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Connection::new("POST", url, reason).body(body)
    }

    /// With any method: GET, POST, PUT, PATCH or DELETE.
    pub fn new(
        method: impl Into<String>,
        url: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Connection {
            url: url.into(),
            reason: reason.into(),
            method: method.into(),
            ..Connection::default()
        }
    }

    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Signed in by Chita as the viewed repository's GitHub account.
    pub fn signed_in(mut self) -> Self {
        self.sign_in = true;
        self
    }

    /// Asks Chita: what the site answered, or why nothing was sent.
    pub fn send(self) -> Result<Response, String> {
        match ask(&Ask::Connect {
            url: self.url,
            reason: self.reason,
            method: self.method,
            headers: self.headers,
            body: self.body,
            sign_in: self.sign_in,
        }) {
            Answer::Response {
                status,
                headers,
                text,
                bytes,
            } => Ok(Response {
                status,
                headers,
                text,
                bytes,
            }),
            Answer::Refused { reason } => Err(reason),
            other => Err(format!("unexpected answer: {other:?}")),
        }
    }
}

impl Response {
    /// Whether the site did what was asked (a status of 200 to 299).
    pub fn succeeded(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// A header, by its lowercase name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The answer read as JSON.
    pub fn json<T: for<'de> Deserialize<'de>>(&self) -> Result<T, String> {
        serde_json::from_str(&self.text).map_err(|e| e.to_string())
    }
}

fn tool_output(answer: Answer) -> Result<ToolOutput, String> {
    match answer {
        Answer::Tool {
            status,
            stdout,
            stderr,
            bytes,
            truncated,
            hooks_not_run,
        } => Ok(ToolOutput {
            status,
            stdout,
            stderr,
            bytes,
            truncated,
            hooks_not_run,
        }),
        Answer::Refused { reason } => Err(reason),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Runs a tool from the manifest in the viewed folder, or says why not. Git runs in a folder
/// of it when `args` start with `-C` and the folder: `["-C", "lib", "log"]`.
pub fn run_tool(tool: &str, args: &[&str]) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::RunTool {
        tool: tool.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        raw: false,
        input: Vec::new(),
    }))
}

/// [`run_tool`], with `input` for the tool to read (a patch for `git apply --cached -`).
pub fn run_tool_with_input(tool: &str, args: &[&str], input: &[u8]) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::RunTool {
        tool: tool.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        raw: false,
        input: input.to_vec(),
    }))
}

/// [`run_tool`], with what the tool prints kept byte for byte in [`ToolOutput::bytes`] (a
/// file's contents from git, which needn't be text).
pub fn run_tool_bytes(tool: &str, args: &[&str]) -> Result<ToolOutput, String> {
    tool_output(ask(&Ask::RunTool {
        tool: tool.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        raw: true,
        input: Vec::new(),
    }))
}

/// Gives a call's result back to Chita (the entry points do this for you).
pub fn result(text: &str) {
    host::result(text);
}

pub fn result_json<T: Serialize>(value: &T) {
    if let Ok(text) = serde_json::to_string(value) {
        host::result(&text);
    }
}

/// Reads the JSON argument of an entry point.
pub fn argument<T: for<'de> Deserialize<'de> + Default>(json: &[u8]) -> T {
    // The language the user reads, for `tr` while this call is answered.
    #[derive(Deserialize)]
    struct Language {
        #[serde(default)]
        language: String,
    }
    l10n::set_language(
        &serde_json::from_slice::<Language>(json)
            .map(|l| l.language)
            .unwrap_or_default(),
    );
    serde_json::from_slice(json).unwrap_or_else(|e| {
        log(&format!("the argument couldn't be read: {e}"));
        T::default()
    })
}

// MARK: The ABI

/// The host's imports, and natively a stand-in for tests.
#[doc(hidden)]
pub mod host {
    #[cfg(target_arch = "wasm32")]
    mod imports {
        #[link(wasm_import_module = "chita")]
        unsafe extern "C" {
            pub fn log(ptr: *const u8, len: usize);
            pub fn ask(ptr: *const u8, len: usize) -> i32;
            pub fn take(out_ptr: *mut u8, out_cap: i32) -> i32;
            pub fn result(ptr: *const u8, len: usize);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn log(text: &str) {
        // SAFETY: the pointer and length describe `text`, which lives through the call.
        unsafe { imports::log(text.as_ptr(), text.len()) }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn ask(json: &[u8]) -> Vec<u8> {
        // SAFETY: the pointer and length describe `json`, which lives through the call.
        let length = unsafe { imports::ask(json.as_ptr(), json.len()) };
        let Ok(length) = usize::try_from(length) else {
            return b"{\"Refused\":{\"reason\":\"no answer\"}}".to_vec();
        };
        let mut answer = vec![0u8; length];
        // SAFETY: `answer` has `length` bytes for the host to fill.
        let taken = unsafe { imports::take(answer.as_mut_ptr(), length as i32) };
        if usize::try_from(taken) != Ok(length) {
            return b"{\"Refused\":{\"reason\":\"the answer couldn't be taken\"}}".to_vec();
        }
        answer
    }

    #[cfg(target_arch = "wasm32")]
    pub fn result(text: &str) {
        // SAFETY: the pointer and length describe `text`, which lives through the call.
        unsafe { imports::result(text.as_ptr(), text.len()) }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn log(text: &str) {
        super::testing::STATE.with(|s| s.borrow_mut().logged.push(text.to_owned()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn ask(json: &[u8]) -> Vec<u8> {
        let ask: super::Ask = match serde_json::from_slice(json) {
            Ok(ask) => ask,
            Err(e) => {
                return serde_json::to_vec(&super::Answer::Refused {
                    reason: e.to_string(),
                })
                .unwrap_or_default();
            }
        };
        let answer = super::testing::STATE.with(|s| {
            let mut state = s.borrow_mut();
            match state.answerer.as_mut() {
                Some(f) => f(&ask),
                None => super::Answer::Refused {
                    reason: "no answerer installed (testing::answer_with)".into(),
                },
            }
        });
        serde_json::to_vec(&answer).unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn result(text: &str) {
        super::testing::STATE.with(|s| s.borrow_mut().taken = Some(text.to_owned()));
    }
}

/// Natively: what stands in for Chita.
#[cfg(not(target_arch = "wasm32"))]
pub mod testing {
    use super::{Answer, Ask};
    use std::cell::RefCell;

    type Answerer = Box<dyn FnMut(&Ask) -> Answer>;

    #[derive(Default)]
    pub(crate) struct State {
        pub(crate) answerer: Option<Answerer>,
        pub(crate) logged: Vec<String>,
        pub(crate) taken: Option<String>,
    }

    thread_local! {
        pub(crate) static STATE: RefCell<State> = RefCell::new(State::default());
    }

    /// Installs what answers the extension's asks on this thread.
    pub fn answer_with(f: impl FnMut(&Ask) -> Answer + 'static) {
        STATE.with(|s| s.borrow_mut().answerer = Some(Box::new(f)));
    }

    /// What the extension logged so far on this thread.
    pub fn logged() -> Vec<String> {
        STATE.with(|s| s.borrow().logged.clone())
    }

    /// The last result given back on this thread, taking it.
    pub fn taken() -> Option<String> {
        STATE.with(|s| s.borrow_mut().taken.take())
    }
}

/// The argument buffer the host writes into: one, reused (an argument is read at the start
/// of the call it's for).
#[doc(hidden)]
pub mod memory {
    use std::cell::RefCell;

    thread_local! {
        static ARGUMENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    /// Room for `len` bytes; where the host should write them.
    pub fn alloc(len: usize) -> *mut u8 {
        ARGUMENT.with(|a| {
            let mut a = a.borrow_mut();
            a.clear();
            a.resize(len, 0);
            a.as_mut_ptr()
        })
    }

    /// The bytes the host wrote at `ptr`.
    ///
    /// # Safety
    /// `ptr` and `len` must describe memory the host wrote, from `alloc`.
    pub unsafe fn argument<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
        if ptr.is_null() || len == 0 {
            return &[];
        }
        // SAFETY: the caller's contract: `len` initialised bytes at `ptr`, untouched for the
        // call.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }

    /// Logs a panic instead of losing it (the host sees only a trap).
    pub fn install_panic_hook() {
        use std::sync::Once;
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            std::panic::set_hook(Box::new(|info| {
                super::log(&format!("the extension panicked: {info}"));
            }));
        });
    }
}

/// The entry points Chita calls, from plain functions:
///
/// ```ignore
/// chita_ext_sdk::extension! {
///     command: my_command,   // fn(CommandArgument) -> CommandResult
///     column: my_column,     // fn(ColumnArgument) -> Vec<String>
///     panel: my_panel,       // fn(PanelArgument) -> Panel
/// }
/// ```
///
/// With a context: `context: my_context` (fn(ContextArgument) -> Context) and
/// `screen: my_screen` (fn(ScreenArgument) -> Screen). Any may be left out when the
/// manifest doesn't contribute it. The functions need names other than the exports
/// (`command`, `column`, `panel`, `context`, `screen`).
#[macro_export]
macro_rules! extension {
    // With its translations: `strings = include_str!("../extension.json");` first, then the
    // entry points (see [`l10n`]).
    (strings = $strings:expr; $($kind:ident : $f:path),* $(,)?) => {
        /// Where the host puts a call's argument (before every call: the translations are
        /// kept from the first).
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: i32) -> *mut u8 {
            $crate::l10n::register($strings);
            $crate::memory::alloc(usize::try_from(len).unwrap_or(0))
        }
        /// Chita gives bytes as base64 to a module with this, and reads them so from it.
        #[unsafe(no_mangle)]
        pub extern "C" fn chita_base64() {
            $crate::accept_text_bytes();
        }
        $($crate::extension!(@one $kind $f);)*
    };
    ($($kind:ident : $f:path),* $(,)?) => {
        /// Where the host puts a call's argument.
        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: i32) -> *mut u8 {
            $crate::memory::alloc(usize::try_from(len).unwrap_or(0))
        }
        /// Chita gives bytes as base64 to a module with this, and reads them so from it.
        #[unsafe(no_mangle)]
        pub extern "C" fn chita_base64() {
            $crate::accept_text_bytes();
        }
        $($crate::extension!(@one $kind $f);)*
    };
    (@one command $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn command(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::CommandArgument = $crate::argument(json);
            let result: $crate::CommandResult = $f(argument);
            $crate::result_json(&result);
        }
    };
    (@one column $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn column(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::ColumnArgument = $crate::argument(json);
            let texts: Vec<String> = $f(argument);
            $crate::result_json(&texts);
        }
    };
    (@one cells $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`. A column answered with
        // cells (a symbol, a colour, dimmed) instead of plain texts.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn column(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::ColumnArgument = $crate::argument(json);
            let cells: Vec<$crate::ColumnCell> = $f(argument);
            $crate::result_json(&cells);
        }
    };
    (@one panel $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn panel(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::PanelArgument = $crate::argument(json);
            let panel: $crate::Panel = $f(argument);
            $crate::result_json(&panel);
        }
    };
    (@one context $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn context(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::ContextArgument = $crate::argument(json);
            let context: $crate::Context = $f(argument);
            $crate::result_json(&context);
        }
    };
    // What takes long to know about a folder ([`Context::later`]), and what came of it.
    (@one later $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn later(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::ContextArgument = $crate::argument(json);
            let found: String = $f(argument);
            $crate::result(&found);
        }
    };
    (@one learn $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn learn(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::LearnArgument = $crate::argument(json);
            $f(argument);
        }
    };
    (@one highlight $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`. The runs go back as they
        // are (already JSON), not as a JSON string.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn highlight(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::HighlightArgument = $crate::argument(json);
            let runs: Option<String> = $f(argument);
            if let Some(runs) = runs {
                $crate::result(&runs);
            }
        }
    };
    (@one screen $f:path) => {
        // The ABI: the host passes what it wrote through `alloc`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        #[unsafe(no_mangle)]
        pub extern "C" fn screen(ptr: *const u8, len: usize) {
            $crate::memory::install_panic_hook();
            // SAFETY: the host wrote `len` bytes at `ptr`, which came from `alloc`.
            let json = unsafe { $crate::memory::argument(ptr, len) };
            let argument: $crate::ScreenArgument = $crate::argument(json);
            let screen: $crate::Screen = $f(argument);
            $crate::result_json(&screen);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::{Prompt, base64};

    #[test]
    fn bytes_are_given_in_base64_with_padding() {
        let cases: [(&[u8], &str); 6] = [
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
            (&[0, 255, 254], "AP/+"),
        ];
        for (bytes, text) in cases {
            assert_eq!(base64(bytes), text);
            assert_eq!(super::from_base64(text).as_deref(), Some(bytes));
        }
        for bad in ["Zg=", "Zg===", "Z===", "Zg==Zm9v", "Zm9v!"] {
            assert_eq!(super::from_base64(bad), None, "{bad}");
        }
        // Read either way, whichever Chita this runs in.
        for json in [
            r#"{"File":{"contents":[104,105]}}"#,
            r#"{"File":{"contents":"aGk="}}"#,
        ] {
            assert_eq!(
                serde_json::from_str::<super::Answer>(json).unwrap(),
                super::Answer::File {
                    contents: b"hi".to_vec()
                }
            );
        }
        let asked = Prompt::confirm("Undo?", "It goes back.", "Undo").destructive();
        let json = serde_json::to_value(&asked).unwrap();
        assert_eq!(
            (json["confirm"].as_bool(), json["destructive"].as_bool()),
            (Some(true), Some(true))
        );
        let line = serde_json::to_value(Prompt::line("a", "b", "c")).unwrap();
        assert!(line.get("confirm").is_none() && line.get("optional").is_none());
        let optional = serde_json::to_value(Prompt::line("a", "b", "c").optional()).unwrap();
        assert_eq!(optional["optional"].as_bool(), Some(true));
    }

    #[test]
    fn connections_are_asked_for_and_read() {
        use crate::{Answer, Ask, Connection};
        crate::testing::answer_with(|ask| match ask {
            Ask::Connect {
                url,
                reason,
                method,
                headers,
                body,
                sign_in,
            } if reason == "Post it" => {
                assert_eq!(
                    (url.as_str(), method.as_str(), body.as_str(), *sign_in),
                    ("https://x.com/a", "POST", "{}", true)
                );
                assert_eq!(headers[0].0, "accept");
                Answer::Response {
                    status: 201,
                    headers: vec![("etag".into(), "e".into())],
                    text: "[1,2]".into(),
                    bytes: vec![],
                }
            }
            _ => Answer::Refused {
                reason: "no".into(),
            },
        });
        let made = Connection::post("https://x.com/a", "{}", "Post it")
            .header("accept", "application/json")
            .signed_in()
            .send()
            .unwrap();
        assert!(made.succeeded());
        assert_eq!(made.header("etag"), Some("e"));
        assert_eq!(made.json::<Vec<u8>>().unwrap(), [1, 2]);
        assert_eq!(
            Connection::get("https://x.com/a", "See it").send(),
            Err("no".to_owned())
        );
        // What isn't said isn't sent.
        let json = serde_json::to_string(&Ask::Connect {
            url: "u".into(),
            reason: "r".into(),
            method: String::new(),
            headers: vec![],
            body: String::new(),
            sign_in: false,
        })
        .unwrap();
        assert_eq!(json, r#"{"Connect":{"url":"u","reason":"r"}}"#);
    }

    #[test]
    fn text_is_translated_from_the_manifest_with_its_placeholders_filled() {
        use crate::l10n;
        l10n::register(
            r#"{"id":"x","strings":{"it":{"Fetch":"Recupera","{count} ahead of {upstream}":"{count} avanti rispetto a {upstream}","Open":"Apri","issues|Open":"Aperte","issues|{count} open":"{count} aperte"},"pt":{"Fetch":"Buscar"}}}"#,
        );
        l10n::set_language("");
        assert_eq!(crate::tr("Fetch"), "Fetch");
        l10n::set_language("it");
        assert_eq!(crate::tr("Fetch"), "Recupera");
        assert_eq!(
            crate::tr_with(
                "{count} ahead of {upstream}",
                &[("count", "3"), ("upstream", "origin/{main}")]
            ),
            "3 avanti rispetto a origin/{main}"
        );
        assert_eq!(crate::tr("Pull"), "Pull");
        // The same English said two ways, told apart by what it's about.
        assert_eq!(crate::tr("Open"), "Apri");
        assert_eq!(crate::tr_in("issues", "Open"), "Aperte");
        assert_eq!(crate::tr_in("pull requests", "Open"), "Open");
        assert_eq!(
            crate::tr_in_with("issues", "{count} open", &[("count", "2")]),
            "2 aperte"
        );
        l10n::set_language("");
        assert_eq!(crate::tr_in("issues", "Open"), "Open");
        l10n::set_language("it");
        // A regional language falls back to its base language, then English.
        l10n::set_language("pt-BR");
        assert_eq!(crate::tr("Fetch"), "Buscar");
        l10n::set_language("de");
        assert_eq!(crate::tr("Fetch"), "Fetch");
        assert_eq!(l10n::placeholders("{b} and {a}, {b}"), vec!["a", "b", "b"]);
        assert_eq!(
            l10n::fill("{a} {missing} {", &[("a", "1")]),
            "1 {missing} {"
        );
        // Each call says its language.
        let _: crate::ContextArgument = crate::argument(br#"{"context":"c","language":"it"}"#);
        assert_eq!(l10n::language(), "it");
        l10n::set_language("");
    }

    use super::*;

    #[test]
    fn asks_go_to_the_answerer_and_results_are_kept() {
        testing::answer_with(|ask| match ask {
            Ask::ReadFile { path, .. } if path == "a" => Answer::File {
                contents: b"hi".to_vec(),
            },
            Ask::RunTool { tool, args, .. } => Answer::Tool {
                status: 0,
                stdout: format!("{tool} {}", args.join(" ")),
                stderr: String::new(),
                bytes: Vec::new(),
                truncated: false,
                hooks_not_run: Vec::new(),
            },
            _ => Answer::Refused {
                reason: "no".into(),
            },
        });
        assert_eq!(read_file("a"), Ok(b"hi".to_vec()));
        assert_eq!(read_file("b"), Err("no".into()));
        assert_eq!(list_folder("x"), Err("no".into()));
        assert_eq!(
            run_tool("git", &["status"]).map(|o| o.stdout),
            Ok("git status".into())
        );
        log("one");
        assert_eq!(testing::logged(), vec!["one"]);
        result_json(&CommandResult::message("done"));
        assert_eq!(testing::taken().as_deref(), Some(r#"{"message":"done"}"#));
        assert_eq!(testing::taken(), None);
    }

    #[test]
    fn the_argument_buffer_is_reused() {
        let p = memory::alloc(3);
        // SAFETY: three bytes were just allocated at `p`.
        unsafe {
            p.copy_from(b"abc".as_ptr(), 3);
            assert_eq!(memory::argument(p, 3), b"abc");
        }
        let q = memory::alloc(5);
        // SAFETY: `q` has five bytes.
        unsafe {
            assert_eq!(memory::argument(q, 5), &[0; 5]);
            assert!(memory::argument(std::ptr::null(), 5).is_empty());
        }
        let a: CommandArgument = argument(br#"{"command":"c","selection":["/x"]}"#);
        assert_eq!(a.command, "c");
        assert_eq!(a.selection, vec!["/x"]);
        let bad: CommandArgument = argument(b"nope");
        assert_eq!(bad, CommandArgument::default());
    }
}

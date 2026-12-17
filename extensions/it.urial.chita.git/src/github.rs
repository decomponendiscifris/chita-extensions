//! GitHub, GitLab and Bitbucket, through Chita: the requests (each one Chita may ask the
//! user about), what they answer, and why one didn't work. Chita signs in; this never sees a
//! token. Requests are written as GitHub's; [`crate::forge`] makes GitLab's and Bitbucket's
//! of them, and makes their answers GitHub's.

use chita_ext_sdk::{CommandResult, Connection, tr, tr_with};
use serde::Deserialize;
use std::cell::RefCell;

/// What a repository's site is like: GitHub's API (github.com, GitHub Enterprise Server),
/// GitLab's (gitlab.com, GitLab Self-Managed), Bitbucket's, or Gitea's (Gitea, Forgejo,
/// Codeberg).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    GitHub,
    GitLab,
    Bitbucket,
    Gitea,
}

impl Site {
    /// Where git fetches a pull request's commits from on the server, when it has them
    /// (Bitbucket has none: a fork's branch isn't the repository's).
    pub fn pull_ref(self, number: u64) -> Option<String> {
        match self {
            Site::GitHub | Site::Gitea => Some(format!("pull/{number}/head")),
            Site::GitLab => Some(format!("merge-requests/{number}/head")),
            Site::Bitbucket => None,
        }
    }

    fn from_word(word: &str) -> Option<Site> {
        match word {
            "github" => Some(Site::GitHub),
            "gitlab" => Some(Site::GitLab),
            "gitea" => Some(Site::Gitea),
            _ => None,
        }
    }
}

/// The sites Chita knows: where their repositories are and what they're like.
const SITES: [(&str, Site); 4] = [
    ("github.com", Site::GitHub),
    ("gitlab.com", Site::GitLab),
    ("bitbucket.org", Site::Bitbucket),
    ("codeberg.org", Site::Gitea),
];

thread_local! {
    /// The servers the user added in Settings › Accounts, once asked, until [`forget`].
    static SERVERS: RefCell<Option<Vec<(String, Site)>>> = const { RefCell::new(None) };
}

/// The servers the user added (GitHub Enterprise Server, GitLab Self-Managed, Gitea,
/// Forgejo): their hosts and what they run. None when Chita doesn't say.
fn servers() -> Vec<(String, Site)> {
    SERVERS.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                chita_ext_sdk::servers()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|s| Some((s.host, Site::from_word(&s.api)?)))
                    .collect()
            })
            .clone()
    })
}

/// A repository on GitHub, GitLab, Bitbucket, Codeberg or a server the user added, as one
/// of the viewed repository's remotes names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub remote: String,
    /// Its owner: on GitLab, the groups it's in ("group/sub").
    pub owner: String,
    pub name: String,
    pub site: Site,
    /// Where it is: "github.com", or a server's host, with its port and the path it's under.
    pub host: String,
}

impl Repository {
    /// "owner/name".
    pub fn full(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// The site's name, as the user reads it: a server's is its host.
    pub fn site_name(&self) -> String {
        match (self.site, self.host.as_str()) {
            (Site::GitHub, "github.com") => "GitHub".into(),
            (Site::GitLab, "gitlab.com") => "GitLab".into(),
            (Site::Bitbucket, _) => "Bitbucket".into(),
            (Site::Gitea, "codeberg.org") => "Codeberg".into(),
            (_, host) => host.to_owned(),
        }
    }

    /// Whether it's on github.com itself: what only github.com has.
    pub fn on_github(&self) -> bool {
        self.site == Site::GitHub && self.host == "github.com"
    }

    /// The host of its site's API, which Chita signs in to.
    pub fn api_host(&self) -> String {
        match self.host.as_str() {
            "github.com" => "api.github.com".into(),
            "bitbucket.org" => "api.bitbucket.org".into(),
            host => host.to_owned(),
        }
    }

    /// Where its API is: what a request's path follows.
    pub fn api_root(&self) -> String {
        let full = self.full();
        match self.site {
            Site::GitHub if self.on_github() => format!("https://api.github.com/repos/{full}/"),
            Site::GitHub => format!("https://{}/api/v3/repos/{full}/", self.host),
            Site::GitLab => format!(
                "https://{}/api/v4/projects/{}/",
                self.host,
                full.replace('/', "%2F")
            ),
            Site::Bitbucket => format!("https://api.bitbucket.org/2.0/repositories/{full}/"),
            Site::Gitea => format!("https://{}/api/v1/repos/{full}/", self.host),
        }
    }

    /// Where its site's API starts, for what's the account's rather than the repository's
    /// (notifications, search): GitHub's only.
    pub fn api_base(&self) -> Option<String> {
        match self.site {
            Site::GitHub if self.on_github() => Some("https://api.github.com/".into()),
            Site::GitHub => Some(format!("https://{}/api/v3/", self.host)),
            _ => None,
        }
    }

    /// The action opening one of its pull requests (`issue`: one of its issues) on the
    /// site, at an address Chita checks is this repository's.
    pub fn open_action(&self, number: u64, issue: bool) -> chita_ext_sdk::Action {
        let title = tr_with("Open on {site}", &[("site", &self.site_name())]);
        let full = self.full();
        if self.on_github() {
            return if issue {
                chita_ext_sdk::Action::open_issue(&full, number, title)
            } else {
                chita_ext_sdk::Action::open_pull_request(&full, number, title)
            };
        }
        let kind = match (self.site, issue) {
            (_, true) => "issues",
            (Site::GitHub, false) => "pull",
            (Site::GitLab, false) => "merge_requests",
            (Site::Bitbucket, false) => "pullrequests",
            (Site::Gitea, false) => "pulls",
        };
        chita_ext_sdk::Action::new(
            format!(
                "{}{}/{full}/{kind}/{number}",
                chita_ext_sdk::OPEN_ON_GITHUB,
                self.host
            ),
            title,
        )
    }

    /// The action opening the release of `tag` on the site (GitHub's, or a GitHub
    /// Enterprise Server's), at an address Chita checks is this repository's.
    pub fn release_action(&self, tag: &str) -> chita_ext_sdk::Action {
        let title = tr_with("Open on {site}", &[("site", &self.site_name())]);
        if self.on_github() {
            return chita_ext_sdk::Action::open_release(&self.full(), tag, title);
        }
        chita_ext_sdk::Action::new(
            format!(
                "{}{}/{}/releases/{tag}",
                chita_ext_sdk::OPEN_ON_GITHUB,
                self.host,
                self.full()
            ),
            title,
        )
    }

    /// The ones `git config --get-regexp '^remote\..*\.url$'` names, in its order.
    pub fn list(settings: &str) -> Vec<Repository> {
        let servers = servers();
        settings
            .lines()
            .filter_map(|line| {
                let (key, url) = line.split_once(' ')?;
                let remote = key.strip_prefix("remote.")?.strip_suffix(".url")?;
                let (site, host, owner, name) = address(url.trim(), &servers)?;
                Some(Repository {
                    remote: remote.to_owned(),
                    owner,
                    name,
                    site,
                    host,
                })
            })
            .collect()
    }

    /// The one whose pull requests are shown: the one a fork came from (`upstream`), else
    /// `origin`, else the first.
    pub fn main(list: &[Repository]) -> Option<&Repository> {
        ["upstream", "origin"]
            .iter()
            .find_map(|name| list.iter().find(|r| r.remote == *name))
            .or(list.first())
    }
}

/// Where a remote's address leads: the host (lowercase), the port it names but for ssh's
/// (which says nothing of where the site's pages are), whether it's an ssh address, and the
/// path.
struct Place<'a> {
    host: String,
    port: Option<u16>,
    ssh: bool,
    path: &'a str,
}

/// [`Place`] of an address: `[user@]host:path` as ssh writes it,
/// `ssh://[user@]host[:port]/path`, or `https://[user@]host[:port]/path` (`http://` too: the
/// API is asked over HTTPS all the same).
fn place(url: &str) -> Option<Place<'_>> {
    let plain_user = |user: &str| {
        !user.is_empty()
            && user.len() <= 64
            && user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    let (host, port, ssh, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            let ssh = scheme.eq_ignore_ascii_case("ssh");
            if !ssh && !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http")
            {
                return None;
            }
            let (authority, path) = rest.split_once('/')?;
            // A user, or a user and a token written into an HTTPS address.
            let host = match authority.rsplit_once('@') {
                Some((user, host)) if ssh => plain_user(user).then_some(host)?,
                Some((_, host)) => host,
                None => authority,
            };
            let (host, port) = match host.split_once(':') {
                Some((host, port)) => {
                    let digits = port.bytes().all(|b| b.is_ascii_digit());
                    (host, Some(port.parse::<u16>().ok().filter(|_| digits)?))
                }
                None => (host, None),
            };
            let own = scheme.eq_ignore_ascii_case("https") && port == Some(443);
            (host, port.filter(|_| !ssh && !own), ssh, path)
        }
        None => {
            let (place, path) = url.split_once(':')?;
            if place.contains('/') {
                return None;
            }
            let host = match place.split_once('@') {
                Some((user, host)) => plain_user(user).then_some(host)?,
                None => place,
            };
            (host, None, true, path)
        }
    };
    let named = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    named.then(|| Place {
        host: host.to_ascii_lowercase(),
        port,
        ssh,
        path,
    })
}

impl<'a> Place<'a> {
    /// The path it has on `server`, as Chita names one (`git.example.com:8443/gitlab`), when
    /// it's there: with ssh neither the port nor what the server's under is in the address.
    fn on(&self, server: &str) -> Option<&'a str> {
        let (authority, under) = match server.split_once('/') {
            Some((authority, under)) => (authority, Some(under)),
            None => (server, None),
        };
        let (name, port) = match authority.split_once(':') {
            Some((name, port)) => (name, port.parse::<u16>().ok()),
            None => (authority, None),
        };
        if !name.eq_ignore_ascii_case(&self.host) || !self.ssh && port != self.port {
            return None;
        }
        match under {
            Some(under) if !self.ssh => self.path.strip_prefix(under)?.strip_prefix('/'),
            _ => Some(self.path),
        }
    }
}

/// The site, host, owner and name of a repository on a site Chita knows or one of
/// `servers`, from a remote's address (see [`place`]).
fn address(url: &str, servers: &[(String, Site)]) -> Option<(Site, String, String, String)> {
    let place = place(url)?;
    let known = SITES.iter().find(|(h, _)| *h == place.host);
    let (host, site, path) = match known {
        Some((_, site)) if place.port.is_none() => (place.host, *site, place.path),
        Some(_) => return None,
        None => {
            // Of two at one name, the one its path is of; the first with nothing to tell.
            let found = servers
                .iter()
                .filter_map(|(server, site)| Some((server.clone(), *site, place.on(server)?)));
            found.reduce(|a, b| if b.2.len() < a.2.len() { b } else { a })?
        }
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    let allowed = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    // GitLab's own pages under a project start with "-"; an owner or a group never starts
    // with a dot, a name may (`.github`), but is never `.` or `..`.
    let plain = |s: &&str| !s.is_empty() && !s.starts_with(['.', '-']) && allowed(s);
    let shaped = match site {
        Site::GitLab => (2..=20).contains(&parts.len()),
        _ => parts.len() == 2,
    };
    let (name, owner) = parts.split_last()?;
    let named =
        !name.is_empty() && !name.starts_with('-') && !matches!(*name, "." | "..") && allowed(name);
    (shaped && named && owner.iter().all(plain))
        .then(|| (site, host, owner.join("/"), (*name).to_owned()))
}

/// Why GitHub didn't do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Nothing was sent: the user's choice, no connection. Chita's words.
    NotSent(String),
    /// No answer came to something sent: whether it was done isn't known. Chita's words.
    Unknown(String),
    /// Part of it was done: what was, and why the rest wasn't.
    Partly(String),
    /// It knows no such repository (or pull request) for the account signed in as.
    NotFound,
    /// It shows this only to someone signed in, or didn't take the token Chita has.
    SignIn,
    /// Too many requests for now.
    Limited,
    /// Anything else: GitHub's words.
    Said(String),
}

impl Failure {
    /// What the site answered.
    pub fn answer(connection: Connection) -> Result<chita_ext_sdk::Response, Failure> {
        let response = connection.send().map_err(Failure::NotSent)?;
        if response.status == 0 {
            return Err(Failure::Unknown(response.text));
        }
        Ok(response)
    }

    /// In words.
    pub fn text(&self, repository: &Repository, login: Option<&str>) -> String {
        let site = repository.site_name();
        let site = site.as_str();
        match self {
            // The account's own, without the permission: where to give it.
            Failure::NotSent(why) if why.contains("account_wide") => tr(
                "Allow \u{201C}Your account\u{2019}s pull requests and notifications\u{201D} for Git in Settings \u{203A} Extensions first.",
            ),
            Failure::NotSent(why) | Failure::Partly(why) | Failure::Said(why) => why.clone(),
            Failure::Unknown(why) => format!(
                "{}\n\n{why}",
                tr_with(
                    "It may have been done all the same: look on {site} before you try again.",
                    &[("site", site)],
                )
            ),
            Failure::NotFound => match login {
                Some(login) => tr_with(
                    "{site} doesn\u{2019}t show {repository} to {account}.",
                    &[
                        ("site", site),
                        ("repository", &repository.full()),
                        ("account", login),
                    ],
                ),
                None => tr_with(
                    "{site} doesn\u{2019}t show {repository} without signing in.",
                    &[("site", site), ("repository", &repository.full())],
                ),
            },
            Failure::SignIn => match login {
                Some(_) => tr_with(
                    "{site} didn\u{2019}t accept the token Chita has. Check it in Settings \u{203A} Accounts.",
                    &[("site", site)],
                ),
                None => tr_with(
                    "{site} shows this only to someone signed in: add your token in Settings \u{203A} Accounts.",
                    &[("site", site)],
                ),
            },
            Failure::Limited => tr_with(
                "{site} answers no more requests for now. Try again in a while.",
                &[("site", site)],
            ),
        }
    }
}

/// GitHub, about one repository.
pub struct Hub {
    pub repository: Repository,
    /// The account Chita signs in as here, when it knows one.
    pub login: Option<String>,
}

thread_local! {
    /// What GitHub answered, by address, until the screen is read again: the files of a
    /// pull request are asked once, not again for each one selected.
    static KEPT: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// How many answers are kept.
const KEEP: usize = 40;

/// Forgets what GitHub, GitLab and Bitbucket answered.
pub fn forget() {
    KEPT.with(|k| k.borrow_mut().clear());
    SERVERS.with(|s| s.borrow_mut().take());
    crate::forge::forget();
}

/// How many are asked at once, the most GitHub gives.
const PAGE: usize = 100;
/// How many pages of a list are read.
const PAGES: usize = 3;

impl Hub {
    /// The repository viewed, when one of its remotes is on GitHub, GitLab or Bitbucket.
    pub fn here() -> Option<Hub> {
        let settings = crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"]).ok()?;
        let repository = Repository::main(&Repository::list(&settings))?.clone();
        Some(Hub::of(repository))
    }

    /// One repository, signed in as whom Chita signs in as there: the repository's GitHub
    /// account on github.com, elsewhere the token the user gave Chita, if any.
    fn of(repository: Repository) -> Hub {
        let login = if repository.on_github() {
            chita_ext_sdk::accounts()
                .ok()
                .and_then(|list| list.into_iter().find(|a| a.current))
                .map(|a| a.login)
        } else {
            chita_ext_sdk::site_account(&repository.api_host())
                .ok()
                .flatten()
                .map(|a| a.login)
        };
        Hub { repository, login }
    }

    /// The repository viewed, when one of its remotes is on GitHub (github.com or GitHub
    /// Enterprise Server): for what only GitHub has (releases).
    pub fn github() -> Option<Hub> {
        let settings = crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"]).ok()?;
        let list: Vec<Repository> = Repository::list(&settings)
            .into_iter()
            .filter(|r| r.site == Site::GitHub)
            .collect();
        Some(Hub::of(Repository::main(&list)?.clone()))
    }

    /// The repository viewed, when one of its remotes is on a site with issues (all but
    /// Bitbucket, whose issues aren't read from here).
    pub fn with_issues() -> Option<Hub> {
        let settings = crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"]).ok()?;
        let list: Vec<Repository> = Repository::list(&settings)
            .into_iter()
            .filter(|r| r.site != Site::Bitbucket)
            .collect();
        Some(Hub::of(Repository::main(&list)?.clone()))
    }

    /// The site's name.
    pub fn site(&self) -> String {
        self.repository.site_name()
    }

    /// Sends a request about the repository (`path`: "pulls/3"; `body`: JSON, or empty);
    /// its answer.
    pub fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
        reason: String,
    ) -> Result<String, Failure> {
        if self.repository.site != Site::GitHub {
            return crate::forge::send(self, method, path, body, reason);
        }
        self.send_to(
            method,
            format!("{}{path}", self.repository.api_root()),
            body,
            reason,
        )
    }

    /// Sends a request to `url` on the repository's site as it is, signed in when there's
    /// an account (`body`: JSON, or empty); its answer.
    pub fn send_to(
        &self,
        method: &str,
        url: String,
        body: &str,
        reason: String,
    ) -> Result<String, Failure> {
        let mut connection = Connection::new(method, url, reason)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .body(body);
        if !body.is_empty() {
            connection = connection.header("content-type", "application/json");
        }
        // What's public is read without an account too.
        if self.login.is_some() {
            connection = connection.signed_in();
        }
        let response = Failure::answer(connection)?;
        if response.succeeded() {
            return Ok(response.text);
        }
        let limited = response.status == 429
            || (response.status == 403 && response.header("x-ratelimit-remaining") == Some("0"));
        Err(if limited {
            Failure::Limited
        } else if response.status == 401 {
            // A token it didn't take ("Bad credentials"): where to look at it.
            Failure::SignIn
        } else if response.status == 404 {
            Failure::NotFound
        } else {
            Failure::Said(said(response.status, &response.text))
        })
    }

    /// Gets something, kept until [`forget`].
    pub fn get<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        reason: &str,
    ) -> Result<T, Failure> {
        let key = format!("{} {path}", self.repository.full());
        let kept = KEPT.with(|k| {
            k.borrow()
                .iter()
                .find(|(p, _)| *p == key)
                .map(|(_, text)| text.clone())
        });
        let text = match kept {
            Some(text) => text,
            None => {
                let text = self.send("GET", path, "", reason.to_owned())?;
                KEPT.with(|k| {
                    let mut kept = k.borrow_mut();
                    kept.insert(0, (key, text.clone()));
                    kept.truncate(KEEP);
                });
                text
            }
        };
        serde_json::from_str(&text).map_err(|e| Failure::Said(e.to_string()))
    }

    /// Gets a list, page after page; whether there's more than was read.
    pub fn get_all<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        reason: &str,
    ) -> Result<(Vec<T>, bool), Failure> {
        let mut all = Vec::new();
        for page in 1..=PAGES {
            let list: Vec<T> = self.get(&format!("{path}?per_page={PAGE}&page={page}"), reason)?;
            let last = list.len() < PAGE;
            all.extend(list);
            if last {
                return Ok((all, false));
            }
        }
        Ok((all, true))
    }

    /// What a request that changes something answered, or the alert saying why it didn't.
    pub fn change(
        &self,
        method: &str,
        path: &str,
        body: &serde_json::Value,
        reason: String,
    ) -> Result<String, Box<CommandResult>> {
        // Spread over lines: the user reads it before it goes.
        let body = if body.is_null() {
            String::new()
        } else {
            serde_json::to_string_pretty(body).unwrap_or_default()
        };
        self.send(method, path, &body, reason)
            .map_err(|f| self.alert(&f))
    }

    /// The alert saying why something wasn't done.
    pub fn alert(&self, failure: &Failure) -> Box<CommandResult> {
        let headline = match failure {
            Failure::NotSent(_) => tr("Nothing was sent"),
            Failure::Unknown(_) => tr_with(
                "{site} didn\u{2019}t answer",
                &[("site", &self.repository.site_name())],
            ),
            Failure::Partly(_) => tr("Only part of it was done"),
            _ => tr_with(
                "{site} didn\u{2019}t accept it",
                &[("site", &self.repository.site_name())],
            ),
        };
        Box::new(CommandResult {
            headline: Some(headline),
            ..CommandResult::message(failure.text(&self.repository, self.login.as_deref()))
        })
    }
}

/// What GitHub said about a request it refused.
pub(crate) fn said(status: u16, text: &str) -> String {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Answer {
        message: String,
        errors: Vec<serde_json::Value>,
    }
    let answer: Answer = serde_json::from_str(text).unwrap_or_default();
    let mut words: Vec<String> = answer
        .errors
        .iter()
        .filter_map(|e| e.as_str().or_else(|| e["message"].as_str()))
        .map(str::to_owned)
        .collect();
    if words.is_empty() && !answer.message.is_empty() {
        words.push(answer.message);
    }
    if words.is_empty() {
        answered("GitHub", status)
    } else {
        words.join("\n")
    }
}

/// "GitHub answered 500.", for an answer with nothing to read.
pub(crate) fn answered(site: &str, status: u16) -> String {
    tr_with(
        "{site} answered {status}.",
        &[("site", site), ("status", &status.to_string())],
    )
}

/// Seconds since 1970, from an RFC 3339 time: GitHub's "2026-12-10T10:28:51Z", Gitea's
/// "2026-12-10T11:28:51+01:00", GitLab's "2026-12-10T10:28:51.123Z" (fractions of a second
/// left out, a time without a zone taken as UTC); 0 for anything else.
pub fn seconds(text: &str) -> i64 {
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let read = || -> Option<i64> {
        let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
        let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
        if !(1..=12).contains(&month)
            || !matches!(text.as_bytes().get(10), Some(b'T' | b't' | b' '))
        {
            return None;
        }
        // What follows the seconds: a fraction, then the zone.
        let mut zone = &text[19..];
        if let Some(fraction) = zone.strip_prefix('.') {
            let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            zone = &fraction[digits..];
        }
        let offset = match zone {
            "" | "Z" | "z" => 0,
            _ => {
                let sign = match zone.as_bytes()[0] {
                    b'+' => 1,
                    b'-' => -1,
                    _ => return None,
                };
                let rest = &zone[1..];
                let (hours, minutes) = match rest.len() {
                    5 if rest.as_bytes()[2] == b':' => (rest.get(..2)?, rest.get(3..)?),
                    4 => (rest.get(..2)?, rest.get(2..)?),
                    2 => (rest, "00"),
                    _ => return None,
                };
                let plain = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
                if !plain(hours) || !plain(minutes) {
                    return None;
                }
                let (hours, minutes): (i64, i64) = (hours.parse().ok()?, minutes.parse().ok()?);
                sign * (hours * 3600 + minutes * 60)
            }
        };
        // The days since 1970 of a date (years start in March, so a leap day ends one).
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let of_era = year.rem_euclid(400);
        let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
        // Local time is UTC plus the offset.
        Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
    };
    read().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_on_github() {
        let list = Repository::list(
            "remote.origin.url git@github.com:me/fork.git\n\
             remote.lab.url https://gitlab.com/a/b/c\n\
             remote.bit.url git@bitbucket.org:team/app.git\n\
             remote.bad.url https://gitlab.com/a/-/b\n\
             remote.up.stream.url https://someone@GitHub.com/them/it\n\
             remote.odd.url https://github.com.evil.example/a/b\n\
             remote.deep.url https://github.com/a/b/c\n\
             remote.ssh.url ssh://git@github.com/x/y.z/\n",
        );
        let names: Vec<String> = list
            .iter()
            .map(|r| format!("{} {} {}", r.remote, r.site_name(), r.full()))
            .collect();
        assert_eq!(
            names,
            [
                "origin GitHub me/fork",
                "lab GitLab a/b/c",
                "bit Bitbucket team/app",
                "up.stream GitHub them/it",
                "ssh GitHub x/y.z"
            ]
        );
        assert_eq!(list[1].owner, "a/b");
        assert_eq!(Repository::main(&list).unwrap().full(), "me/fork");
        let mut forked = list.clone();
        forked[4].remote = "upstream".into();
        assert_eq!(Repository::main(&forked).unwrap().full(), "x/y.z");
        assert_eq!(Repository::main(&[]), None);
    }

    #[test]
    fn self_hosted_addresses() {
        let servers = [
            ("gitlab.example.com".to_owned(), Site::GitLab),
            ("gitea.example.com".to_owned(), Site::Gitea),
            ("example.org".to_owned(), Site::GitLab),
            ("host.example.com:8443/gitlab".to_owned(), Site::GitLab),
        ];
        let read = |url: &str| {
            address(url, &servers)
                .map(|(site, host, owner, name)| format!("{site:?} {host} {owner} {name}"))
        };
        for (url, found) in [
            // ssh on a port of its own, and a user other than git.
            (
                "ssh://git@gitlab.example.com:2222/infra/site.git",
                "GitLab gitlab.example.com infra site",
            ),
            (
                "gitea@gitea.example.com:ann/tool.git",
                "Gitea gitea.example.com ann tool",
            ),
            (
                "ssh://gitea@Gitea.Example.com/ann/tool",
                "Gitea gitea.example.com ann tool",
            ),
            // The host as anyone writes it.
            ("git@GitHub.com:o/r.git", "GitHub github.com o r"),
            ("ssh://git@github.com:22/o/r.git", "GitHub github.com o r"),
            // HTTP remotes, and HTTPS ones with a token written in.
            (
                "http://gitlab.example.com/infra/site.git",
                "GitLab gitlab.example.com infra site",
            ),
            (
                "https://me:secret@gitea.example.com/ann/tool.git",
                "Gitea gitea.example.com ann tool",
            ),
            // A name starting with a dot.
            (
                "git@github.com:acme/.github.git",
                "GitHub github.com acme .github",
            ),
            (
                "https://codeberg.org/ann/.profile",
                "Gitea codeberg.org ann .profile",
            ),
            ("https://github.com/o/r.git/", "GitHub github.com o r"),
            (
                "git@gitlab.com:group/sub/proj.git",
                "GitLab gitlab.com group/sub proj",
            ),
            (
                "https://host.example.com:8443/gitlab/infra/sub/site.git",
                "GitLab host.example.com:8443/gitlab infra/sub site",
            ),
            (
                "git@host.example.com:infra/site.git",
                "GitLab host.example.com:8443/gitlab infra site",
            ),
            // The path is groups on a server that's a host alone.
            (
                "https://example.org/gitlab/infra/site.git",
                "GitLab example.org gitlab/infra site",
            ),
        ] {
            assert_eq!(read(url).as_deref(), Some(found), "{url}");
        }
        for bad in [
            "https://gitlab.example.com:8443/infra/site.git",
            "https://host.example.com:8443/infra/site.git",
            "https://host.example.com/gitlab/infra/site.git",
            "https://github.com:8443/o/r.git",
            "https://github.com/a/..",
            "https://github.com/a/.",
            "https://github.com/a/.git",
            "https://github.com/.a/b",
            "https://github.com/-a/b",
            "https://github.com/a/-b",
            "ftp://github.com/a/b",
            "file:///github.com/a/b",
            "/srv/github.com:a/b",
            "a b@github.com:o/r",
            "ssh://git@github.com:x/o/r",
            "git@github.com.evil.example:o/r",
            "git@unknown.example:o/r",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn dates() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), 0);
        assert_eq!(seconds("2000-02-29T12:30:15Z"), 951_827_415);
        assert_eq!(seconds("2026-12-10T10:28:51Z"), 1_796_898_531);
        for bad in [
            "",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2026-12-10",
            "2026-12-10T10:28:51+2",
            "2026-12-10T10:28:51.Z",
            "2026-12-10T10:28:51 UTC",
            "2026-12-10T10:28:+1Z",
        ] {
            assert_eq!(seconds(bad), 0, "{bad}");
        }
        // Gitea's and Codeberg's times have their zone; GitLab's and Bitbucket's fractions.
        let utc = seconds("2026-12-10T10:28:51Z");
        for same in [
            "2026-12-10T12:28:51+02:00",
            "2026-12-10T03:28:51-07:00",
            "2026-12-10T10:28:51.123Z",
            "2026-12-10T10:28:51.123456+00:00",
            "2026-12-10T15:58:51+0530",
            "2026-12-10T10:28:51",
        ] {
            assert_eq!(seconds(same), utc, "{same}");
        }
        // Across midnight and a year's end.
        assert_eq!(
            seconds("2027-01-01T01:00:00+02:00"),
            seconds("2026-12-31T23:00:00Z")
        );
    }

    #[test]
    fn refusals_in_github_s_words() {
        assert_eq!(
            said(
                422,
                r#"{"message":"Validation Failed","errors":[{"message":"No commits between a and b"}]}"#
            ),
            "No commits between a and b"
        );
        assert_eq!(
            said(
                422,
                r#"{"message":"x","errors":["Can not approve your own pull request"]}"#
            ),
            "Can not approve your own pull request"
        );
        assert_eq!(said(405, r#"{"message":"Not mergeable"}"#), "Not mergeable");
        assert_eq!(said(500, "<html>"), "GitHub answered 500.");
    }
}

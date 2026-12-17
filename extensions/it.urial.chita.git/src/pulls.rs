//! Pull requests: the list, one of them (its conversation, its checks, the files it
//! changes, its commits), and what's done with it (commenting, reviewing, merging,
//! checking out, opening a new one).

use crate::github::{Failure, Hub, Site, forget, seconds};
use crate::screens::Branch;
use chita_ext_sdk::{
    Action, CommandArgument, CommandResult, Composer, DiffNote, DiffPlace, Field, LineAction, MORE,
    Post, Prompt, REFRESH, Screen, ScreenArgument, ScreenRow, Section, tr, tr_in, tr_with,
};
use serde::Deserialize;
use serde_json::json;
use std::cell::RefCell;

/// The screen listing them, and the one about one of them.
pub const LIST: &str = "pulls";
pub const ONE: &str = "pull";
/// The list's other half.
const CLOSED: &str = "closed";
/// How many the list shows at first.
const FIRST: usize = 30;
/// More checks passed or left out than this are one row, which opens.
const PASSED_SHOWN: usize = 3;
/// How many checks are asked for at once (the most GitHub gives), and the most pages read.
const CHECKS: usize = 100;
const CHECK_PAGES: usize = 10;

// MARK: What GitHub answers

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct User {
    login: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Head {
    #[serde(rename = "ref")]
    name: String,
    sha: String,
    /// "owner:branch".
    label: Option<String>,
    repo: Option<RepoName>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RepoName {
    full_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Pull {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    draft: Option<bool>,
    merged_at: Option<String>,
    user: Option<User>,
    head: Head,
    base: Head,
    created_at: String,
    updated_at: String,
    requested_reviewers: Option<Vec<User>>,
    mergeable: Option<bool>,
    /// Why it can't be merged, where the site's word isn't a conflict ([`forge`]).
    ///
    /// [`forge`]: crate::forge
    blocked: Option<String>,
    comments: u64,
    review_comments: u64,
}

impl Pull {
    fn author(&self) -> String {
        login(&self.user)
    }

    fn open(&self) -> bool {
        self.state == "open"
    }

    fn draft(&self) -> bool {
        self.draft.unwrap_or(false)
    }

    /// Its symbol and color.
    fn symbol(&self) -> (&'static str, &'static str) {
        match (self.merged_at.is_some(), self.open(), self.draft()) {
            (true, ..) => ("arrow.triangle.merge", "purple"),
            (_, false, _) => ("xmark.circle", "red"),
            (_, _, true) => ("arrow.triangle.pull", "gray"),
            _ => ("arrow.triangle.pull", "green"),
        }
    }

    /// Where it comes from, as a reader of the base repository names it: the branch, with
    /// its owner when it's someone's fork.
    fn source(&self) -> String {
        let name = |h: &Head| h.repo.as_ref().map(|r| r.full_name.clone());
        match &self.head.label {
            Some(label) if name(&self.head) != name(&self.base) => label.clone(),
            _ => self.head.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct File {
    filename: String,
    previous_filename: Option<String>,
    status: String,
    additions: u64,
    deletions: u64,
    patch: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Comment {
    id: u64,
    user: Option<User>,
    body: Option<String>,
    created_at: String,
    // On a line:
    path: String,
    line: Option<u32>,
    side: Option<String>,
    diff_hunk: Option<String>,
    in_reply_to_id: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Review {
    user: Option<User>,
    body: Option<String>,
    state: String,
    submitted_at: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CommitEntry {
    sha: String,
    commit: CommitInfo,
    author: Option<User>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CommitInfo {
    message: String,
    author: Option<Signature>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Signature {
    name: String,
    date: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CommitFiles {
    files: Vec<File>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CheckRuns {
    total_count: usize,
    check_runs: Vec<CheckRun>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CheckRun {
    id: u64,
    app: Option<CheckApp>,
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    output: Option<CheckOutput>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CheckApp {
    slug: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CheckOutput {
    title: Option<String>,
    summary: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Statuses {
    total_count: usize,
    statuses: Vec<StatusEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StatusEntry {
    id: Option<u64>,
    context: String,
    state: String,
    description: Option<String>,
    updated_at: Option<String>,
}

fn login(user: &Option<User>) -> String {
    // An account that's gone.
    user.as_ref()
        .map_or_else(|| "ghost".into(), |u| u.login.clone())
}

// MARK: Checks

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Failed,
    Running,
    Passed,
    Neutral,
    Skipped,
}

impl Outcome {
    /// Whether there's nothing to do about it: it passed, or it was left out.
    fn settled(self) -> bool {
        self >= Outcome::Passed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Check {
    name: String,
    /// How it's run again, when it can be: "job:<id>" (a GitHub Actions or GitLab job),
    /// "run:<id>" (another app's check run).
    again: Option<String>,
    outcome: Outcome,
    /// What it says of itself, in a line and at length.
    says: String,
    summary: String,
    time: i64,
}

fn checks(runs: CheckRuns, statuses: Statuses, site: Site) -> Vec<Check> {
    let mut all: Vec<Check> = runs
        .check_runs
        .into_iter()
        .map(|r| {
            let output = r.output.unwrap_or_default();
            let actions = r.app.as_ref().is_some_and(|a| a.slug == "github-actions");
            Check {
                again: (r.id > 0)
                    .then(|| format!("{}:{}", if actions { "job" } else { "run" }, r.id)),
                outcome: match r.conclusion.as_deref() {
                    _ if r.status != "completed" => Outcome::Running,
                    Some("success") => Outcome::Passed,
                    Some("neutral") => Outcome::Neutral,
                    Some("skipped") => Outcome::Skipped,
                    _ => Outcome::Failed,
                },
                name: r.name,
                says: output.title.unwrap_or_default(),
                summary: output.summary.unwrap_or_default(),
                time: seconds(&r.completed_at.or(r.started_at).unwrap_or_default()),
            }
        })
        .chain(statuses.statuses.into_iter().map(|s| {
            Check {
                again: s
                    .id
                    .filter(|id| *id > 0 && site == Site::GitLab)
                    .map(|id| format!("job:{id}")),
                outcome: match s.state.as_str() {
                    "success" => Outcome::Passed,
                    "pending" => Outcome::Running,
                    _ => Outcome::Failed,
                },
                name: s.context,
                says: s.description.unwrap_or_default(),
                summary: String::new(),
                time: seconds(&s.updated_at.unwrap_or_default()),
            }
        }))
        .collect();
    all.sort_by_key(|c| c.outcome);
    all
}

/// A commit's checks, every page of them, and why some couldn't be read, when they
/// couldn't: not everyone may read them, and a commit can have more than are read here.
fn read_checks(hub: &Hub, sha: &str, why: &str) -> (Vec<Check>, Option<String>) {
    let mut unread = None;
    let mut runs = CheckRuns::default();
    let failed = every_check(
        &mut runs.check_runs,
        |page| {
            let path = format!("commits/{sha}/check-runs?per_page={CHECKS}&page={page}");
            hub.get(&path, why)
                .map(|read: CheckRuns| (read.check_runs, read.total_count))
        },
        hub,
    );
    unread = unread.or(failed);
    let mut statuses = Statuses::default();
    let failed = every_check(
        &mut statuses.statuses,
        |page| {
            let path = format!("commits/{sha}/status?per_page={CHECKS}&page={page}");
            hub.get(&path, why)
                .map(|read: Statuses| (read.statuses, read.total_count))
        },
        hub,
    );
    unread = unread.or(failed);
    (checks(runs, statuses, hub.repository.site), unread)
}

/// Reads `page` after page into `all`, until there are as many as it says there are (a
/// page that isn't full is the last when it doesn't say); why there are more, when not all
/// were read.
fn every_check<T>(
    all: &mut Vec<T>,
    page: impl Fn(usize) -> Result<(Vec<T>, usize), Failure>,
    hub: &Hub,
) -> Option<String> {
    for number in 1..=CHECK_PAGES {
        let (read, total) = match page(number) {
            Ok(read) => read,
            Err(f) => return Some(f.text(&hub.repository, hub.login.as_deref())),
        };
        let count = read.len();
        all.extend(read);
        if all.len() >= total && (total > 0 || count < CHECKS) {
            return None;
        }
        if count == 0 {
            break;
        }
    }
    Some(tr_with(
        "The others are on {site}.",
        &[("site", &hub.site())],
    ))
}

fn check_row(check: &Check) -> ScreenRow {
    let (outcome, symbol, color) = outcome(check);
    // The icon's outcome in words too, for whoever doesn't see it.
    let subtitle = if check.says.is_empty() {
        outcome
    } else {
        format!("{outcome} \u{00B7} {}", check.says)
    };
    let row = ScreenRow::new(format!("check:{}", check.name), &check.name)
        .subtitle(subtitle)
        .symbol(symbol, color)
        .time(check.time);
    match &check.again {
        Some(again) if check.outcome == Outcome::Failed => row.action(
            Action::new(format!("pr-rerun:{again}"), tr("Run Again"))
                .symbol("arrow.clockwise")
                .for_one(),
        ),
        _ => row,
    }
}

/// How many passed, were neutral and were skipped: "3 passed, 1 skipped".
fn settled_said(list: &[&Check]) -> String {
    let count = |outcome| list.iter().filter(|c| c.outcome == outcome).count();
    let mut parts = Vec::new();
    match count(Outcome::Passed) {
        0 => {}
        1 => parts.push(tr("1 passed")),
        n => parts.push(tr_with("{count} passed", &[("count", &n.to_string())])),
    }
    match count(Outcome::Neutral) {
        0 => {}
        1 => parts.push(tr("1 neutral")),
        n => parts.push(tr_with("{count} neutral", &[("count", &n.to_string())])),
    }
    match count(Outcome::Skipped) {
        0 => {}
        1 => parts.push(tr("1 skipped")),
        n => parts.push(tr_with("{count} skipped", &[("count", &n.to_string())])),
    }
    crate::said::listed(&parts)
}

/// The checks, and a row saying some are missing (`unread`: why); then what passed isn't
/// shown as everything having passed.
fn checks_section(list: &[Check], unread: Option<&str>) -> Section {
    let mut section = Section::new("checks", tr("Checks"));
    if let Some(why) = unread {
        section = section.row(
            ScreenRow::new("checks-unread", tr("Some checks aren\u{2019}t shown"))
                .subtitle(why)
                .symbol("exclamationmark.triangle", "orange"),
        );
    }
    let settled: Vec<&Check> = list.iter().filter(|c| c.outcome.settled()).collect();
    let folds = settled.len() > PASSED_SHOWN;
    for check in list {
        if !folds || !check.outcome.settled() {
            section = section.row(check_row(check));
        }
    }
    if folds {
        let (symbol, color) = if unread.is_some() {
            ("circle.dashed", "gray")
        } else if settled.iter().any(|c| c.outcome == Outcome::Passed) {
            ("checkmark.circle.fill", "green")
        } else {
            ("slash.circle", "gray")
        };
        let mut row = ScreenRow::new("checks-passed", settled_said(&settled)).symbol(symbol, color);
        for check in settled {
            row = row.child(check_row(check));
        }
        section = section.row(row);
    }
    section
}

// MARK: The list

thread_local! {
    /// The pull requests listed last and their repository, for what's shown of the one
    /// selected.
    static LISTED: RefCell<(String, Vec<Pull>)> = const { RefCell::new((String::new(), Vec::new())) };
}

pub(crate) fn refresh() -> Action {
    Action::new(REFRESH, tr("Refresh")).symbol("arrow.clockwise")
}

/// A screen saying why there's nothing, with what may help.
pub(crate) fn failed(failure: &Failure, hub: &Hub) -> Screen {
    let mut screen = Screen::new()
        .empty(failure.text(&hub.repository, hub.login.as_deref()))
        .empty_symbol("exclamationmark.triangle");
    screen = match failure {
        Failure::NotSent(_) => screen.toolbar(
            Action::new(
                chita_ext_sdk::EXTENSION_SETTINGS,
                tr("Extension Settings\u{2026}"),
            )
            .symbol("gearshape"),
        ),
        Failure::NotFound | Failure::SignIn => screen.toolbar(
            Action::new(
                chita_ext_sdk::ACCOUNTS_SETTINGS,
                tr("Account Settings\u{2026}"),
            )
            .symbol("person.crop.circle"),
        ),
        _ => screen,
    };
    screen.toolbar(refresh())
}

/// The screens about pull requests: the list, or one.
pub fn screen(argument: &ScreenArgument) -> Screen {
    let Some(hub) = Hub::here() else {
        return Screen::new().empty(tr(
            "None of this repository\u{2019}s servers is a site Chita knows. If one is on a server of your own, add that server in Settings \u{203A} Accounts.",
        ));
    };
    // Chita reads these when the user wants them: from GitHub, not from what was kept.
    forget();
    if argument.screen == LIST {
        return list_screen(argument, &hub)
            .unwrap_or_else(|f| failed(&f, &hub))
            .choice("", tr_in("pull requests", "Open"))
            .choice(CLOSED, tr_in("pull requests", "Closed"));
    }
    match argument.item.parse() {
        Ok(number) => one_screen(&hub, number).unwrap_or_else(|f| failed(&f, &hub)),
        Err(_) => Screen::new()
            .empty(tr("Choose one in Pull Requests."))
            .toolbar(Action::show_screen(LIST, tr("Pull Requests")).symbol("arrow.triangle.pull")),
    }
}

fn list_screen(argument: &ScreenArgument, hub: &Hub) -> Result<Screen, Failure> {
    let closed = argument.item == CLOSED;
    let limit = (FIRST << argument.more.min(8)).min(100);
    let path = format!(
        "pulls?state={}&sort=updated&direction=desc&per_page={limit}",
        if closed { CLOSED } else { "open" }
    );
    let repository = hub.repository.full();
    let reason = tr_with(
        "See the pull requests of {repository}",
        &[("repository", &repository)],
    );
    let list: Vec<Pull> = hub.get(&path, &reason)?;
    let more = list.len() == limit && limit < 100;
    LISTED.with(|l| l.replace((repository, list.clone())));
    let mut screen = Screen::new()
        .inspector("pr-summary")
        .detail_beside()
        .empty(if closed {
            tr("No closed pull requests.")
        } else {
            tr("No open pull requests.")
        });
    screen = screen.toolbar(
        Action::new("pr-new", tr("New Pull Request\u{2026}"))
            .symbol("plus")
            .prominent(),
    );
    if hub.repository.api_base().is_some() {
        screen =
            screen.toolbar(Action::show_screen(crate::inbox::INBOX, tr("Inbox")).symbol("tray"));
    }
    if crate::inbox::may_fork(hub) {
        screen = screen.toolbar(Action::new("account-fork", tr("Fork")).symbol("tuningfork"));
    }
    screen = screen.toolbar(refresh());
    let me = hub.login.as_deref();
    let mine = |p: &Pull| me.is_some_and(|me| p.author().eq_ignore_ascii_case(me));
    let asked = |p: &Pull| {
        me.is_some_and(|me| {
            p.requested_reviewers
                .iter()
                .flatten()
                .any(|r| r.login.eq_ignore_ascii_case(me))
        })
    };
    let mut sections = if closed {
        vec![Section::new("closed", tr_in("pull requests", "Closed"))]
    } else {
        vec![
            Section::new("review", tr("Waiting for Your Review")),
            Section::new("mine", tr_in("pull requests", "Yours")),
            Section::new("others", tr_in("pull requests", "Others")),
        ]
    };
    for pull in &list {
        let place = match () {
            () if closed => 0,
            () if asked(pull) => 0,
            () if mine(pull) => 1,
            () => 2,
        };
        sections[place].rows.push(list_row(hub, pull));
    }
    sections.retain(|s| !s.rows.is_empty());
    if let [one] = sections.as_mut_slice()
        && one.id == "others"
    {
        one.title = tr("Open Pull Requests");
    }
    if more && let Some(last) = sections.pop() {
        sections.push(last.action(Action::new(MORE, tr("Show More"))));
    }
    for section in sections {
        screen = screen.section(section);
    }
    Ok(screen)
}

fn list_row(hub: &Hub, pull: &Pull) -> ScreenRow {
    let (symbol, color) = pull.symbol();
    let id = pull.number.to_string();
    let show = Action::show_item(ONE, &id, tr("Review")).symbol("eye");
    let primary = show.id.clone();
    let mut line = format!(
        "#{id} \u{00B7} {} \u{00B7} {} \u{2192} {}",
        pull.author(),
        pull.source(),
        pull.base.name
    );
    // The icon's state in words too, for whoever doesn't see it (a draft has its badge).
    if pull.merged_at.is_some() {
        line = format!("{line} \u{00B7} {}", tr("merged"));
    } else if !pull.open() {
        line = format!("{line} \u{00B7} {}", tr("closed"));
    }
    let mut row = ScreenRow::new(format!("pr:{id}"), &pull.title)
        .subtitle(line)
        .symbol(symbol, color)
        .time(seconds(&pull.updated_at))
        .action(show);
    if pull.draft() && pull.open() {
        row = row.badge(tr("Draft"));
    }
    if pull.open() {
        row = row.action(checkout_action());
    }
    row.action(site_action(hub, pull.number)).primary(primary)
}

fn checkout_action() -> Action {
    Action::new("pr-checkout", tr("Check Out")).symbol("arrow.down.to.line")
}

/// Where a pull request's conversation is: GitHub, Gitea and Forgejo keep it with the
/// issue of the same number; on GitLab and Bitbucket it's the merge or pull request's own
/// (GitLab's issues are issues, numbered apart).
fn talk(hub: &Hub, number: u64) -> String {
    match hub.repository.site {
        Site::GitHub | Site::Gitea => format!("issues/{number}/comments"),
        Site::GitLab | Site::Bitbucket => format!("pulls/{number}/conversation"),
    }
}

/// Opens it on its site, in the browser: Chita checks the address is the repository's.
fn site_action(hub: &Hub, number: u64) -> Action {
    hub.repository.open_action(number, false).symbol("safari")
}

// MARK: One

fn reading(hub: &Hub, number: u64) -> String {
    tr_with(
        "See pull request {number} of {repository}",
        &[
            ("number", &number.to_string()),
            ("repository", &hub.repository.full()),
        ],
    )
}

fn one(hub: &Hub, number: u64) -> Result<Pull, Failure> {
    hub.get(&format!("pulls/{number}"), &reading(hub, number))
}

fn files(hub: &Hub, number: u64) -> Result<(Vec<File>, bool), Failure> {
    hub.get_all(&format!("pulls/{number}/files"), &reading(hub, number))
}

fn one_screen(hub: &Hub, number: u64) -> Result<Screen, Failure> {
    let why = reading(hub, number);
    let pull = one(hub, number)?;
    let (files, more) = files(hub, number)?;
    let (commits, _): (Vec<CommitEntry>, bool) =
        hub.get_all(&format!("pulls/{number}/commits"), &why)?;
    let (checks, unread) = read_checks(hub, &pull.head.sha, &why);
    let checks = (!checks.is_empty() || unread.is_some())
        .then(|| checks_section(&checks, unread.as_deref()));
    Ok(one_described(hub, &pull, &files, more, &commits, checks))
}

/// Its screen, from what GitHub said.
fn one_described(
    hub: &Hub,
    pull: &Pull,
    files: &[File],
    more: bool,
    commits: &[CommitEntry],
    checks: Option<Section>,
) -> Screen {
    let (symbol, color) = pull.symbol();
    let mut line = vec![
        format!("#{}", pull.number),
        pull.author(),
        format!("{} \u{2192} {}", pull.source(), pull.base.name),
    ];
    if pull.merged_at.is_some() {
        line.push(tr("merged"));
    } else if !pull.open() {
        line.push(tr("closed"));
    } else {
        if pull.draft() {
            line.push(tr("draft"));
        }
        if pull.mergeable == Some(false) {
            line.push(match pull.blocked.as_deref() {
                Some("rebase") => tr("needs a rebase"),
                Some(_) => tr("can\u{2019}t be merged now"),
                None => tr_with("conflicts with {branch}", &[("branch", &pull.base.name)]),
            });
        }
        let asked: Vec<&str> = pull
            .requested_reviewers
            .iter()
            .flatten()
            .map(|u| u.login.as_str())
            .collect();
        if !asked.is_empty() {
            line.push(tr_with(
                "waiting for {people}",
                &[("people", &crate::said::listed(&asked))],
            ));
        }
    }
    let mut screen = Screen::new()
        .heading(&pull.title, line.join(" \u{00B7} "), symbol, color)
        .multiple()
        .inspector("pr-detail")
        .detail_beside();
    let mine = hub
        .login
        .as_deref()
        .is_some_and(|me| me.eq_ignore_ascii_case(&pull.author()));
    let site = hub.repository.site;
    if pull.open() && hub.login.is_some() {
        // GitHub takes no review of one's own.
        if !mine {
            screen = screen.toolbar(
                Action::new(
                    format!("pr-approve:{}", pull.head.sha),
                    tr("Approve\u{2026}"),
                )
                .symbol("checkmark.circle")
                .prominent(),
            );
            // GitLab has no asking for changes, only comments.
            if site != Site::GitLab {
                screen = screen.toolbar(
                    Action::new(
                        format!("pr-request-changes:{}", pull.head.sha),
                        tr("Request Changes\u{2026}"),
                    )
                    .symbol("exclamationmark.bubble"),
                );
            }
        }
        screen = screen.toolbar(merge_menu(pull, hub));
        screen = screen.toolbar(
            Action::new("pr-ask-review", tr("Ask for Review\u{2026}")).symbol("person.badge.plus"),
        );
    }
    // Closed, not merged: back open (Bitbucket keeps a declined one declined).
    if !pull.open() && pull.merged_at.is_none() && hub.login.is_some() && site != Site::Bitbucket {
        screen = screen
            .toolbar(Action::new("pr-reopen", tr("Reopen")).symbol("arrow.uturn.backward.circle"));
    }
    if pull.open() {
        screen = screen.toolbar(checkout_action());
    }
    screen = screen
        .toolbar(site_action(hub, pull.number))
        .toolbar(refresh());

    let said = pull.comments + pull.review_comments;
    let mut talk = ScreenRow::new("talk", tr("Conversation"))
        .subtitle(match said {
            0 => tr("No comments yet"),
            1 => tr("1 comment"),
            n => tr_with("{count} comments", &[("count", &n.to_string())]),
        })
        .symbol("bubble.left.and.bubble.right", "blue");
    talk = talk.time(seconds(&pull.updated_at));
    screen = screen.section(Section::new("overview", tr("Overview")).row(talk));
    if let Some(checks) = checks {
        screen = screen.section(checks);
    }
    // Chita says how many there are; GitHub gives the first few hundred.
    let title = if more {
        tr("Files Changed (the first ones)")
    } else {
        tr("Files Changed")
    };
    let mut changed = Section::new("files", title);
    for file in files {
        changed = changed.row(file_row(file));
    }
    screen = screen.section(changed);
    let mut made = Section::new("commits", tr("Commits"));
    for entry in commits {
        let signed = entry.commit.author.clone().unwrap_or_default();
        made = made.row(
            ScreenRow::new(
                format!("commit:{}", entry.sha),
                entry.commit.message.lines().next().unwrap_or_default(),
            )
            .subtitle(format!(
                "{} \u{00B7} {}",
                entry.sha.get(..7).unwrap_or(&entry.sha),
                entry
                    .author
                    .as_ref()
                    .map_or(signed.name, |u| u.login.clone())
            ))
            .symbol("smallcircle.filled.circle", "gray")
            .time(seconds(&signed.date)),
        );
    }
    screen = screen.section(made);
    if hub.login.is_some() {
        screen = screen.composer(Composer::new(
            tr("Write a comment"),
            Action::new("pr-comment", tr("Comment")).symbol("bubble.left"),
        ));
    }
    screen
}

fn merge_menu(pull: &Pull, hub: &Hub) -> Action {
    let site = hub.repository.site;
    let sha = &pull.head.sha;
    let mut items = Vec::new();
    if !pull.draft() && pull.mergeable != Some(false) {
        let mut methods = vec![
            ("merge", tr("Merge with a Merge Commit\u{2026}")),
            ("squash", tr("Squash and Merge\u{2026}")),
        ];
        // GitLab rebases as the project's merge method says, not when asked.
        if site != Site::GitLab {
            methods.push(("rebase", tr("Rebase and Merge\u{2026}")));
        }
        for (method, title) in methods {
            let mut item = Action::new(format!("pr-merge:{method}:{sha}"), title)
                .group("merge")
                .destructive(tr_with(
                    "\u{201C}{title}\u{201D} goes into {branch} on {site}, for everyone.",
                    &[
                        ("title", &pull.title),
                        ("branch", &pull.base.name),
                        ("site", &hub.site()),
                    ],
                ));
            item.symbol = "arrow.triangle.merge".into();
            items.push(item);
        }
    }
    items.push(
        Action::new("pr-close", tr("Close Without Merging\u{2026}"))
            .symbol("xmark.circle")
            .group("close")
            .destructive(crate::forge::closing_note(&hub.repository)),
    );
    Action::new("pr-finish", tr("Merge"))
        .symbol("arrow.triangle.merge")
        .menu(items)
}

fn file_row(file: &File) -> ScreenRow {
    let (folder, name) = file
        .filename
        .rsplit_once('/')
        .unwrap_or(("", &file.filename));
    let (code, symbol, color) = match file.status.as_str() {
        "added" => ('A', "plus.square", "green"),
        "copied" => ('C', "plus.square", "green"),
        "removed" => ('D', "minus.square", "red"),
        "renamed" => ('R', "arrow.right.square", "blue"),
        _ => ('M', "square.and.pencil", "orange"),
    };
    // The icon's state in words too, for whoever doesn't see it.
    let mut subtitle = crate::status::word(code);
    if !folder.is_empty() {
        subtitle = format!("{subtitle} \u{00B7} {folder}");
    }
    ScreenRow::new(format!("file:{}", file.filename), name)
        .subtitle(subtitle)
        .symbol(symbol, color)
        .badge(format!("+{} \u{2212}{}", file.additions, file.deletions))
}

// MARK: What a row shows

/// The pull request a command is about: the screen's, or the row's.
fn number(argument: &CommandArgument) -> Option<u64> {
    argument
        .rows
        .iter()
        .find_map(|r| r.strip_prefix("pr:")?.parse().ok())
        .or_else(|| argument.item.parse().ok())
}

fn summary(hub: &Hub, number: u64) -> Result<CommandResult, Failure> {
    // The list had it already.
    let listed = LISTED.with(|l| {
        let (repository, list) = &*l.borrow();
        list.iter()
            .find(|p| p.number == number && *repository == hub.repository.full())
            .cloned()
    });
    let pull = match listed {
        Some(pull) => pull,
        None => one(hub, number)?,
    };
    Ok(CommandResult::posts(
        format!("#{number} {}", pull.title),
        vec![description(&pull)],
    ))
}

fn description(pull: &Pull) -> Post {
    let text = readable(pull.body.as_deref().unwrap_or_default());
    Post::new(
        pull.author(),
        if text.is_empty() {
            format!("*{}*", tr("No description."))
        } else {
            text
        },
    )
    .did(tr_in("pull request", "opened this"))
    .time(seconds(&pull.created_at))
    .symbol("arrow.triangle.pull", "green")
}

fn detail(hub: &Hub, number: u64, rows: &[String]) -> Result<CommandResult, Failure> {
    let chosen: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.strip_prefix("file:"))
        .collect();
    if !chosen.is_empty() {
        let (files, _) = files(hub, number)?;
        let comments = line_comments(hub, number)?;
        let sha = match &hub.login {
            Some(_) => Some(one(hub, number)?.head.sha),
            None => None,
        };
        return Ok(files_shown(hub, &files, &chosen, &comments, sha.as_deref()));
    }
    let Some(row) = rows.first() else {
        return Ok(CommandResult::nothing());
    };
    let why = reading(hub, number);
    if let Some(sha) = row.strip_prefix("commit:") {
        let commit: CommitFiles = hub.get(&format!("commits/{sha}"), &why)?;
        let (text, _) = diff_text(&commit.files.iter().collect::<Vec<_>>());
        return Ok(CommandResult::diff(sha.get(..7).unwrap_or(sha), text));
    }
    if let Some(name) = row.strip_prefix("check:") {
        let sha = one(hub, number)?.head.sha;
        let (list, _) = read_checks(hub, &sha, &why);
        let Some(check) = list.iter().find(|c| c.name == name) else {
            return Ok(CommandResult::nothing());
        };
        return Ok(CommandResult::posts("", vec![check_post(check)]));
    }
    if row != "talk" {
        return Ok(CommandResult::nothing());
    }
    let pull = one(hub, number)?;
    let (comments, _): (Vec<Comment>, bool) = hub.get_all(&talk(hub, number), &why)?;
    let (reviews, _): (Vec<Review>, bool) =
        hub.get_all(&format!("pulls/{number}/reviews"), &why)?;
    let lines = line_comments(hub, number)?;
    Ok(CommandResult::posts(
        "",
        conversation(&pull, &comments, &reviews, &lines, can_reply(hub)),
    ))
}

fn line_comments(hub: &Hub, number: u64) -> Result<Vec<Comment>, Failure> {
    hub.get_all(&format!("pulls/{number}/comments"), &reading(hub, number))
        .map(|(list, _)| list)
}

/// A check's outcome: in words, its symbol and colour.
fn outcome(check: &Check) -> (String, &'static str, &'static str) {
    match check.outcome {
        Outcome::Failed => (tr("failed"), "xmark.circle.fill", "red"),
        Outcome::Running => (tr("hasn\u{2019}t finished"), "clock", "orange"),
        Outcome::Passed => (tr("passed"), "checkmark.circle.fill", "green"),
        Outcome::Neutral => (tr("neutral"), "minus.circle", "gray"),
        Outcome::Skipped => (tr("skipped"), "slash.circle", "gray"),
    }
}

fn check_post(check: &Check) -> Post {
    let (did, symbol, color) = outcome(check);
    let text = [check.says.as_str(), &readable(&check.summary)]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Post::new(&check.name, text)
        .did(did)
        .time(check.time)
        .symbol(symbol, color)
}

/// Markdown as people write it on GitHub, without what's hidden in it (templates' notes).
pub(crate) fn readable(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find("-->") {
            Some(end) => &rest[start + end + 3..],
            None => "",
        };
    }
    out.push_str(rest);
    out.replace("\r\n", "\n").trim().to_owned()
}

/// Everything said, oldest first: the description, comments, reviews, and what was said
/// about lines, with its answers.
fn conversation(
    pull: &Pull,
    comments: &[Comment],
    reviews: &[Review],
    lines: &[Comment],
    can_reply: bool,
) -> Vec<Post> {
    let mut said: Vec<Post> = comments
        .iter()
        .map(|c| {
            comment_post(c)
                .did(tr("commented"))
                .symbol("bubble.left", "gray")
        })
        .collect();
    for review in reviews {
        let text = readable(review.body.as_deref().unwrap_or_default());
        let (did, symbol, color) = match review.state.as_str() {
            "APPROVED" => (tr("approved this"), "checkmark.circle.fill", "green"),
            "CHANGES_REQUESTED" => (
                tr("asked for changes"),
                "exclamationmark.bubble.fill",
                "red",
            ),
            "DISMISSED" => (tr("reviewed this (dismissed)"), "minus.circle", "gray"),
            // Only its comments on lines, which show on their own.
            _ if text.is_empty() => continue,
            _ => (tr("reviewed this"), "eye", "gray"),
        };
        said.push(
            Post::new(login(&review.user), text)
                .did(did)
                .time(seconds(review.submitted_at.as_deref().unwrap_or_default()))
                .symbol(symbol, color),
        );
    }
    for (first, post) in threads(lines, can_reply) {
        let code: Vec<&str> = first
            .diff_hunk
            .as_deref()
            .unwrap_or_default()
            .lines()
            .collect();
        // The end of the part of the diff is the line it's about.
        let quote = code[code.len().saturating_sub(4)..].join("\n");
        let did = match first.line {
            Some(line) => tr_with(
                "commented on {file}, line {line}",
                &[("file", &first.path), ("line", &line.to_string())],
            ),
            None => tr_with(
                "commented on {file}, as it was before",
                &[("file", &first.path)],
            ),
        };
        said.push(post.did(did).quote(quote).symbol("text.bubble", "blue"));
    }
    said.sort_by_key(|p| p.time);
    said.insert(0, description(pull));
    said
}

fn comment_post(comment: &Comment) -> Post {
    Post::new(
        login(&comment.user),
        readable(comment.body.as_deref().unwrap_or_default()),
    )
    .time(seconds(&comment.created_at))
}

/// Comments on lines: each first one, with its answers under it.
/// Whether what's said on a line can be answered from here: Gitea takes no answers to one
/// through its API.
fn can_reply(hub: &Hub) -> bool {
    hub.login.is_some() && hub.repository.site != Site::Gitea
}

fn threads(comments: &[Comment], can_reply: bool) -> Vec<(&Comment, Post)> {
    comments
        .iter()
        .filter(|c| c.in_reply_to_id.is_none())
        .map(|first| {
            let mut post = comment_post(first);
            post.replies = comments
                .iter()
                .filter(|c| c.in_reply_to_id == Some(first.id))
                .map(comment_post)
                .collect();
            if can_reply {
                post = post.action(
                    Action::new(format!("pr-reply:{}", first.id), tr("Reply\u{2026}"))
                        .symbol("arrowshape.turn.up.left"),
                );
            }
            (first, post)
        })
        .collect()
}

/// Files' changes, with what was said about their lines; lines are commented on as they
/// are in the commit `sha`.
fn files_shown(
    hub: &Hub,
    files: &[File],
    chosen: &[&str],
    comments: &[Comment],
    sha: Option<&str>,
) -> CommandResult {
    let shown: Vec<&File> = files
        .iter()
        .filter(|f| chosen.contains(&f.filename.as_str()))
        .collect();
    let (text, left_out) = diff_text(&shown);
    if text.is_empty() {
        return CommandResult::message(tr_with(
            "{site} doesn\u{2019}t give these changes: the file isn\u{2019}t text, or it changes too much.",
            &[("site", &hub.site())],
        ));
    }
    let title = match shown.as_slice() {
        [one] => one.filename.clone(),
        _ => tr_with("{count} files", &[("count", &shown.len().to_string())]),
    };
    let mut result = CommandResult::diff(
        title,
        if left_out {
            format!(
                "{}\n\n{text}",
                tr("Some of these files aren\u{2019}t text, or change too much to show.")
            )
        } else {
            text
        },
    );
    result.notes = threads(comments, sha.is_some() && can_reply(hub))
        .into_iter()
        .filter(|(first, _)| chosen.contains(&first.path.as_str()))
        .filter_map(|(first, post)| {
            Some(DiffNote {
                file: first.path.clone(),
                line: first.line?,
                old: first.side.as_deref() == Some("LEFT"),
                post: post.did(tr("commented")).symbol("text.bubble", "blue"),
            })
        })
        .collect();
    if let Some(sha) = sha {
        result.line_action = Some(LineAction {
            id: format!("pr-line-comment:{sha}"),
            title: tr("Comment\u{2026}"),
            symbol: "plus.bubble".into(),
        });
    }
    result
}

/// The files' changes as git writes them; whether some have none to show.
fn diff_text(files: &[&File]) -> (String, bool) {
    let mut text = String::new();
    let mut left_out = false;
    for file in files {
        let Some(patch) = &file.patch else {
            left_out = true;
            continue;
        };
        let name = &file.filename;
        let was = file.previous_filename.as_ref().unwrap_or(name);
        text.push_str(&format!("diff --git a/{was} b/{name}\n"));
        let (old, new) = (format!("a/{was}"), format!("b/{name}"));
        let (old, new) = match file.status.as_str() {
            "added" => {
                text.push_str("new file mode 100644\n");
                ("/dev/null".to_owned(), new)
            }
            "removed" => {
                text.push_str("deleted file mode 100644\n");
                (old, "/dev/null".to_owned())
            }
            "renamed" => {
                text.push_str(&format!("rename from {was}\nrename to {name}\n"));
                (old, new)
            }
            _ => (old, new),
        };
        text.push_str(&format!(
            "--- {old}\n+++ {new}\n{}\n",
            patch.trim_end_matches('\n')
        ));
    }
    (text, left_out)
}

// MARK: Commands

/// Whether a command only looks.
pub fn only_looks(command: &str) -> bool {
    matches!(command, "pr-summary" | "pr-detail")
}

/// A command about pull requests (`pr-…`); `None` for any other.
pub fn command(argument: &CommandArgument) -> Option<CommandResult> {
    let command = argument.command.strip_prefix("pr-")?;
    let Some(hub) = Hub::here() else {
        return Some(CommandResult::message(tr(
            "None of this repository\u{2019}s servers is a site Chita knows. If one is on a server of your own, add that server in Settings \u{203A} Accounts.",
        )));
    };
    if !only_looks(&argument.command) {
        forget();
    }
    if command == "new" {
        return Some(new(&hub, argument));
    }
    let Some(number) = number(argument) else {
        return Some(CommandResult::message(tr("Choose a pull request first.")));
    };
    let done = match command {
        "summary" | "detail" => {
            let shown = if command == "summary" {
                summary(&hub, number)
            } else {
                detail(&hub, number, &argument.rows)
            };
            Ok(shown.unwrap_or_else(|f| {
                CommandResult::message(f.text(&hub.repository, hub.login.as_deref()))
            }))
        }
        "checkout" => Ok(check_out(
            &hub,
            number,
            argument.input.as_deref() == Some("yes"),
        )),
        _ => act(&hub, number, command, argument),
    };
    Some(done.unwrap_or_else(|alert| *alert))
}

/// What's sent to GitHub.
fn act(
    hub: &Hub,
    number: u64,
    command: &str,
    argument: &CommandArgument,
) -> Result<CommandResult, Box<CommandResult>> {
    // What was typed, as it is; `None` before anything was asked.
    let typed = argument.input.as_deref();
    let text = typed.map(str::trim).unwrap_or_default();
    let n = number.to_string();
    let repository = hub.repository.full();
    let names = [("number", n.as_str()), ("repository", repository.as_str())];
    let editor = |title: String, message: String, action: String| {
        Ok(CommandResult::prompt(
            Prompt::line(title, message, action).editor(""),
        ))
    };
    // A review is of the commits the user saw ("approve:<sha>"), not of any pushed since.
    let (command, sha) = match command.split_once(':') {
        Some((c @ ("approve" | "request-changes" | "line-comment"), sha)) => (c, sha),
        _ => (command, ""),
    };
    match command {
        "comment" => {
            if text.is_empty() {
                return Ok(CommandResult::nothing());
            }
            hub.change(
                "POST",
                &talk(hub, number),
                &json!({ "body": text }),
                tr_with("Comment on pull request {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing().clearing_input())
        }
        // The text may be empty: it's asked once.
        "approve" | "request-changes" if typed.is_none() => {
            if command == "approve" {
                editor(
                    tr("Approve"),
                    tr("Anything to say about it? You can leave this empty."),
                    tr("Approve"),
                )
            } else {
                editor(
                    tr("Request Changes"),
                    tr("What should change before it\u{2019}s merged?"),
                    tr("Request Changes"),
                )
            }
        }
        "request-changes" if text.is_empty() => {
            Ok(CommandResult::message(tr("Say what should change.")))
        }
        "approve" | "request-changes" => {
            let approves = command == "approve";
            let mut body = json!({
                "event": if approves { "APPROVE" } else { "REQUEST_CHANGES" },
                "commit_id": sha,
            });
            if !text.is_empty() {
                body["body"] = json!(text);
            }
            hub.change(
                "POST",
                &format!("pulls/{number}/reviews"),
                &body,
                if approves {
                    tr_with("Approve pull request {number} of {repository}", &names)
                } else {
                    tr_with(
                        "Request changes to pull request {number} of {repository}",
                        &names,
                    )
                },
            )?;
            Ok(CommandResult::nothing())
        }
        "line-comment" => {
            let Some(place) = &argument.place else {
                return Ok(CommandResult::message(tr("Choose a line first.")));
            };
            if typed.is_none() {
                return editor(tr("Comment"), place_text(place), tr("Comment"));
            }
            if text.is_empty() {
                return Ok(CommandResult::nothing());
            }
            hub.change(
                "POST",
                &format!("pulls/{number}/comments"),
                &line_comment(place, text, sha),
                tr_with("Comment on pull request {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing())
        }
        "ask-review" => ask_review(hub, number, argument),
        other if other.starts_with("rerun:") => {
            // A job of GitHub Actions or GitLab's, or another app's check run.
            let path = match other.trim_start_matches("rerun:").split_once(':') {
                Some(("job", id)) if id.bytes().all(|b| b.is_ascii_digit()) => {
                    format!("actions/jobs/{id}/rerun")
                }
                Some(("run", id)) if id.bytes().all(|b| b.is_ascii_digit()) => {
                    format!("check-runs/{id}/rerequest")
                }
                _ => return Ok(CommandResult::nothing()),
            };
            hub.change(
                "POST",
                &path,
                &serde_json::Value::Null,
                tr_with(
                    "Run a check of pull request {number} of {repository} again",
                    &names,
                ),
            )?;
            Ok(CommandResult::nothing())
        }
        "close" => {
            hub.change(
                "PATCH",
                &format!("pulls/{number}"),
                &json!({ "state": "closed" }),
                tr_with("Close pull request {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing())
        }
        "reopen" => {
            hub.change(
                "PATCH",
                &format!("pulls/{number}"),
                &json!({ "state": "open" }),
                tr_with("Reopen pull request {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing())
        }
        other => {
            if let Some(id) = other
                .strip_prefix("reply:")
                .and_then(|i| i.parse::<u64>().ok())
            {
                if typed.is_none() {
                    return editor(tr("Reply"), String::new(), tr("Reply"));
                }
                if text.is_empty() {
                    return Ok(CommandResult::nothing());
                }
                hub.change(
                    "POST",
                    &format!("pulls/{number}/comments/{id}/replies"),
                    &json!({ "body": text }),
                    tr_with("Comment on pull request {number} of {repository}", &names),
                )?;
                return Ok(CommandResult::nothing());
            }
            if let Some((method, sha)) =
                other.strip_prefix("merge:").and_then(|m| m.split_once(':'))
                && ["merge", "squash", "rebase"].contains(&method)
            {
                // Only the commits the user saw.
                hub.change(
                    "PUT",
                    &format!("pulls/{number}/merge"),
                    &json!({ "merge_method": method, "sha": sha }),
                    tr_with("Merge pull request {number} of {repository}", &names),
                )?;
                return Ok(CommandResult::nothing());
            }
            Ok(CommandResult::message(tr_with(
                "The Git extension has no command {command}.",
                &[("command", &argument.command)],
            )))
        }
    }
}

/// Asks someone to review the pull request: whom first, among those who may (anyone but
/// its author and those asked already).
fn ask_review(
    hub: &Hub,
    number: u64,
    argument: &CommandArgument,
) -> Result<CommandResult, Box<CommandResult>> {
    let n = number.to_string();
    let repository = hub.repository.full();
    let names = [("number", n.as_str()), ("repository", repository.as_str())];
    let shown = |f: Failure| {
        Box::new(CommandResult::message(
            f.text(&hub.repository, hub.login.as_deref()),
        ))
    };
    if let Some(who) = argument
        .fields
        .get("who")
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
    {
        hub.change(
            "POST",
            &format!("pulls/{number}/requested_reviewers"),
            &json!({ "reviewers": [who] }),
            tr_with(
                "Ask for a review of pull request {number} of {repository}",
                &names,
            ),
        )?;
        return Ok(CommandResult::nothing());
    }
    let pull = one(hub, number).map_err(shown)?;
    let (people, _): (Vec<User>, bool) = hub
        .get_all("assignees", &reading(hub, number))
        .map_err(shown)?;
    let asked: Vec<&str> = pull
        .requested_reviewers
        .iter()
        .flatten()
        .map(|u| u.login.as_str())
        .collect();
    let choices: Vec<String> = people
        .into_iter()
        .map(|u| u.login)
        .filter(|l| {
            !l.eq_ignore_ascii_case(&pull.author())
                && !asked.iter().any(|a| a.eq_ignore_ascii_case(l))
        })
        .collect();
    let Some(first) = choices.first().cloned() else {
        return Ok(CommandResult::message(tr(
            "Nobody else here can review it.",
        )));
    };
    Ok(CommandResult::prompt(
        Prompt::line(
            tr("Ask for Review"),
            tr_with("{site} lets them know.", &[("site", &hub.site())]),
            tr("Ask"),
        )
        .field(Field::choice("who", tr("Reviewer"), choices, first)),
    ))
}

/// "src/a.rs, lines 3 to 5".
fn place_text(place: &DiffPlace) -> String {
    match place.start {
        Some(start) => tr_with(
            "{file}, lines {start} to {end}",
            &[
                ("file", &place.file),
                ("start", &start.to_string()),
                ("end", &place.line.to_string()),
            ],
        ),
        None => tr_with(
            "{file}, line {line}",
            &[("file", &place.file), ("line", &place.line.to_string())],
        ),
    }
}

fn line_comment(place: &DiffPlace, text: &str, sha: &str) -> serde_json::Value {
    let side = |old| if old { "LEFT" } else { "RIGHT" };
    let mut body = json!({
        "body": text,
        "commit_id": sha,
        "path": place.file,
        "line": place.line,
        "side": side(place.old),
    });
    if let Some(start) = place.start {
        body["start_line"] = json!(start);
        body["start_side"] = json!(side(place.start_old));
    }
    body
}

/// Checks a pull request's branch out: the repository's own branch, or a copy of a fork's
/// ("pr-3"), as it is on the server now. A branch here that only lacks its new commits gets
/// them; one with commits it no longer has (it was rewritten there) is replaced once the
/// user says so (`replace`).
fn check_out(hub: &Hub, number: u64, replace: bool) -> CommandResult {
    let pull = match one(hub, number) {
        Ok(pull) => pull,
        Err(f) => {
            return CommandResult::message(f.text(&hub.repository, hub.login.as_deref()));
        }
    };
    let here = |h: &Head| {
        h.repo
            .as_ref()
            .is_some_and(|r| r.full_name.eq_ignore_ascii_case(&hub.repository.full()))
    };
    let mut remote = hub.repository.remote.clone();
    let plain = crate::plain_name(&pull.head.name).is_ok_and(|n| n == pull.head.name)
        && !pull.head.name.starts_with('+');
    let ours = here(&pull.head) && plain;
    let (from, branch) = if ours {
        (
            format!("refs/heads/{}", pull.head.name),
            pull.head.name.clone(),
        )
    } else if let Some(pull_ref) = hub.repository.site.pull_ref(number) {
        (pull_ref, format!("pr-{number}"))
    } else {
        // Bitbucket has no ref of its own for it: the fork's branch, from the fork once
        // it's a server here (an extension never fetches from an address).
        let fork = pull
            .head
            .repo
            .as_ref()
            .map(|r| r.full_name.clone())
            .unwrap_or_default();
        let settings =
            crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
        let server = crate::github::Repository::list(&settings)
            .into_iter()
            .find(|r| r.site == hub.repository.site && r.full().eq_ignore_ascii_case(&fork));
        let Some(server) = server.filter(|_| !fork.is_empty() && plain) else {
            return CommandResult::message(tr_with(
                "This branch is in the fork {fork}. Add it as a server in Branches, with the address `https://{host}/{fork}.git`, then check it out again.",
                &[("fork", &fork), ("host", &hub.repository.host)],
            ));
        };
        remote = server.remote;
        (
            format!("refs/heads/{}", pull.head.name),
            format!("pr-{number}"),
        )
    };
    // Not into the branch here: git takes no rewritten one, nor the one checked out.
    let fetched = match crate::fetched(&[&remote, &from]) {
        Ok((_, fetched)) => fetched,
        Err(why) => return why.into(),
    };
    let commit = |name: &str| {
        crate::git_ok(&["rev-parse", "-q", "--verify", name]).map(|hash| hash.trim().to_owned())
    };
    let now = match commit(&fetched) {
        Ok(now) => now,
        Err(why) => return why.into(),
    };
    let mine = format!("refs/heads/{branch}");
    let Ok(local) = commit(&mine) else {
        let followed = format!("refs/remotes/{remote}/{branch}");
        return if ours && commit(&followed).is_ok_and(|at| at == now) {
            crate::switch(&["--track", "-c", &branch, &followed])
        } else {
            crate::switch(&["--no-track", "-c", &branch, &now])
        };
    };
    let switched = || crate::switch(&["--end-of-options", &branch]);
    // Checked out already, what isn't committed stays; else the branch is moved first, and
    // back when it can't be checked out: both, or neither.
    let move_there = || -> CommandResult {
        if crate::checked_out_now().as_deref() == Some(&*branch) {
            return crate::moved_to(&now).unwrap_or_else(CommandResult::from);
        }
        let point =
            |at: &str| crate::plain(&["branch", "-f", "-q", "--end-of-options", &branch, at]);
        let moved = point(&now);
        if moved != CommandResult::nothing() {
            return moved;
        }
        let done = switched();
        if crate::checked_out_now().as_deref() != Some(&*branch) {
            point(&local);
        }
        done
    };
    if crate::is_ancestor(&now, &local) {
        return switched();
    }
    if crate::is_ancestor(&local, &now) {
        return move_there();
    }
    if replace {
        return move_there();
    }
    let gone = crate::git_ok(&["rev-list", "--count", &local, "--not", &now, "--"])
        .map(|n| n.trim().to_owned())
        .unwrap_or_default();
    CommandResult::prompt(
        Prompt::confirm(
            tr_with("Replace {branch}?", &[("branch", &branch)]),
            if crate::keep::unrecorded_of(Some(&branch)) { tr_with("The pull request no longer has {count} of the commits here: it was rewritten, or they\u{2019}re yours. This repository keeps no record of them (`core.logAllRefUpdates`): to keep them, make a branch of {branch} first.", &[("count", &gone), ("branch", &branch)]) } else { tr_with("The pull request no longer has {count} of the commits here: it was rewritten, or they\u{2019}re yours. They stay in Earlier Positions.", &[("count", &gone), ("branch", &branch)]) },
            tr("Check Out"),
        )
        .destructive(),
    )
}

// MARK: A new one

/// The branches a pull request can be made from and go into.
struct Branches {
    /// On this Mac, the latest first, with what follows on the server and how it stands.
    local: Vec<Branch>,
    /// On the server, as pull requests name them.
    from: Vec<String>,
    into: Vec<String>,
    current: Option<String>,
}

impl Branches {
    fn read(hub: &Hub) -> Branches {
        let all = crate::git_ok(&[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:lstrip=2)\t%(HEAD)\t%(upstream:lstrip=2)\t%(upstream:track)\t%(committerdate:unix)\t%(subject)\t%(refname)",
            "refs/heads",
            "refs/remotes",
        ])
        .map(|out| Branch::parse(&out))
        .unwrap_or_default();
        let (remote, local): (Vec<Branch>, Vec<Branch>) = all.into_iter().partition(|b| b.remote);
        let on = |name: &str| -> Vec<String> {
            let prefix = format!("{name}/");
            remote
                .iter()
                .filter_map(|b| b.name.strip_prefix(&prefix).map(str::to_owned))
                .collect()
        };
        let mut from: Vec<String> = local.iter().map(|b| b.name.clone()).collect();
        for name in on("origin") {
            if !from.contains(&name) {
                from.push(name);
            }
        }
        // The likeliest first: develop with git flow, what the server says, main.
        let conventions = crate::conventions();
        let said = crate::git_ok(&["rev-parse", "--symbolic-full-name", "origin/HEAD"])
            .unwrap_or_default();
        let mut likely = vec![conventions.master.clone(), "main".to_owned()];
        likely.insert(
            0,
            said.trim()
                .trim_start_matches("refs/remotes/origin/")
                .to_owned(),
        );
        if conventions.configured {
            likely.insert(0, conventions.develop.clone());
        }
        let mut into = on(&hub.repository.remote);
        into.sort_by_key(|b| likely.iter().position(|l| l == b).unwrap_or(usize::MAX));
        Branches {
            current: local.iter().find(|b| b.current).map(|b| b.name.clone()),
            local,
            from,
            into,
        }
    }
}

/// A title for a pull request from a branch: "feature/new-thing" is "New thing".
fn title_of(branch: &str) -> String {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let words = last.replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The form for a new pull request, from the branch it was asked on, the one checked out,
/// or the latest that isn't the one it goes into.
fn new_form(hub: &Hub, branches: &Branches, asked: Option<&str>) -> CommandResult {
    let Some(into) = branches.into.first().cloned() else {
        return CommandResult::alert(
            tr("Nothing to make a pull request into"),
            tr_with(
                "No branch of the repository on {site} is known here yet: fetch first.",
                &[("site", &hub.site())],
            ),
        );
    };
    let from = asked
        .filter(|b| branches.from.iter().any(|f| f == b))
        .map(str::to_owned)
        .or_else(|| branches.current.clone().filter(|b| *b != into))
        .or_else(|| branches.from.iter().find(|b| **b != into).cloned());
    let Some(from) = from else {
        return CommandResult::alert(
            tr("There\u{2019}s only one branch"),
            tr("A pull request brings one branch into another: make one first."),
        );
    };
    // One commit, and it says what it's about.
    let commits = crate::git_ok(&[
        "log",
        "--format=%s",
        "-n",
        "2",
        "--end-of-options",
        &format!("{}/{into}..{from}", hub.repository.remote),
        "--",
    ])
    .unwrap_or_default();
    let title = match commits.lines().collect::<Vec<_>>().as_slice() {
        [one] => (*one).to_owned(),
        _ => title_of(&from),
    };
    let template = [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        "pull_request_template.md",
        "PULL_REQUEST_TEMPLATE.md",
    ]
    .iter()
    .find_map(|name| chita_ext_sdk::read_file(name).ok())
    .map(|text| String::from_utf8_lossy(&text).into_owned())
    .unwrap_or_default();
    CommandResult::prompt(
        Prompt::line(
            tr("New Pull Request"),
            tr_with(
                "In {repository}. Commits that aren\u{2019}t on {site} yet are pushed first.",
                &[
                    ("repository", &hub.repository.full()),
                    ("site", &hub.site()),
                ],
            ),
            tr("Create"),
        )
        .field(Field::choice(
            "from",
            tr("From"),
            branches.from.clone(),
            from,
        ))
        .field(Field::choice(
            "into",
            tr("Into"),
            branches.into.clone(),
            into,
        ))
        .field(Field::text("title", tr("Title"), title))
        .field(Field::editor("text", tr("Description"), template))
        .field(Field::toggle("draft", tr("Draft"), false)),
    )
}

fn new(hub: &Hub, argument: &CommandArgument) -> CommandResult {
    let branches = Branches::read(hub);
    if argument.fields.is_empty() {
        let asked = argument.rows.first().and_then(|id| {
            id.strip_prefix("local:")
                .or_else(|| id.strip_prefix("remote:origin/"))
        });
        return new_form(hub, &branches, asked);
    }
    let field = |id: &str| argument.fields.get(id).map_or("", |v| v.trim());
    let (branch, base, title) = (field("from"), field("into"), field("title"));
    if title.is_empty() {
        return CommandResult::message(tr("A pull request needs a title."));
    }
    if (branch == base && hub.repository.remote == "origin")
        || !branches.from.iter().any(|b| b == branch)
        || !branches.into.iter().any(|b| b == base)
    {
        return CommandResult::message(tr("Choose two different branches."));
    }
    // What's on GitHub is what it's made from.
    let mut pushed = false;
    if let Some(local) = branches.local.iter().find(|b| b.name == branch)
        && (local.upstream.is_empty()
            || local.track.contains("ahead")
            || local.track.contains("gone"))
    {
        if let Some(stopped) = crate::send_large_files(&["push", "-u", "origin", branch]) {
            return stopped;
        }
        match crate::git(&["push", "-u", "origin", branch]) {
            Ok(out) if out.succeeded() => pushed = true,
            Ok(out) => return crate::failure(&out).into(),
            Err(reason) => return CommandResult::message(reason),
        }
    }
    // From a fork, GitHub wants to know whose branch it is.
    let origin = crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"])
        .ok()
        .and_then(|s| {
            crate::github::Repository::list(&s)
                .into_iter()
                .find(|r| r.remote == "origin")
        });
    let head = match &origin {
        Some(origin) if origin.owner != hub.repository.owner => {
            format!("{}:{branch}", origin.owner)
        }
        _ => branch.to_owned(),
    };
    let mut body = json!({
        "title": title,
        "head": head,
        "base": base,
        "body": field("text"),
        "draft": field("draft") == "true",
    });
    // GitLab and Bitbucket want the fork itself.
    if let Some(origin) = origin.filter(|o| o.owner != hub.repository.owner) {
        body["head_repo"] = json!(origin.full());
    }
    let reason = tr_with(
        "Make a pull request in {repository}",
        &[("repository", &hub.repository.full())],
    );
    match hub.change("POST", "pulls", &body, reason) {
        Ok(text) => {
            let made: Pull = serde_json::from_str(&text).unwrap_or_default();
            if made.number == 0 {
                CommandResult::screen(LIST)
            } else {
                CommandResult::screen(format!("{ONE}/{}", made.number))
            }
        }
        Err(mut alert) => {
            if pushed {
                let note = tr_with("{branch} was pushed.", &[("branch", branch)]);
                let said = alert.message.take().unwrap_or_default();
                alert.message = Some(format!("{said}\n\n{note}").trim_start().to_owned());
            }
            *alert
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_state_is_said_in_words_before_its_folder() {
        let says = |name: &str, status: &str| {
            file_row(&File {
                filename: name.into(),
                status: status.into(),
                ..Default::default()
            })
            .subtitle
        };
        assert_eq!(says("src/ui/a.rs", "added"), "Added \u{00B7} src/ui");
        assert_eq!(says("a.rs", "copied"), "Copied");
        assert_eq!(says("src/a.rs", "removed"), "Deleted \u{00B7} src");
        assert_eq!(says("src/a.rs", "renamed"), "Renamed \u{00B7} src");
        assert_eq!(says("a.rs", "modified"), "Modified");
    }

    #[test]
    fn checks_left_out_are_not_said_to_have_passed() {
        let check = |name: &str, conclusion: &str| CheckRun {
            name: name.into(),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            ..Default::default()
        };
        let section = |conclusions: &[&str]| {
            let runs = CheckRuns {
                total_count: 0,
                check_runs: conclusions.iter().map(|c| check(c, c)).collect(),
            };
            checks_section(&checks(runs, Statuses::default(), Site::GitHub), None)
        };
        let few = section(&["skipped", "neutral", "success"]);
        let says: Vec<&str> = few.rows.iter().map(|r| r.subtitle.as_str()).collect();
        assert_eq!(says, ["passed", "neutral", "skipped"]);
        let many = section(&["success", "neutral", "skipped", "skipped"]);
        assert_eq!(many.rows.len(), 1);
        assert_eq!(many.rows[0].title, "1 passed, 1 neutral, 2 skipped");
        assert_eq!(many.rows[0].color, "green");
        // Nothing passed: no green mark.
        assert_eq!(section(&["skipped"; 4]).rows[0].color, "gray");
    }
}

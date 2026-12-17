//! The account's own, beyond the repository viewed (the `account_wide` permission): its
//! inbox on GitHub (the pull requests waiting for its review and its own, across
//! repositories, and its notifications), forking the repository viewed, and publishing one
//! that's on no site yet as a new repository on GitHub.

use crate::github::{Failure, Hub, Repository, Site, forget, seconds};
use chita_ext_sdk::{
    Action, CommandArgument, CommandResult, Field, Prompt, Screen, ScreenArgument, ScreenRow,
    Section, tr, tr_in, tr_with,
};
use serde::Deserialize;
use serde_json::json;

/// The inbox's screen.
pub const INBOX: &str = "inbox";
/// Its other half: every notification, read ones too.
const ALL: &str = "all";
/// How many of each it shows.
const SHOWN: usize = 30;

// MARK: What GitHub answers

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct User {
    login: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Found {
    items: Vec<Item>,
}

/// A pull request search found.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Item {
    number: u64,
    title: String,
    /// Its repository's address in the API (".../repos/owner/name").
    repository_url: String,
    user: Option<User>,
    updated_at: String,
    draft: Option<bool>,
}

impl Item {
    /// "owner/name".
    fn repository(&self) -> &str {
        self.repository_url
            .rsplit_once("/repos/")
            .map_or("", |(_, full)| full)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Notification {
    id: String,
    unread: bool,
    reason: String,
    updated_at: String,
    subject: Subject,
    repository: Named,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Subject {
    title: String,
    /// The API's address of what it's about, ending in its number for a pull request or
    /// an issue.
    url: Option<String>,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Named {
    full_name: String,
}

/// A repository GitHub (or GitLab, Gitea) made: a fork, or a new one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Made {
    full_name: String,
    clone_url: String,
    // GitLab's words.
    path_with_namespace: String,
    http_url_to_repo: String,
}

impl Made {
    /// Its "owner/name" and the address git clones it from.
    fn place(&self) -> (&str, &str) {
        if self.full_name.is_empty() {
            (&self.path_with_namespace, &self.http_url_to_repo)
        } else {
            (&self.full_name, &self.clone_url)
        }
    }
}

// MARK: The inbox

pub fn screen(argument: &ScreenArgument) -> Screen {
    let Some(hub) = Hub::github() else {
        return Screen::new().empty(tr("None of this repository\u{2019}s servers is on GitHub."));
    };
    forget();
    let all = argument.item == ALL;
    inbox(&hub, all)
        .unwrap_or_else(|f| crate::pulls::failed(&f, &hub))
        .choice("", tr_in("notifications", "Unread"))
        .choice(ALL, tr("All"))
}

fn inbox(hub: &Hub, all: bool) -> Result<Screen, Failure> {
    let base = hub.repository.api_base().ok_or(Failure::NotFound)?;
    if hub.login.is_none() {
        return Err(Failure::SignIn);
    }
    let get =
        |path: String, reason: String| hub.send_to("GET", format!("{base}{path}"), "", reason);
    let search = |words: &str, reason: String| -> Result<Vec<Item>, Failure> {
        let text = get(
            format!("search/issues?q={words}&sort=updated&order=desc&per_page={SHOWN}"),
            reason,
        )?;
        Ok(serde_json::from_str::<Found>(&text)
            .map_err(|e| Failure::Said(e.to_string()))?
            .items)
    };
    let review = search(
        "is%3Aopen+is%3Apr+review-requested%3A%40me+archived%3Afalse",
        tr("See the pull requests waiting for your review"),
    )?;
    let mine = search(
        "is%3Aopen+is%3Apr+author%3A%40me+archived%3Afalse",
        tr("See your pull requests"),
    )?;
    let text = get(
        format!(
            "notifications?per_page={SHOWN}{}",
            if all { "&all=true" } else { "" }
        ),
        tr("See your notifications"),
    )?;
    let notifications: Vec<Notification> =
        serde_json::from_str(&text).map_err(|e| Failure::Said(e.to_string()))?;
    let mut screen = Screen::new()
        .empty(tr("Nothing is waiting for you."))
        .empty_symbol("tray");
    if notifications.iter().any(|n| n.unread) {
        screen = screen.toolbar(
            Action::new("account-read-all", tr("Mark All as Read")).symbol("envelope.open"),
        );
    }
    screen = screen.toolbar(crate::pulls::refresh());
    let mut sections = vec![
        Section::new("review", tr("Waiting for Your Review")),
        Section::new("mine", tr("Your Pull Requests")),
        Section::new("notifications", tr("Notifications")),
    ];
    sections[0].rows = review.iter().map(|i| item_row(hub, i)).collect();
    sections[1].rows = mine.iter().map(|i| item_row(hub, i)).collect();
    sections[2].rows = notifications
        .iter()
        .map(|n| notification_row(hub, n, all))
        .collect();
    for section in sections.into_iter().filter(|s| !s.rows.is_empty()) {
        screen = screen.section(section);
    }
    Ok(screen)
}

/// Opens a pull request (`issue`: an issue) of any repository on the site, in the
/// browser: Chita checks the address is GitHub's.
fn open_action(hub: &Hub, repository: &str, number: u64, issue: bool) -> Action {
    let title = tr_with("Open on {site}", &[("site", &hub.site())]);
    let action = if hub.repository.on_github() {
        if issue {
            Action::open_issue(repository, number, title)
        } else {
            Action::open_pull_request(repository, number, title)
        }
    } else {
        Action::new(
            format!(
                "{}{}/{repository}/{}/{number}",
                chita_ext_sdk::OPEN_ON_GITHUB,
                hub.repository.host,
                if issue { "issues" } else { "pull" }
            ),
            title,
        )
    };
    action.symbol("safari")
}

/// Whether `repository` is the one viewed, whose pull requests and issues open in Chita.
fn here(hub: &Hub, repository: &str) -> bool {
    repository.eq_ignore_ascii_case(&hub.repository.full())
}

fn item_row(hub: &Hub, item: &Item) -> ScreenRow {
    let repository = item.repository();
    let author = item.user.as_ref().map_or("", |u| u.login.as_str());
    let draft = item.draft.unwrap_or(false);
    let mut row = ScreenRow::new(format!("inbox:{repository}#{}", item.number), &item.title)
        .subtitle(format!("{repository} #{} \u{00B7} {author}", item.number))
        .symbol("arrow.triangle.pull", if draft { "gray" } else { "green" })
        .time(seconds(&item.updated_at));
    if draft {
        row = row.badge(tr("Draft"));
    }
    let open = open_action(hub, repository, item.number, false);
    if here(hub, repository) {
        let show = Action::show_item(crate::pulls::ONE, &item.number.to_string(), tr("Review"))
            .symbol("eye");
        let primary = show.id.clone();
        row.action(show).action(open).primary(primary)
    } else {
        let primary = open.id.clone();
        row.action(open).primary(primary)
    }
}

/// Why a notification came, in words.
fn reason_words(reason: &str) -> String {
    match reason {
        "review_requested" => tr("Review requested"),
        "mention" => tr("Mentioned"),
        "team_mention" => tr("Your team mentioned"),
        "author" => tr("You opened it"),
        "comment" => tr("You commented"),
        "assign" => tr("Assigned to you"),
        "state_change" => tr("You changed its state"),
        "ci_activity" => tr("Checks"),
        "security_alert" => tr("Security alert"),
        "invitation" => tr("Invitation"),
        "approval_requested" => tr("Approval requested"),
        _ => tr("Watching"),
    }
}

fn notification_row(hub: &Hub, notification: &Notification, all: bool) -> ScreenRow {
    let subject = &notification.subject;
    let repository = notification.repository.full_name.as_str();
    let (symbol, issue) = match subject.kind.as_str() {
        "PullRequest" => ("arrow.triangle.pull", Some(false)),
        "Issue" => ("smallcircle.circle", Some(true)),
        "Release" => ("tag", None),
        "Discussion" => ("bubble.left.and.bubble.right", None),
        "CheckSuite" => ("checkmark.circle", None),
        _ => ("bell", None),
    };
    let number = subject
        .url
        .as_deref()
        .and_then(|url| url.rsplit('/').next())
        .and_then(|n| n.parse::<u64>().ok());
    let mut row = ScreenRow::new(format!("notification:{}", notification.id), &subject.title)
        .subtitle(format!(
            "{repository} \u{00B7} {}",
            reason_words(&notification.reason)
        ))
        .symbol(symbol, if notification.unread { "blue" } else { "gray" })
        .time(seconds(&notification.updated_at));
    if all && notification.unread {
        row = row.badge(tr("Unread"));
    }
    let mut primary = None;
    if let (Some(issue), Some(number)) = (issue, number) {
        if here(hub, repository) {
            let (screen, title) = if issue {
                (crate::issues::ONE, tr("Open"))
            } else {
                (crate::pulls::ONE, tr("Review"))
            };
            let show = Action::show_item(screen, &number.to_string(), title).symbol("eye");
            primary.get_or_insert(show.id.clone());
            row = row.action(show);
        }
        let open = open_action(hub, repository, number, issue);
        primary.get_or_insert(open.id.clone());
        row = row.action(open);
    }
    if notification.unread {
        row = row.action(
            Action::new(
                format!("account-read:{}", notification.id),
                tr("Mark as Read"),
            )
            .symbol("envelope.open"),
        );
    }
    match primary {
        Some(primary) => row.primary(primary),
        None => row,
    }
}

// MARK: Commands

/// The account's commands (`account-…`): marking notifications as read, forking,
/// publishing.
pub fn command(argument: &CommandArgument) -> Option<CommandResult> {
    let command = argument.command.strip_prefix("account-")?;
    if command == "publish" {
        return Some(publish(argument));
    }
    // Notifications are GitHub's, as the inbox shows them; forking is the repository's.
    let hub = if command == "fork" {
        Hub::here()
    } else {
        Hub::github()
    };
    let Some(hub) = hub else {
        return Some(CommandResult::message(if command == "fork" {
            tr(
                "None of this repository\u{2019}s servers is a site Chita knows. If one is on a server of your own, add that server in Settings \u{203A} Accounts.",
            )
        } else {
            tr("None of this repository\u{2019}s servers is on GitHub.")
        }));
    };
    forget();
    let done = match command {
        "fork" => fork(&hub),
        "read-all" => read(&hub, None),
        _ => match command.strip_prefix("read:") {
            Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
                read(&hub, Some(id))
            }
            _ => return None,
        },
    };
    Some(done.unwrap_or_else(|alert| *alert))
}

/// Marks a notification as read (`id`), or all of them.
fn read(hub: &Hub, id: Option<&str>) -> Result<CommandResult, Box<CommandResult>> {
    let Some(base) = hub.repository.api_base() else {
        return Ok(CommandResult::nothing());
    };
    let sent = match id {
        Some(id) => hub.send_to(
            "PATCH",
            format!("{base}notifications/threads/{id}"),
            "",
            tr("Mark a notification as read"),
        ),
        None => hub.send_to(
            "PUT",
            format!("{base}notifications"),
            &json!({ "read": true }).to_string(),
            tr("Mark all your notifications as read"),
        ),
    };
    sent.map(|_| CommandResult::nothing())
        .map_err(|f| hub.alert(&f))
}

/// Whether the account may fork the repository: it's signed in there, on a site that forks
/// from here (Bitbucket's forks are made on its site), and the repository isn't its own.
pub fn may_fork(hub: &Hub) -> bool {
    let Some(me) = hub.login.as_deref() else {
        return false;
    };
    if hub.repository.site == Site::Bitbucket || hub.repository.owner.eq_ignore_ascii_case(me) {
        return false;
    }
    // Not when one of its servers is the account's fork already.
    let settings =
        crate::git_ok(&["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
    !Repository::list(&settings)
        .iter()
        .any(|r| r.host == hub.repository.host && r.owner.eq_ignore_ascii_case(me))
}

/// Forks the repository into the account, then makes the fork `origin` and the original
/// `upstream` when the original was `origin` (pushes go to the fork, pulls come from the
/// original), else adds the fork as a server named after the account.
fn fork(hub: &Hub) -> Result<CommandResult, Box<CommandResult>> {
    let Some(me) = hub.login.clone().filter(|_| may_fork(hub)) else {
        return Ok(CommandResult::message(tr_with(
            "Forking needs your {site} account, on a repository that isn\u{2019}t yours: add it in Settings \u{203A} Accounts.",
            &[("site", &hub.site())],
        )));
    };
    let repository = hub.repository.full();
    let url = format!(
        "{}{}",
        hub.repository.api_root(),
        if hub.repository.site == Site::GitLab {
            "fork"
        } else {
            "forks"
        }
    );
    let reason = tr_with(
        "Fork {repository} into your account",
        &[("repository", &repository)],
    );
    let text = hub
        .send_to("POST", url, "{}", reason)
        .map_err(|f| hub.alert(&f))?;
    let made: Made = serde_json::from_str(&text).unwrap_or_default();
    let (fork, address) = made.place();
    if fork.is_empty() || address.is_empty() {
        return Ok(CommandResult::message(tr_with(
            "{site} didn\u{2019}t say where the fork is.",
            &[("site", &hub.site())],
        )));
    }
    let remotes = crate::git_ok(&["remote"]).unwrap_or_default();
    let remotes: Vec<&str> = remotes.lines().map(str::trim).collect();
    let swap = hub.repository.remote == "origin" && !remotes.contains(&"upstream");
    let name = if swap {
        if let Err(trouble) = crate::rename_server("origin", "upstream") {
            let made = tr_with(
                "The fork is made, but isn\u{2019}t a server here yet: add {address} in **Servers**.",
                &[("address", address)],
            );
            return Ok(trouble.and(&made).into());
        }
        "origin".to_owned()
    } else {
        me.clone()
    };
    if let Err(reason) = chita_ext_sdk::add_own_remote(&name, address).and_then(|out| {
        if out.succeeded() {
            Ok(())
        } else {
            Err(out.stderr)
        }
    }) {
        if swap {
            let _ = crate::git(&["remote", "rename", "--", "upstream", "origin"]);
        }
        let made = tr_with(
            "The fork is made, but isn\u{2019}t a server here yet: add {address} in **Servers**.",
            &[("address", address)],
        );
        return Ok(crate::Trouble::plain(reason).and(&made).into());
    }
    let headline = tr_with(
        "Forked {repository} as {fork}",
        &[("repository", &repository), ("fork", fork)],
    );
    if swap {
        // Pushes go to the fork; the branches still follow the original.
        if let Err(trouble) = crate::git_ok(&["config", "remote.pushDefault", "origin"]) {
            let made = tr(
                "The fork is made: `origin` is now your fork and `upstream` the original. But pushes still go to the original: your settings couldn\u{2019}t be changed.",
            );
            return Ok(trouble.and(&made).into());
        }
        let mut text = tr(
            "`origin` is now your fork and `upstream` the original: pushes go to your fork, and pull requests go into the original.",
        );
        // Git renamed it in the branches that say where they're pushed, too.
        let config = crate::repo::Config::read();
        let elsewhere: Vec<String> = config
            .keys()
            .filter(|key| config.get(key) == Some("upstream"))
            .filter_map(|key| key.strip_prefix("branch.")?.strip_suffix(".pushremote"))
            .map(str::to_owned)
            .collect();
        if !elsewhere.is_empty() {
            text = format!(
                "{text}\n\n{}\n{}",
                tr(
                    "Your settings still send these branches to the original (`branch.<name>.pushRemote`):"
                ),
                crate::said::list_plain(&elsewhere),
            );
        }
        Ok(CommandResult::alert(headline, text))
    } else {
        Ok(CommandResult::alert(
            headline,
            tr_with(
                "Your fork is the server `{name}`.",
                &[("name", &chita_ext_sdk::markdown_escape(&name))],
            ),
        ))
    }
}

/// Whether `name` is one GitHub takes for a repository.
fn repository_name(name: &str) -> bool {
    // Not starting with a dot or a dash: Chita adds no such address as a remote.
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// What GitHub would call a repository made from a folder named `folder`.
fn name_for(folder: &str) -> String {
    let name: String = folder
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_start_matches(['-', '.']).trim_end_matches('-');
    if repository_name(name) {
        name.to_owned()
    } else {
        "repository".to_owned()
    }
}

/// Publishes a repository that's on no site yet: makes a repository of the account's on
/// GitHub, adds it as `origin` and pushes the branch checked out to it.
fn publish(argument: &CommandArgument) -> CommandResult {
    let accounts = chita_ext_sdk::accounts().unwrap_or_default();
    let usable: Vec<String> = accounts
        .iter()
        .filter(|a| a.usable)
        .map(|a| a.login.clone())
        .collect();
    let account = accounts.iter().find(|a| a.current).cloned();
    let Some(mut account) = account else {
        return CommandResult::message(tr(
            "Publishing needs your GitHub account: add it in Settings \u{203A} Accounts.",
        ));
    };
    let remotes = crate::git_ok(&["remote"]).unwrap_or_default();
    if !remotes.trim().is_empty() {
        return CommandResult::message(tr(
            "This repository has a server already: push to it, or add another in Branches.",
        ));
    }
    let root = crate::git_ok(&["rev-parse", "--show-toplevel"]).unwrap_or_default();
    let folder = root.trim().rsplit('/').next().unwrap_or_default();
    if argument.fields.is_empty() {
        // Several accounts: the one it's made in is chosen, the repository's own first.
        let (message, choose) = if usable.len() > 1 {
            (
                tr("Makes a repository in the account on GitHub, then pushes this branch to it."),
                Some(Field::choice(
                    "account",
                    tr("Account"),
                    usable.clone(),
                    account.login.clone(),
                )),
            )
        } else {
            (
                tr_with(
                    "Makes a repository of {account}\u{2019}s on GitHub, then pushes this branch to it.",
                    &[("account", &account.login)],
                ),
                None,
            )
        };
        let mut prompt = Prompt::line(tr("Publish on GitHub"), message, tr("Publish"));
        if let Some(choose) = choose {
            prompt = prompt.field(choose);
        }
        return CommandResult::prompt(
            prompt
                .field(Field::text("name", tr("Name"), name_for(folder)))
                .field(Field::text("description", tr("Description"), ""))
                .field(Field::toggle("private", tr("Private"), true)),
        );
    }
    let field = |id: &str| argument.fields.get(id).map_or("", |v| v.trim());
    let chosen = field("account");
    if !chosen.is_empty() && chosen != account.login {
        // The repository signs in as the one chosen, and its commits carry its identity.
        if !usable.iter().any(|login| login == chosen) {
            return CommandResult::message(tr("Choose one of your GitHub accounts."));
        }
        if let Err(reason) = chita_ext_sdk::use_account(chosen) {
            return CommandResult::message(reason);
        }
        account.login = chosen.to_owned();
    }
    let name = field("name");
    if !repository_name(name) {
        return CommandResult::message(tr(
            "A repository\u{2019}s name has letters, digits, - _ and . only.",
        ));
    }
    let hub = Hub {
        repository: Repository {
            remote: String::new(),
            owner: account.login.clone(),
            name: name.to_owned(),
            site: Site::GitHub,
            host: "github.com".into(),
        },
        login: Some(account.login.clone()),
    };
    let body = json!({
        "name": name,
        "description": field("description"),
        "private": field("private") == "true",
    });
    let reason = tr_with("Make the repository {name} on GitHub", &[("name", name)]);
    let text = match hub.send_to(
        "POST",
        "https://api.github.com/user/repos".into(),
        &serde_json::to_string_pretty(&body).unwrap_or_default(),
        reason,
    ) {
        Ok(text) => text,
        Err(failure) => return *hub.alert(&failure),
    };
    let made: Made = serde_json::from_str(&text).unwrap_or_default();
    let (full, address) = made.place();
    if full.is_empty() || address.is_empty() {
        return CommandResult::message(tr("GitHub didn\u{2019}t say where the repository is."));
    }
    match chita_ext_sdk::add_own_remote("origin", address) {
        Ok(out) if out.succeeded() => {}
        Ok(out) => return CommandResult::message(out.stderr),
        Err(reason) => return CommandResult::message(reason),
    }
    let headline = tr_with("Published as {repository}", &[("repository", full)]);
    let branch = crate::checked_out_now().unwrap_or_default();
    let branch = branch.as_str();
    let committed = crate::git_ok(&["rev-parse", "-q", "--verify", "HEAD"]).is_ok();
    if branch.is_empty() || !committed {
        return CommandResult::alert(headline, tr("Commit, then push to send it."));
    }
    let whole = crate::branch_ref(branch);
    let push = ["push", "-u", "origin", whole.as_str()];
    if let Some(stopped) = crate::send_large_files(&push) {
        return stopped;
    }
    match crate::git(&push) {
        Ok(out) if out.succeeded() => CommandResult::alert(
            headline,
            tr_with(
                "`{branch}` is on GitHub, and pushes go there.",
                &[("branch", &chita_ext_sdk::markdown_escape(branch))],
            ),
        ),
        Ok(out) => crate::failure(&out).into(),
        Err(reason) => CommandResult::message(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_s_name_makes_a_repository_s() {
        assert_eq!(name_for("My Project"), "My-Project");
        assert_eq!(name_for("chita"), "chita");
        assert_eq!(name_for("été"), "t");
        assert_eq!(name_for("..."), "repository");
        assert_eq!(name_for(".."), "repository");
        assert_eq!(name_for(".dotfiles"), "dotfiles");
        assert!(!repository_name(".dotfiles"));
        assert!(!repository_name("-x"));
        assert_eq!(name_for("   "), "repository");
        assert!(repository_name("a.b_c-d"));
        assert!(!repository_name("a/b"));
        assert!(!repository_name(""));
    }
}

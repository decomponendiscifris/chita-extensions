//! A GitHub repository's issues (the list, one with its conversation, a new one, closing
//! and opening again) and its releases (the list with their notes, a new one for a tag,
//! taking one away).

use crate::github::{Failure, Hub, forget, seconds};
use crate::pulls::{failed, readable, refresh};
use chita_ext_sdk::{
    Action, CommandArgument, CommandResult, Composer, Field, MORE, Post, Prompt, Screen,
    ScreenArgument, ScreenRow, Section, tr, tr_in, tr_with,
};
use serde::Deserialize;
use serde_json::json;

/// The screen listing issues, the one about one of them, and the one listing releases.
pub const LIST: &str = "issues";
pub const ONE: &str = "issue";
pub const RELEASES: &str = "releases";

const CLOSED: &str = "closed";
/// How many are listed first; each Show More doubles it, up to 100.
const FIRST: usize = 30;

/// How many pages of a hundred are read to fill a list that pull requests take most of.
const PAGES_READ: usize = 5;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct User {
    login: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Label {
    name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Milestone {
    number: u64,
    title: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Issue {
    number: u64,
    title: String,
    body: Option<String>,
    state: String,
    state_reason: Option<String>,
    user: Option<User>,
    labels: Vec<Label>,
    assignees: Vec<User>,
    milestone: Option<Milestone>,
    comments: u64,
    created_at: String,
    updated_at: String,
    /// GitHub lists pull requests with the issues: they have this.
    pull_request: Option<serde_json::Value>,
}

impl Issue {
    fn open(&self) -> bool {
        self.state == "open"
    }

    fn author(&self) -> String {
        login(&self.user)
    }

    /// Green open, purple done, gray not planned or a duplicate, as GitHub shows them.
    fn symbol(&self) -> (&'static str, &'static str) {
        match (self.open(), self.state_reason.as_deref()) {
            (true, _) => ("smallcircle.circle", "green"),
            (false, Some("not_planned" | "duplicate")) => ("slash.circle", "gray"),
            (false, _) => ("checkmark.circle", "purple"),
        }
    }

    fn labels(&self) -> String {
        let names = self
            .labels
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>();
        crate::said::listed(&names)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Comment {
    user: Option<User>,
    body: Option<String>,
    created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Release {
    id: u64,
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    author: Option<User>,
    created_at: String,
    published_at: Option<String>,
}

impl Release {
    fn title(&self) -> String {
        self.name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| self.tag_name.clone())
    }

    fn time(&self) -> i64 {
        seconds(self.published_at.as_deref().unwrap_or(&self.created_at))
    }
}

fn login(user: &Option<User>) -> String {
    // An account that's gone.
    user.as_ref()
        .map_or_else(|| "ghost".into(), |u| u.login.clone())
}

// MARK: Screens

/// The screens about issues and releases.
pub fn screen(argument: &ScreenArgument) -> Screen {
    // Releases are GitHub's; issues GitHub's or GitLab's.
    let hub = if argument.screen == RELEASES {
        Hub::github()
    } else {
        Hub::with_issues()
    };
    let Some(hub) = hub else {
        return Screen::new().empty(if argument.screen == RELEASES {
            tr("None of this repository\u{2019}s servers is on GitHub.")
        } else {
            tr("None of this repository\u{2019}s servers is a site whose issues Chita shows. If one is on a server of your own, add that server in Settings \u{203A} Accounts.")
        });
    };
    // Read from GitHub each time they're shown, not from what was kept.
    forget();
    match argument.screen.as_str() {
        LIST => list_screen(argument, &hub)
            .unwrap_or_else(|f| failed(&f, &hub))
            .choice("", tr_in("issues", "Open"))
            .choice(CLOSED, tr_in("issues", "Closed")),
        RELEASES => releases_screen(argument, &hub).unwrap_or_else(|f| failed(&f, &hub)),
        _ => match argument.item.parse() {
            Ok(number) => one_screen(&hub, number).unwrap_or_else(|f| failed(&f, &hub)),
            Err(_) => Screen::new()
                .empty(tr("Choose one in Issues."))
                .toolbar(Action::show_screen(LIST, tr("Issues")).symbol("smallcircle.circle")),
        },
    }
}

fn reading_list(hub: &Hub) -> String {
    tr_with(
        "See the issues of {repository}",
        &[("repository", &hub.repository.full())],
    )
}

fn list_screen(argument: &ScreenArgument, hub: &Hub) -> Result<Screen, Failure> {
    let closed = argument.item == CLOSED;
    let limit = (FIRST << argument.more.min(8)).min(100);
    let path = format!(
        "issues?state={}&sort=updated&direction=desc&per_page={limit}",
        if closed { CLOSED } else { "open" }
    );
    let all: Vec<Issue> = hub.get(&path, &reading_list(hub))?;
    let mut more = all.len() == limit;
    // Pull requests count towards the page but have their own screen: a page of them alone
    // isn't the end of the issues.
    let mut list: Vec<Issue> = all
        .into_iter()
        .filter(|i| i.pull_request.is_none())
        .collect();
    if more && list.len() < limit {
        let path = path.replace(&format!("per_page={limit}"), "per_page=100");
        list.clear();
        for page in 1..=PAGES_READ {
            let read: Vec<Issue> = hub.get(&format!("{path}&page={page}"), &reading_list(hub))?;
            more = read.len() == 100;
            list.extend(read.into_iter().filter(|i| i.pull_request.is_none()));
            if !more || list.len() >= limit {
                break;
            }
        }
        more |= list.len() > limit;
        list.truncate(limit);
    }
    let more = more && limit < 100;
    let mut screen = Screen::new()
        .inspector("issue-summary")
        .detail_beside()
        .empty(if closed {
            tr("No closed issues.")
        } else {
            tr("No open issues.")
        });
    if hub.login.is_some() {
        screen = screen.toolbar(
            Action::new("issue-new", tr("New Issue\u{2026}"))
                .symbol("plus")
                .prominent(),
        );
    }
    screen = screen.toolbar(refresh());
    let me = hub.login.as_deref();
    let is_me = |login: &str| me.is_some_and(|me| login.eq_ignore_ascii_case(me));
    let mut sections = if closed {
        vec![Section::new("closed", tr_in("issues", "Closed"))]
    } else {
        vec![
            Section::new("assigned", tr("Assigned to You")),
            Section::new("mine", tr_in("issues", "Yours")),
            Section::new("others", tr_in("issues", "Others")),
        ]
    };
    for issue in &list {
        let place = match () {
            () if closed => 0,
            () if issue.assignees.iter().any(|a| is_me(&a.login)) => 0,
            () if is_me(&issue.author()) => 1,
            () => 2,
        };
        sections[place].rows.push(list_row(hub, issue));
    }
    sections.retain(|s| !s.rows.is_empty());
    if let [one] = sections.as_mut_slice()
        && one.id == "others"
    {
        one.title = tr("Open Issues");
    }
    if more && let Some(last) = sections.pop() {
        sections.push(last.action(Action::new(MORE, tr("Show More"))));
    }
    for section in sections {
        screen = screen.section(section);
    }
    Ok(screen)
}

fn list_row(hub: &Hub, issue: &Issue) -> ScreenRow {
    let (symbol, color) = issue.symbol();
    let id = issue.number.to_string();
    let show = Action::show_item(ONE, &id, tr("Open")).symbol("text.bubble");
    let primary = show.id.clone();
    let mut line = vec![format!("#{id}"), issue.author()];
    // The icon's state in words too, for whoever doesn't see it.
    if let Some(state) = closed_state(issue) {
        line.push(state);
    }
    if issue.comments > 0 {
        line.push(comments(issue.comments));
    }
    let mut row = ScreenRow::new(format!("issue:{id}"), &issue.title)
        .subtitle(line.join(" \u{00B7} "))
        .symbol(symbol, color)
        .time(seconds(&issue.updated_at))
        .action(show)
        .action(github_action(hub, issue.number));
    if let Some(first) = issue.labels.first() {
        row = row.badge(&first.name);
    }
    row.primary(primary)
}

/// How a closed issue was closed, in words (only "closed" when the site doesn't say);
/// `None` while it's open.
fn closed_state(issue: &Issue) -> Option<String> {
    match (issue.open(), issue.state_reason.as_deref()) {
        (true, _) => None,
        (false, Some("not_planned")) => Some(tr("closed as not planned")),
        (false, Some("duplicate")) => Some(tr("closed as a duplicate")),
        (false, Some("completed")) => Some(tr("closed as done")),
        (false, _) => Some(tr_in("issue", "closed")),
    }
}

fn comments(count: u64) -> String {
    match count {
        0 => tr("No comments yet"),
        1 => tr("1 comment"),
        n => tr_with("{count} comments", &[("count", &n.to_string())]),
    }
}

fn github_action(hub: &Hub, number: u64) -> Action {
    hub.repository.open_action(number, true).symbol("safari")
}

fn reading(hub: &Hub, number: u64) -> String {
    tr_with(
        "See issue {number} of {repository}",
        &[
            ("number", &number.to_string()),
            ("repository", &hub.repository.full()),
        ],
    )
}

fn one(hub: &Hub, number: u64) -> Result<Issue, Failure> {
    hub.get(&format!("issues/{number}"), &reading(hub, number))
}

fn one_screen(hub: &Hub, number: u64) -> Result<Screen, Failure> {
    let issue = one(hub, number)?;
    Ok(one_described(hub, &issue))
}

fn one_described(hub: &Hub, issue: &Issue) -> Screen {
    let (symbol, color) = issue.symbol();
    let mut line = vec![format!("#{}", issue.number), issue.author()];
    if let Some(state) = closed_state(issue) {
        line.push(state);
    }
    if !issue.labels.is_empty() {
        line.push(issue.labels());
    }
    if let Some(milestone) = &issue.milestone {
        line.push(milestone.title.clone());
    }
    let mut screen = Screen::new()
        .heading(&issue.title, line.join(" \u{00B7} "), symbol, color)
        .inspector("issue-detail")
        .detail_beside();
    if hub.login.is_some() {
        let says_why = hub.repository.site == crate::github::Site::GitHub;
        screen = screen.toolbar(if issue.open() {
            close_menu(says_why)
        } else {
            Action::new("issue-reopen", tr("Reopen")).symbol("arrow.uturn.backward.circle")
        });
        let mut labels = Action::new("issue-labels", tr("Labels\u{2026}")).group("edit");
        labels.symbol = "tag".into();
        let mut assign = Action::new("issue-assign", tr("Assign\u{2026}")).group("edit");
        assign.symbol = "person.badge.plus".into();
        let mut milestone = Action::new("issue-milestone", tr("Milestone\u{2026}")).group("edit");
        milestone.symbol = "flag".into();
        screen = screen.toolbar(
            Action::new("issue-edit-menu", tr("Edit"))
                .symbol("pencil")
                .menu(vec![labels, assign, milestone]),
        );
    }
    screen = screen
        .toolbar(github_action(hub, issue.number))
        .toolbar(refresh());
    let talk = ScreenRow::new("talk", tr("Conversation"))
        .subtitle(comments(issue.comments))
        .symbol("bubble.left.and.bubble.right", "blue")
        .time(seconds(&issue.updated_at));
    screen = screen.section(Section::new("overview", tr("Overview")).row(talk));
    if !issue.assignees.is_empty() {
        let mut people = Section::new("assignees", tr("Assigned To"));
        for person in &issue.assignees {
            people = people.row(
                ScreenRow::new(format!("person:{}", person.login), &person.login)
                    .symbol("person.crop.circle", "gray"),
            );
        }
        screen = screen.section(people);
    }
    if hub.login.is_some() {
        screen = screen.composer(Composer::new(
            tr("Write a comment"),
            Action::new("issue-comment", tr("Comment")).symbol("bubble.left"),
        ));
    }
    screen
}

/// Close as Done or as Not Planned on GitHub; GitLab, Gitea and Forgejo close an issue
/// without saying why.
fn close_menu(says_why: bool) -> Action {
    if !says_why {
        return Action::new("issue-close:completed", tr("Close")).symbol("checkmark.circle");
    }
    let mut done = Action::new("issue-close:completed", tr("Close as Done")).group("close");
    done.symbol = "checkmark.circle".into();
    let mut not_planned =
        Action::new("issue-close:not_planned", tr("Close as Not Planned")).group("close");
    not_planned.symbol = "slash.circle".into();
    Action::new("issue-close-menu", tr("Close"))
        .symbol("checkmark.circle")
        .menu(vec![done, not_planned])
}

fn description(issue: &Issue) -> Post {
    let text = readable(issue.body.as_deref().unwrap_or_default());
    Post::new(
        issue.author(),
        if text.is_empty() {
            format!("*{}*", tr("No description."))
        } else {
            text
        },
    )
    .did(tr_in("issue", "opened this"))
    .time(seconds(&issue.created_at))
    .symbol("smallcircle.circle", "green")
}

// MARK: Releases

fn releases_screen(argument: &ScreenArgument, hub: &Hub) -> Result<Screen, Failure> {
    let limit = (FIRST << argument.more.min(8)).min(100);
    let reason = tr_with(
        "See the releases of {repository}",
        &[("repository", &hub.repository.full())],
    );
    let list: Vec<Release> = hub.get(&format!("releases?per_page={limit}"), &reason)?;
    let more = list.len() == limit && limit < 100;
    let mut screen = Screen::new()
        .inspector("release-notes")
        .detail_beside()
        .empty(tr("No releases yet: make one from a tag."));
    if hub.login.is_some() {
        screen = screen.toolbar(
            Action::new("release-new", tr("New Release\u{2026}"))
                .symbol("plus")
                .prominent(),
        );
    }
    screen = screen.toolbar(refresh());
    // The newest that's neither a draft nor a pre-release is the latest, as GitHub says.
    let latest = list
        .iter()
        .find(|r| !r.draft && !r.prerelease)
        .map(|r| r.id);
    let mut section = Section::new("releases", tr("Releases"));
    for release in &list {
        let mut row = ScreenRow::new(format!("release:{}", release.id), release.title())
            .subtitle(format!(
                "{} \u{00B7} {}",
                release.tag_name,
                login(&release.author)
            ))
            .symbol(
                "shippingbox",
                if Some(release.id) == latest {
                    "green"
                } else {
                    "gray"
                },
            )
            .time(release.time())
            .action(
                hub.repository
                    .release_action(&release.tag_name)
                    .symbol("safari"),
            );
        let badge = match () {
            () if release.draft => Some(tr("Draft")),
            () if release.prerelease => Some(tr("Pre-release")),
            () if Some(release.id) == latest => Some(tr("Latest")),
            () => None,
        };
        if let Some(badge) = badge {
            row = row.badge(badge);
        }
        if hub.login.is_some() {
            row = row.action(
                Action::new("release-edit", tr("Edit Release\u{2026}"))
                    .symbol("pencil")
                    .for_one(),
            );
            row = row.action(
                Action::new("release-delete", tr("Delete Release\u{2026}"))
                    .symbol("trash")
                    .destructive(tr_with(
                        "Delete the release {release} on {site}? Its tag {tag} stays.",
                        &[
                            ("release", &release.title()),
                            ("tag", &release.tag_name),
                            ("site", &hub.site()),
                        ],
                    )),
            );
        }
        section = section.row(row);
    }
    if more {
        section = section.action(Action::new(MORE, tr("Show More")));
    }
    Ok(screen.section(section))
}

fn release_post(release: &Release) -> Post {
    let text = readable(release.body.as_deref().unwrap_or_default());
    Post::new(
        login(&release.author),
        if text.is_empty() {
            format!("*{}*", tr("No notes."))
        } else {
            text
        },
    )
    .did(tr_with("released {tag}", &[("tag", &release.tag_name)]))
    .time(release.time())
    .symbol("shippingbox", "green")
}

// MARK: Commands

/// Commands that only show something.
pub fn only_looks(command: &str) -> bool {
    matches!(command, "issue-summary" | "issue-detail" | "release-notes")
}

/// A command about issues (`issue-…`) or releases (`release-…`); `None` for any other.
pub fn command(argument: &CommandArgument) -> Option<CommandResult> {
    let command = argument.command.as_str();
    if !command.starts_with("issue-") && !command.starts_with("release-") {
        return None;
    }
    let hub = if command.starts_with("release-") {
        Hub::github()
    } else {
        Hub::with_issues()
    };
    let Some(hub) = hub else {
        return Some(CommandResult::message(if command.starts_with("release-") {
            tr("None of this repository\u{2019}s servers is on GitHub.")
        } else {
            tr(
                "None of this repository\u{2019}s servers is a site whose issues Chita shows. If one is on a server of your own, add that server in Settings \u{203A} Accounts.",
            )
        }));
    };
    if !only_looks(command) {
        forget();
    }
    let done = match command {
        "issue-new" => new_issue(&hub, argument),
        "release-new" => new_release(&hub, argument),
        "release-notes" => Ok(notes(&hub, argument)),
        "release-delete" => delete_release(&hub, argument),
        "release-edit" => edit_release(&hub, argument),
        _ => match number(argument) {
            None => Ok(CommandResult::message(tr("Choose an issue first."))),
            Some(number) => act(&hub, number, command, argument),
        },
    };
    Some(done.unwrap_or_else(|alert| *alert))
}

fn number(argument: &CommandArgument) -> Option<u64> {
    argument
        .rows
        .iter()
        .find_map(|r| r.strip_prefix("issue:")?.parse().ok())
        .or_else(|| argument.item.parse().ok())
}

fn act(
    hub: &Hub,
    number: u64,
    command: &str,
    argument: &CommandArgument,
) -> Result<CommandResult, Box<CommandResult>> {
    let n = number.to_string();
    let repository = hub.repository.full();
    let names = [("number", n.as_str()), ("repository", repository.as_str())];
    let shown = |result: Result<CommandResult, Failure>| {
        Ok(result.unwrap_or_else(|f| {
            CommandResult::message(f.text(&hub.repository, hub.login.as_deref()))
        }))
    };
    match command {
        "issue-summary" => shown(one(hub, number).map(|issue| {
            CommandResult::posts(
                format!("#{number} {}", issue.title),
                vec![description(&issue)],
            )
        })),
        "issue-detail" => shown(conversation(hub, number)),
        "issue-comment" => {
            let text = argument.input.as_deref().map(str::trim).unwrap_or_default();
            if text.is_empty() {
                return Ok(CommandResult::nothing());
            }
            hub.change(
                "POST",
                &format!("issues/{number}/comments"),
                &json!({ "body": text }),
                tr_with("Comment on issue {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing().clearing_input())
        }
        "issue-labels" | "issue-assign" | "issue-milestone" => {
            edit_issue(hub, number, command, argument)
        }
        "issue-reopen" => {
            hub.change(
                "PATCH",
                &format!("issues/{number}"),
                &json!({ "state": "open" }),
                tr_with("Reopen issue {number} of {repository}", &names),
            )?;
            Ok(CommandResult::nothing())
        }
        other => match other.strip_prefix("issue-close:") {
            Some(reason @ ("completed" | "not_planned")) => {
                hub.change(
                    "PATCH",
                    &format!("issues/{number}"),
                    &json!({ "state": "closed", "state_reason": reason }),
                    tr_with("Close issue {number} of {repository}", &names),
                )?;
                Ok(CommandResult::nothing())
            }
            _ => Ok(CommandResult::message(tr_with(
                "The Git extension has no command {command}.",
                &[("command", &argument.command)],
            ))),
        },
    }
}

/// Labels…, Assign… and Milestone…: a form with what the repository has, what the issue has
/// checked; then the issue changed to what's checked.
fn edit_issue(
    hub: &Hub,
    number: u64,
    command: &str,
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
    let reason = reading(hub, number);
    // What the issue has now, with what's checked and without what's unchecked: one the
    // form didn't show stays as it is.
    let checked = |prefix: &str, now: Vec<String>| -> Vec<String> {
        let field = |name: &str| argument.fields.get(&format!("{prefix}{name}"));
        let mut chosen: Vec<String> = now
            .into_iter()
            .filter(|name| field(name).is_none_or(|v| v == "true"))
            .collect();
        for (key, value) in &argument.fields {
            if let Some(name) = key.strip_prefix(prefix)
                && value == "true"
                && !chosen.iter().any(|c| c == name)
            {
                chosen.push(name.to_owned());
            }
        }
        chosen
    };
    let change = |body: serde_json::Value| -> Result<CommandResult, Box<CommandResult>> {
        hub.change(
            "PATCH",
            &format!("issues/{number}"),
            &body,
            tr_with("Change issue {number} of {repository}", &names),
        )?;
        Ok(CommandResult::nothing())
    };
    let asking = argument.fields.is_empty();
    match command {
        "issue-labels" if asking => {
            let issue = one(hub, number).map_err(shown)?;
            let (mut labels, _): (Vec<Label>, bool) =
                hub.get_all("labels", &reason).map_err(shown)?;
            // The issue's own too: an organization's, or one past the pages read.
            for label in &issue.labels {
                if !labels.iter().any(|l| l.name == label.name) {
                    labels.push(label.clone());
                }
            }
            if labels.is_empty() {
                return Ok(CommandResult::message(tr(
                    "This repository has no labels yet.",
                )));
            }
            let mut prompt = Prompt::line(
                tr_with("Labels of #{number}", &names),
                tr("The issue gets the labels checked."),
                tr("Save"),
            );
            for label in labels {
                let on = issue.labels.iter().any(|l| l.name == label.name);
                prompt = prompt.field(Field::toggle(
                    format!("label:{}", label.name),
                    label.name,
                    on,
                ));
            }
            Ok(CommandResult::prompt(prompt))
        }
        "issue-labels" => {
            let now = one(hub, number).map_err(shown)?;
            let names = now.labels.into_iter().map(|l| l.name).collect();
            change(json!({ "labels": checked("label:", names) }))
        }
        "issue-assign" if asking => {
            let issue = one(hub, number).map_err(shown)?;
            let (mut people, _): (Vec<User>, bool) =
                hub.get_all("assignees", &reason).map_err(shown)?;
            // Those assigned too, whether or not they're among those listed.
            for person in &issue.assignees {
                if !people
                    .iter()
                    .any(|p| p.login.eq_ignore_ascii_case(&person.login))
                {
                    people.push(person.clone());
                }
            }
            if people.is_empty() {
                return Ok(CommandResult::message(tr("No one can be assigned here.")));
            }
            let mut prompt = Prompt::line(
                tr_with("Assign #{number}", &names),
                tr("Those checked work on it."),
                tr("Save"),
            );
            for person in people {
                let on = issue
                    .assignees
                    .iter()
                    .any(|a| a.login.eq_ignore_ascii_case(&person.login));
                prompt = prompt.field(Field::toggle(
                    format!("person:{}", person.login),
                    person.login,
                    on,
                ));
            }
            Ok(CommandResult::prompt(prompt))
        }
        "issue-assign" => {
            let now = one(hub, number).map_err(shown)?;
            let logins = now.assignees.into_iter().map(|a| a.login).collect();
            change(json!({ "assignees": checked("person:", logins) }))
        }
        "issue-milestone" if asking => {
            let issue = one(hub, number).map_err(shown)?;
            let (milestones, _): (Vec<Milestone>, bool) =
                hub.get_all("milestones", &reason).map_err(shown)?;
            if milestones.is_empty() && issue.milestone.is_none() {
                return Ok(CommandResult::message(tr(
                    "This repository has no open milestones.",
                )));
            }
            let none = tr_in("milestone", "None");
            let mut choices = vec![none.clone()];
            choices.extend(milestones.iter().map(|m| m.title.clone()));
            let now = issue.milestone.map_or(none, |m| m.title);
            // The one it has may be closed, and so not among the open ones.
            if !choices.contains(&now) {
                choices.push(now.clone());
            }
            Ok(CommandResult::prompt(
                Prompt::line(
                    tr_with("Milestone of #{number}", &names),
                    String::new(),
                    tr("Save"),
                )
                .field(Field::choice("milestone", tr("Milestone"), choices, now)),
            ))
        }
        _ => {
            let chosen = argument.fields.get("milestone").map_or("", |v| v.as_str());
            let (milestones, _): (Vec<Milestone>, bool) =
                hub.get_all("milestones", &reason).map_err(shown)?;
            if chosen == tr_in("milestone", "None") {
                return change(json!({ "milestone": null }));
            }
            let found = milestones.into_iter().find(|m| m.title == chosen);
            match found {
                Some(milestone) => change(json!({ "milestone": milestone.number })),
                // The one it has, closed: nothing to change.
                None if one(hub, number)
                    .map_err(shown)?
                    .milestone
                    .is_some_and(|m| m.title == chosen) =>
                {
                    Ok(CommandResult::nothing())
                }
                None => Ok(CommandResult::message(tr(
                    "That isn\u{2019}t one of the choices.",
                ))),
            }
        }
    }
}

/// The issue's description and its comments, oldest first.
fn conversation(hub: &Hub, number: u64) -> Result<CommandResult, Failure> {
    let issue = one(hub, number)?;
    let (comments, _): (Vec<Comment>, bool) =
        hub.get_all(&format!("issues/{number}/comments"), &reading(hub, number))?;
    let mut said = vec![description(&issue)];
    said.extend(comments.iter().map(|c| {
        Post::new(
            login(&c.user),
            readable(c.body.as_deref().unwrap_or_default()),
        )
        .did(tr("commented"))
        .time(seconds(&c.created_at))
        .symbol("bubble.left", "gray")
    }));
    Ok(CommandResult::posts("", said))
}

fn new_issue(hub: &Hub, argument: &CommandArgument) -> Result<CommandResult, Box<CommandResult>> {
    if argument.fields.is_empty() {
        return Ok(CommandResult::prompt(
            Prompt::line(
                tr("New Issue"),
                tr_with(
                    "In {repository}, for everyone who can see it.",
                    &[("repository", &hub.repository.full())],
                ),
                tr("Open Issue"),
            )
            .field(Field::text("title", tr("Title"), ""))
            .field(Field::editor("text", tr("Description"), "")),
        ));
    }
    let field = |id: &str| argument.fields.get(id).map_or("", |v| v.trim());
    if field("title").is_empty() {
        return Ok(CommandResult::message(tr("An issue needs a title.")));
    }
    let text = hub.change(
        "POST",
        "issues",
        &json!({ "title": field("title"), "body": field("text") }),
        tr_with(
            "Open an issue in {repository}",
            &[("repository", &hub.repository.full())],
        ),
    )?;
    let made: Issue = serde_json::from_str(&text).unwrap_or_default();
    Ok(if made.number == 0 {
        CommandResult::screen(LIST)
    } else {
        CommandResult::screen(format!("{ONE}/{}", made.number))
    })
}

fn release_id(argument: &CommandArgument) -> Option<u64> {
    argument
        .rows
        .iter()
        .find_map(|r| r.strip_prefix("release:")?.parse().ok())
}

fn notes(hub: &Hub, argument: &CommandArgument) -> CommandResult {
    let Some(id) = release_id(argument) else {
        return CommandResult::nothing();
    };
    let reason = tr_with(
        "See the releases of {repository}",
        &[("repository", &hub.repository.full())],
    );
    match hub.get::<Release>(&format!("releases/{id}"), &reason) {
        Ok(release) => CommandResult::posts(release.title(), vec![release_post(&release)]),
        Err(f) => CommandResult::message(f.text(&hub.repository, hub.login.as_deref())),
    }
}

fn delete_release(
    hub: &Hub,
    argument: &CommandArgument,
) -> Result<CommandResult, Box<CommandResult>> {
    let Some(id) = release_id(argument) else {
        return Ok(CommandResult::message(tr("Choose a release first.")));
    };
    hub.change(
        "DELETE",
        &format!("releases/{id}"),
        &serde_json::Value::Null,
        tr_with(
            "Delete a release of {repository}",
            &[("repository", &hub.repository.full())],
        ),
    )?;
    Ok(CommandResult::nothing())
}

/// Edit Release: its title, notes, and whether it's a pre-release or a draft.
fn edit_release(
    hub: &Hub,
    argument: &CommandArgument,
) -> Result<CommandResult, Box<CommandResult>> {
    let Some(id) = release_id(argument) else {
        return Ok(CommandResult::message(tr("Choose a release first.")));
    };
    let repository = hub.repository.full();
    if argument.fields.is_empty() {
        let reason = tr_with(
            "See the releases of {repository}",
            &[("repository", &repository)],
        );
        let release: Release = hub.get(&format!("releases/{id}"), &reason).map_err(|f| {
            Box::new(CommandResult::message(
                f.text(&hub.repository, hub.login.as_deref()),
            ))
        })?;
        return Ok(CommandResult::prompt(
            Prompt::line(
                tr_with("Edit {release}", &[("release", &release.title())]),
                tr_with(
                    "On {site}, in {repository}, for everyone who can see it. Its tag {tag} stays.",
                    &[
                        ("site", &hub.site()),
                        ("repository", &repository),
                        ("tag", &release.tag_name),
                    ],
                ),
                tr("Save"),
            )
            .field(Field::text("title", tr("Title"), release.title()))
            .field(Field::editor(
                "text",
                tr("Notes"),
                release.body.clone().unwrap_or_default(),
            ))
            .field(Field::toggle(
                "prerelease",
                tr("Pre-release"),
                release.prerelease,
            ))
            .field(Field::toggle(
                "draft",
                tr("Draft, not shown to others yet"),
                release.draft,
            )),
        ));
    }
    let field = |id: &str| argument.fields.get(id).map_or("", |v| v.trim());
    hub.change(
        "PATCH",
        &format!("releases/{id}"),
        &json!({
            "name": field("title"),
            "body": field("text"),
            "prerelease": field("prerelease") == "true",
            "draft": field("draft") == "true",
        }),
        tr_with(
            "Change a release of {repository}",
            &[("repository", &repository)],
        ),
    )?;
    Ok(CommandResult::nothing())
}

/// The tags here, the highest version first (v1.10 before v1.9).
fn tags() -> Vec<String> {
    crate::git_ok(&[
        "for-each-ref",
        "--sort=-v:refname",
        "--format=%(refname:lstrip=2)",
        "refs/tags",
    ])
    .map(|out| out.lines().map(str::to_owned).collect())
    .unwrap_or_default()
}

fn new_release(hub: &Hub, argument: &CommandArgument) -> Result<CommandResult, Box<CommandResult>> {
    let tags = tags();
    if tags.is_empty() {
        return Ok(CommandResult::message(tr(
            "A release is made from a tag: make one in History first.",
        )));
    }
    if argument.fields.is_empty() {
        // The tag it was asked from, else the newest.
        let asked = argument
            .rows
            .iter()
            .find_map(|r| r.strip_prefix("tag:"))
            .filter(|t| tags.iter().any(|tag| tag == t))
            .unwrap_or(&tags[0])
            .to_owned();
        return Ok(CommandResult::prompt(
            Prompt::line(
                tr("New Release"),
                tr_with(
                    "On {site}, in {repository}, for everyone who can see it.",
                    &[
                        ("site", &hub.site()),
                        ("repository", &hub.repository.full()),
                    ],
                ),
                tr("Publish Release"),
            )
            .field(Field::choice(
                "tag",
                tr("From Tag"),
                tags.clone(),
                asked.clone(),
            ))
            .field(Field::text("title", tr("Title"), asked))
            .field(Field::editor("text", tr("Notes"), ""))
            .field(Field::toggle(
                "generate",
                tr("Add notes from merged pull requests"),
                true,
            ))
            .field(Field::toggle("prerelease", tr("Pre-release"), false))
            .field(Field::toggle(
                "draft",
                tr("Draft, not shown to others yet"),
                false,
            )),
        ));
    }
    let field = |id: &str| argument.fields.get(id).map_or("", |v| v.trim());
    let tag = field("tag");
    if !tags.iter().any(|t| t == tag) {
        return Ok(CommandResult::message(tr("Choose a tag.")));
    }
    // The tag's commit: GitHub makes the tag there if the server hasn't got it yet.
    let Ok(commit) = crate::git_ok(&["rev-list", "-n", "1", "--end-of-options", tag]) else {
        return Ok(CommandResult::message(tr("Choose a tag.")));
    };
    let title = if field("title").is_empty() {
        tag
    } else {
        field("title")
    };
    let body = json!({
        "tag_name": tag,
        "target_commitish": commit.trim(),
        "name": title,
        "body": field("text"),
        "generate_release_notes": field("generate") == "true",
        "prerelease": field("prerelease") == "true",
        "draft": field("draft") == "true",
    });
    hub.change(
        "POST",
        "releases",
        &body,
        tr_with(
            "Publish a release of {repository}",
            &[("repository", &hub.repository.full())],
        ),
    )?;
    Ok(CommandResult::screen(RELEASES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_requests_are_not_listed_as_issues_and_states_have_their_colors() {
        let said = r#"[{"number":1,"title":"Bug","state":"open","user":{"login":"a"},"labels":[{"name":"bug"}]},
            {"number":2,"title":"PR","state":"open","pull_request":{"url":"x"}},
            {"number":3,"title":"Old","state":"closed","state_reason":"not_planned"}]"#;
        let list: Vec<Issue> = serde_json::from_str(said).unwrap();
        assert!(list[1].pull_request.is_some());
        assert_eq!(list[0].symbol(), ("smallcircle.circle", "green"));
        assert_eq!(list[2].symbol(), ("slash.circle", "gray"));
        assert_eq!(list[0].labels(), "bug");
    }

    #[test]
    fn a_closed_issue_says_why_only_when_its_site_did() {
        let closed = |reason: Option<&str>| {
            closed_state(&Issue {
                state: "closed".into(),
                state_reason: reason.map(str::to_owned),
                ..Default::default()
            })
            .unwrap()
        };
        assert_eq!(closed(Some("completed")), "closed as done");
        assert_eq!(closed(Some("not_planned")), "closed as not planned");
        assert_eq!(closed(Some("duplicate")), "closed as a duplicate");
        // GitLab, Gitea and Forgejo don't say.
        assert_eq!(closed(None), "closed");
        let open = Issue {
            state: "open".into(),
            ..Default::default()
        };
        assert_eq!(closed_state(&open), None);
    }

    #[test]
    fn a_release_without_a_name_is_called_by_its_tag() {
        let r: Release = serde_json::from_str(r#"{"id":1,"tag_name":"v1.0","name":"  "}"#).unwrap();
        assert_eq!(r.title(), "v1.0");
    }
}

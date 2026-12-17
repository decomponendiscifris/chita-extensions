//! GitLab's merge requests and Bitbucket's pull requests, as GitHub's: a request written
//! as GitHub's (`pulls/3/files`) is made as theirs, and what they answer is made what GitHub
//! would have, so the pull request screens show all three the same way. What one of them
//! has no way to do says so.

use crate::github::{Failure, Hub, Site, answered};
use chita_ext_sdk::{Connection, tr, tr_with};
use serde_json::{Value, json};
use std::cell::RefCell;

thread_local! {
    /// What was asked and answered, by address, until [`forget`]: a merge request's
    /// discussions give its conversation and its comments on lines alike.
    /// With each, whether its `Link` header names a next page (`None`: it has none).
    static KEPT: RefCell<Vec<(String, String, Option<bool>)>> = const { RefCell::new(Vec::new()) };
    /// GitLab's discussion of each comment, by the comment's id: a reply goes to it.
    static DISCUSSIONS: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
}

/// How many answers are kept.
const KEEP: usize = 40;
/// The most of GitLab's pages of a hundred read for the project's members, labels and
/// milestones, and for an issue's notes; the most comments of an issue shown.
const MEMBER_PAGES: usize = 20;
const LIST_PAGES: usize = 10;
const NOTE_PAGES: usize = 20;
const NOTES: usize = 300;
/// The most Bitbucket gives at once.
const PAGE_LEN: usize = 50;

pub fn forget() {
    KEPT.with(|k| k.borrow_mut().clear());
}

/// The request GitHub's `path` is, made to the hub's site; GitHub's answer.
pub fn send(
    hub: &Hub,
    method: &str,
    path: &str,
    body: &str,
    reason: String,
) -> Result<String, Failure> {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let param = |key: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
    };
    let page: usize = param("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let limit: usize = param("per_page").and_then(|p| p.parse().ok()).unwrap_or(30);
    let body: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).map_err(|e| Failure::Said(e.to_string()))?
    };
    let forge = Forge {
        hub,
        reason: &reason,
    };
    let parts: Vec<&str> = route.split('/').collect();
    if hub.repository.site == Site::Gitea {
        return Ok(gitea(&forge, method, &parts, query, &body)?.to_string());
    }
    let number = |n: &str| n.parse::<u64>().map_err(|_| forge.cannot());
    let answer = match (method, parts.as_slice()) {
        ("GET", ["pulls"]) => forge.list(param("state") == Some("closed"), limit)?,
        ("GET", ["pulls", n]) => forge.one(number(n)?)?,
        // These come whole on the first page.
        ("GET", ["pulls", _, "reviews" | "comments" | "conversation"])
        | ("GET", ["issues", _, "comments"])
        | ("GET", ["assignees"])
            if page > 1 =>
        {
            json!([])
        }
        ("GET", ["pulls", n, "files"]) => forge.files(number(n)?, page)?,
        ("GET", ["pulls", n, "commits"]) => forge.commits(number(n)?, page)?,
        ("GET", ["assignees"]) => Value::Array(
            forge
                .people()?
                .into_iter()
                .map(|(login, _)| json!({ "login": login }))
                .collect(),
        ),
        ("POST", ["pulls", n, "requested_reviewers"]) => forge.ask_review(number(n)?, &body)?,
        ("PATCH", ["pulls", n]) if body["state"] == "open" => forge.reopen(number(n)?)?,
        // A failed job of GitLab's again; Bitbucket's pipelines aren't run from here.
        ("POST", ["actions", "jobs", id, "rerun"]) if forge.site() == Site::GitLab => {
            forge.json("POST", &format!("jobs/{}/retry", number(id)?), &Value::Null)?
        }
        ("GET", ["pulls", n, "reviews"]) => forge.reviews(number(n)?)?,
        ("GET", ["pulls", n, "comments"]) => forge.comments(number(n)?, true)?,
        ("GET", ["pulls", n, "conversation"]) => forge.comments(number(n)?, false)?,
        // GitLab's issues, as GitHub's.
        ("GET", ["issues", n, "comments"]) => forge.issue_notes(number(n)?)?,
        ("GET", ["issues"]) => forge.issues(param("state") == Some("closed"), limit)?,
        ("GET", ["issues", n]) => forge.issue(number(n)?)?,
        ("POST", ["issues"]) => forge.new_issue(&body)?,
        ("PATCH", ["issues", n]) => forge.change_issue(number(n)?, &body)?,
        ("POST", ["issues", n, "comments"]) => {
            forge.issue_comment(number(n)?, text(&body, "body"))?
        }
        ("GET", ["labels"]) if page > 1 => json!([]),
        ("GET", ["labels"]) => forge.labels()?,
        ("GET", ["milestones"]) if page > 1 => json!([]),
        ("GET", ["milestones"]) => forge.milestones()?,
        // Both give theirs as GitHub's statuses.
        ("GET", ["commits", _, "check-runs"]) => json!({ "check_runs": [] }),
        ("GET", ["commits", _, "status"]) if page > 1 => json!({ "statuses": [] }),
        ("GET", ["commits", sha, "status"]) => forge.statuses(sha)?,
        ("GET", ["commits", sha]) => json!({ "files": forge.commit_files(sha)? }),
        ("POST", ["pulls", n, "conversation"]) => {
            forge.comment(number(n)?, text(&body, "body"), None)?
        }
        ("POST", ["pulls", n, "reviews"]) => forge.review(number(n)?, &body)?,
        ("POST", ["pulls", n, "comments"]) => forge.line_comment(number(n)?, &body)?,
        ("POST", ["pulls", n, "comments", id, "replies"]) => {
            forge.reply(number(n)?, number(id)?, text(&body, "body"))?
        }
        ("PATCH", ["pulls", n]) if body["state"] == "closed" => forge.close(number(n)?)?,
        ("PUT", ["pulls", n, "merge"]) => forge.merge(number(n)?, &body)?,
        ("POST", ["pulls"]) => forge.make(&body)?,
        _ => return Err(forge.cannot()),
    };
    Ok(answer.to_string())
}

// MARK: Gitea and Forgejo

/// Gitea's (and Forgejo's, Codeberg's) answer to a GitHub request: its API is GitHub's in
/// most of what's asked, with its own names for a few things.
fn gitea(
    forge: &Forge,
    method: &str,
    parts: &[&str],
    query: &str,
    body: &Value,
) -> Result<Value, Failure> {
    let number = |n: &str| n.parse::<u64>().map_err(|_| forge.cannot());
    // GitHub's page of a list (`per_page`, `page`); Gitea is asked its own pages, and sorts
    // by `recentupdate`.
    let mut size = 30;
    let mut page = 1;
    let mut rest: Vec<String> = Vec::new();
    for p in query.split('&').filter(|p| !p.is_empty()) {
        match p.split_once('=') {
            Some(("per_page", n)) => size = n.parse().unwrap_or(30),
            Some(("page", n)) => page = n.parse().unwrap_or(1),
            Some(("direction", _)) => {}
            Some(("sort", _)) => rest.push("sort=recentupdate".to_owned()),
            _ => rest.push(p.to_owned()),
        }
    }
    let size: usize = size.clamp(1, 100);
    let page: usize = page.max(1);
    let route = parts.join("/");
    // GitHub's page `page` of a whole list.
    let paged = |all: Vec<Value>| -> Value {
        Value::Array(all.into_iter().skip((page - 1) * size).take(size).collect())
    };
    // GitHub's page `page` of the list at `route`, read from Gitea's pages.
    let listed = |route: &str, extra: &[&str]| -> Result<Vec<Value>, Failure> {
        let mut asked = rest.clone();
        asked.extend(extra.iter().map(|e| (*e).to_owned()));
        let all = forge.gitea_list(route, &asked, page * size)?;
        Ok(all.into_iter().skip((page - 1) * size).take(size).collect())
    };
    match (method, parts) {
        // GitHub lists pull requests with the issues; Gitea is asked for issues only.
        ("GET", ["issues"]) => Ok(Value::Array(
            listed(&route, &["type=issues"])?
                .into_iter()
                .map(gitea_issue)
                .collect(),
        )),
        ("GET", ["pulls"]) => Ok(Value::Array(
            listed(&route, &[])?.into_iter().map(gitea_issue).collect(),
        )),
        ("GET", ["pulls", n, "files"]) => {
            let n = number(n)?;
            let diff = forge.ask("GET", &format!("pulls/{n}.diff"), &Value::Null)?;
            Ok(paged(diff_files(&diff)))
        }
        ("GET", ["commits", sha]) => {
            let diff = forge.ask("GET", &format!("git/commits/{sha}.diff"), &Value::Null)?;
            Ok(json!({ "files": diff_files(&diff) }))
        }
        // Checks report as commit statuses.
        ("GET", ["commits", _, "check-runs"]) => Ok(json!({ "check_runs": [] })),
        ("GET", ["pulls", n, "reviews"]) => {
            let mut reviews = forge.gitea_reviews(number(n)?)?;
            for review in &mut reviews {
                let state = match text(review, "state") {
                    // Taken back by someone since, whatever it said.
                    _ if review["dismissed"] == true => "DISMISSED",
                    "APPROVED" => "APPROVED",
                    "REQUEST_CHANGES" => "CHANGES_REQUESTED",
                    "PENDING" => "PENDING",
                    _ => "COMMENTED",
                };
                review["state"] = json!(state);
            }
            Ok(paged(reviews))
        }
        // Gitea keeps line comments with their reviews: all of them, as one page.
        ("GET", ["pulls", _, "comments"]) if page > 1 => Ok(json!([])),
        ("GET", ["pulls", n, "comments"]) => {
            let n = number(n)?;
            let mut all = Vec::new();
            for review in forge.gitea_reviews(n)? {
                let Some(id) = review["id"].as_u64() else {
                    continue;
                };
                if review["comments_count"].as_u64() == Some(0) {
                    continue;
                }
                let comments =
                    forge.gitea_list(&format!("pulls/{n}/reviews/{id}/comments"), &[], MANY)?;
                for c in &comments {
                    let new = c["position"].as_u64().filter(|l| *l > 0);
                    let (line, side) = match new {
                        Some(line) => (line, "RIGHT"),
                        None => (c["original_position"].as_u64().unwrap_or(1), "LEFT"),
                    };
                    all.push(json!({
                        "id": c["id"],
                        "user": { "login": text(&c["user"], "login") },
                        "body": c["body"],
                        "path": text(c, "path"),
                        "line": line,
                        "side": side,
                        "commit_id": text(c, "commit_id"),
                        "created_at": text(c, "created_at"),
                        "pull_request_review_id": id,
                    }));
                }
            }
            Ok(Value::Array(all))
        }
        ("POST", ["pulls", n, "reviews"]) => {
            let event = match text(body, "event") {
                "APPROVE" => "APPROVED",
                "REQUEST_CHANGES" => "REQUEST_CHANGES",
                _ => "COMMENT",
            };
            forge.json(
                "POST",
                &format!("pulls/{}/reviews", number(n)?),
                &json!({
                    "event": event,
                    "body": text(body, "body"),
                    "commit_id": text(body, "commit_id"),
                }),
            )
        }
        // A comment on a line: a review of one comment.
        ("POST", ["pulls", n, "comments"]) => {
            let line = body["line"].as_u64().unwrap_or(1);
            let mut comment = json!({ "path": text(body, "path"), "body": text(body, "body") });
            if text(body, "side") == "LEFT" {
                comment["old_position"] = json!(line);
            } else {
                comment["new_position"] = json!(line);
            }
            forge.json(
                "POST",
                &format!("pulls/{}/reviews", number(n)?),
                &json!({
                    "event": "COMMENT",
                    "body": "",
                    "commit_id": text(body, "commit_id"),
                    "comments": [comment],
                }),
            )
        }
        ("POST", ["pulls", _, "comments", _, "replies"]) => Err(forge.cannot()),
        ("PUT", ["pulls", n, "merge"]) => {
            let how = match text(body, "merge_method") {
                "squash" => "squash",
                "rebase" => "rebase",
                _ => "merge",
            };
            let mut sent = json!({ "Do": how, "head_commit_id": text(body, "sha") });
            if !text(body, "commit_title").is_empty() {
                sent["MergeTitleField"] = json!(text(body, "commit_title"));
            }
            if !text(body, "commit_message").is_empty() {
                sent["MergeMessageField"] = json!(text(body, "commit_message"));
            }
            forge.json("POST", &format!("pulls/{}/merge", number(n)?), &sent)?;
            Ok(json!({ "merged": true }))
        }
        // A draft is one whose title starts with Gitea's "WIP:".
        ("POST", ["pulls"]) => {
            let mut sent = body.clone();
            if let Some(fields) = sent.as_object_mut() {
                let draft = fields.remove("draft") == Some(json!(true));
                let title = text(body, "title");
                if draft && !gitea_draft(title) {
                    fields.insert("title".into(), json!(format!("WIP: {title}")));
                }
            }
            Ok(gitea_issue(forge.json("POST", "pulls", &sent)?))
        }
        // Labels go by their ids.
        ("PATCH", ["issues", n]) if body.get("labels").is_some() => {
            let names: Vec<&str> = body["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            // The issue's own first (an organization's among them, which the repository's
            // list leaves out), then the repository's, every page: one not found would be
            // taken off.
            let issue = forge.get(&format!("issues/{}", number(n)?))?;
            let mut known: Vec<Value> = issue["labels"].as_array().cloned().unwrap_or_default();
            known.extend(forge.gitea_list("labels", &[], MANY)?);
            let mut ids: Vec<Value> = Vec::new();
            for name in &names {
                let Some(label) = known.iter().find(|l| text(l, "name") == *name) else {
                    return Err(Failure::Said(tr_with(
                        "There\u{2019}s no label {name} here.",
                        &[("name", name)],
                    )));
                };
                if !ids.contains(&label["id"]) {
                    ids.push(label["id"].clone());
                }
            }
            forge.json(
                "PUT",
                &format!("issues/{}/labels", number(n)?),
                &json!({ "labels": ids }),
            )
        }
        // No milestone is 0 to Gitea: `null` leaves it as it is.
        ("PATCH", ["issues", n]) if body.get("milestone").is_some_and(Value::is_null) => {
            let mut sent = body.clone();
            sent["milestone"] = json!(0);
            forge.json("PATCH", &format!("issues/{}", number(n)?), &sent)
        }
        ("GET", ["milestones"]) => Ok(Value::Array(
            listed("milestones", &["state=open"])?
                .iter()
                .map(|m| json!({ "number": m["id"], "title": text(m, "title") }))
                .collect(),
        )),
        // Each status says `status` where GitHub's says `state`, and has two more: one that
        // only warns, and one that was skipped, which count as passed there too.
        ("GET", ["commits", sha, "status"]) => {
            if page > 1 {
                return Ok(json!({ "statuses": [] }));
            }
            let (mut all, more) = forge.gitea_statuses(sha)?;
            for entry in &mut all {
                let state = match text(entry, "status") {
                    "" => continue,
                    "warning" | "skipped" => "success",
                    other => other,
                };
                entry["state"] = json!(state);
            }
            let total = all.len() + usize::from(more);
            Ok(json!({ "total_count": total, "statuses": all }))
        }
        // Its other lists, as they are.
        (
            "GET",
            ["labels"] | ["assignees"] | ["pulls", _, "commits"] | ["issues", _, "comments"],
        ) => Ok(Value::Array(listed(&route, &[])?)),
        ("GET", ["issues", _] | ["pulls", _]) => Ok(gitea_issue(forge.get(&route)?)),
        ("GET", _) => {
            let mut asked = rest.clone();
            if query.contains("per_page=") {
                asked.push(format!("limit={size}"));
            }
            if page > 1 {
                asked.push(format!("page={page}"));
            }
            if asked.is_empty() {
                forge.get(&route)
            } else {
                forge.get(&format!("{route}?{}", asked.join("&")))
            }
        }
        ("POST" | "PATCH" | "PUT" | "DELETE", ["pulls" | "issues", ..] | ["labels"]) => {
            forge.json(method, &route, body)
        }
        _ => Err(forge.cannot()),
    }
}

/// What Gitea gives at most at once (its `MAX_RESPONSE_ITEMS`, 50 unless the server says
/// less), and the most of its pages read for one list.
const GITEA_PAGE: usize = 50;
const GITEA_PAGES: usize = 10;
/// Fewer than this is a last page, whatever the server's limit.
const GITEA_SHORT: usize = 10;
/// The most of a Gitea list read.
const MANY: usize = GITEA_PAGE * GITEA_PAGES;

/// Whether a Gitea title marks a draft (its `WORK_IN_PROGRESS_PREFIXES`, "WIP:" and
/// "[WIP]" unless the server says otherwise; "Draft:" too, as people write it).
fn gitea_draft(title: &str) -> bool {
    let title = title.trim_start().to_ascii_lowercase();
    ["wip:", "[wip]", "draft:"]
        .iter()
        .any(|p| title.starts_with(p))
}

/// A Gitea issue or pull request as GitHub's: its milestone's number is its id, and a pull
/// request is a draft as its title says when Gitea doesn't say.
fn gitea_issue(mut issue: Value) -> Value {
    if issue["milestone"].is_object() {
        issue["milestone"]["number"] = issue["milestone"]["id"].clone();
    }
    if issue.get("head").is_some() && !issue["draft"].is_boolean() {
        issue["draft"] = json!(gitea_draft(text(&issue, "title")));
    }
    // It says no for a draft, for one it's still checking and for one its rules hold back,
    // as for a conflict.
    if issue["mergeable"] == false {
        if issue["draft"] == true {
            issue["mergeable"] = Value::Null;
        } else {
            issue["blocked"] = json!("unknown");
        }
    }
    issue
}

/// Whether a `Link` header says there's a next page.
fn links_next(link: &str) -> bool {
    link.split(',').any(|part| {
        part.split(';')
            .skip(1)
            .any(|p| p.trim().eq_ignore_ascii_case("rel=\"next\""))
    })
}

/// A string of a JSON object.
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

struct Forge<'a> {
    hub: &'a Hub,
    reason: &'a str,
}

impl Forge<'_> {
    fn site(&self) -> Site {
        self.hub.repository.site
    }

    /// What the site can't do from Chita.
    fn cannot(&self) -> Failure {
        Failure::Said(tr_with(
            "Chita can\u{2019}t do this on {site}.",
            &[("site", &self.hub.site())],
        ))
    }

    /// Where the repository's API is.
    fn base(&self) -> String {
        self.hub.repository.api_root()
    }

    /// A request about the repository; its answer, as text.
    fn ask(&self, method: &str, path: &str, body: &Value) -> Result<String, Failure> {
        self.ask_at(method, &format!("{}{path}", self.base()), body)
    }

    /// [`Forge::json`] at an address of its own: the project itself, or a fork of it.
    fn json_at(&self, method: &str, url: &str, body: &Value) -> Result<Value, Failure> {
        let text = self.ask_at(method, url, body)?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| Failure::Said(e.to_string()))
    }

    fn ask_at(&self, method: &str, url: &str, body: &Value) -> Result<String, Failure> {
        self.fetch(method, url, body).map(|(text, _)| text)
    }

    /// [`Forge::ask_at`], with whether the answer's `Link` header names a next page.
    fn fetch(
        &self,
        method: &str,
        url: &str,
        body: &Value,
    ) -> Result<(String, Option<bool>), Failure> {
        let url = url.to_owned();
        let kept = (method == "GET")
            .then(|| {
                KEPT.with(|k| {
                    k.borrow()
                        .iter()
                        .find(|(u, ..)| *u == url)
                        .map(|(_, t, next)| (t.clone(), *next))
                })
            })
            .flatten();
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let sent = if body.is_null() {
            String::new()
        } else {
            serde_json::to_string_pretty(body).unwrap_or_default()
        };
        let mut connection = Connection::new(method, url.clone(), self.reason)
            .header("accept", "application/json")
            .body(&sent);
        // Signed in with the token the user gave Chita; without one, what's public is still
        // read, and the site says what it shows only to someone signed in.
        if self.hub.login.is_some() {
            connection = connection.signed_in();
        }
        if !sent.is_empty() {
            connection = connection.header("content-type", "application/json");
        }
        let response = Failure::answer(connection)?;
        if !response.succeeded() {
            return Err(match response.status {
                401 => Failure::SignIn,
                404 => Failure::NotFound,
                429 => Failure::Limited,
                status => {
                    Failure::Said(said(self.site(), &self.hub.site(), status, &response.text))
                }
            });
        }
        let next = response.header("link").map(links_next);
        if method == "GET" {
            KEPT.with(|k| {
                let mut kept = k.borrow_mut();
                kept.insert(0, (url, response.text.clone(), next));
                kept.truncate(KEEP);
            });
        }
        Ok((response.text, next))
    }

    /// A Gitea list at `route` (with `query`, Gitea's own words), page after page of
    /// [`GITEA_PAGE`] until there are `want` or there's no more: as its `Link` header says,
    /// else while a page is full. An endpoint that doesn't page gives the same page again:
    /// that one is left out.
    fn gitea_list(
        &self,
        route: &str,
        query: &[String],
        want: usize,
    ) -> Result<Vec<Value>, Failure> {
        let mut all: Vec<Value> = Vec::new();
        let mut before: Option<String> = None;
        for page in 1..=GITEA_PAGES {
            let mut asked = query.to_vec();
            asked.push(format!("limit={GITEA_PAGE}"));
            asked.push(format!("page={page}"));
            let url = format!("{}{route}?{}", self.base(), asked.join("&"));
            let (text, next) = self.fetch("GET", &url, &Value::Null)?;
            if before.as_deref() == Some(text.as_str()) {
                break;
            }
            let answer: Value = if text.trim().is_empty() {
                json!([])
            } else {
                serde_json::from_str(&text).map_err(|e| Failure::Said(e.to_string()))?
            };
            let Value::Array(list) = answer else {
                return Err(Failure::Said(answered(&self.hub.site(), 200)));
            };
            let full = list.len() >= GITEA_PAGE;
            // Ones read already (by their ids): the page asked for was ignored when they all
            // are; one or two are when the list moved meanwhile.
            let seen = |v: &Value| !v["id"].is_null() && all.iter().any(|a| a["id"] == v["id"]);
            if !list.is_empty() && list.iter().all(seen) {
                break;
            }
            let new: Vec<Value> = list.into_iter().filter(|v| !seen(v)).collect();
            let empty = new.is_empty();
            all.extend(new);
            if empty || all.len() >= want || !next.unwrap_or(full) {
                break;
            }
            before = Some(text);
        }
        Ok(all)
    }

    /// A commit's statuses on Gitea, every page, and whether there are more. How many it
    /// says there are may be how many the page has, and a page may have fewer than asked
    /// for (the server's own limit): only an empty page, one read already or a short one
    /// is the last.
    fn gitea_statuses(&self, sha: &str) -> Result<(Vec<Value>, bool), Failure> {
        let mut all: Vec<Value> = Vec::new();
        for page in 1..=GITEA_PAGES {
            let read = self.get(&format!(
                "commits/{sha}/status?limit={GITEA_PAGE}&page={page}"
            ))?;
            let list = read["statuses"].as_array().cloned().unwrap_or_default();
            let count = list.len();
            let new: Vec<Value> = list.into_iter().filter(|s| !all.contains(s)).collect();
            let none = new.is_empty();
            all.extend(new);
            if none || count < GITEA_SHORT {
                return Ok((all, false));
            }
        }
        Ok((all, true))
    }

    /// A Gitea pull request's reviews, every page, without the reviews only asked for
    /// (state REQUEST_REVIEW: not a review yet).
    fn gitea_reviews(&self, number: u64) -> Result<Vec<Value>, Failure> {
        let mut reviews = self.gitea_list(&format!("pulls/{number}/reviews"), &[], MANY)?;
        reviews.retain(|r| text(r, "state") != "REQUEST_REVIEW");
        Ok(reviews)
    }

    /// A request answered with JSON.
    fn json(&self, method: &str, path: &str, body: &Value) -> Result<Value, Failure> {
        let text = self.ask(method, path, body)?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| Failure::Said(e.to_string()))
    }

    fn get(&self, path: &str) -> Result<Value, Failure> {
        self.json("GET", path, &Value::Null)
    }

    /// Bitbucket's lists: the values of the first page.
    fn values(&self, path: &str) -> Result<Vec<Value>, Failure> {
        Ok(self.get(path)?["values"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// Bitbucket's lists, page after page as its `next` says (at most `pages`), while the
    /// next is the same repository's.
    fn values_all(&self, path: &str, pages: usize) -> Result<Vec<Value>, Failure> {
        self.values_pages(path, pages).map(|(all, _)| all)
    }

    /// [`Forge::values_all`], and whether there's more.
    fn values_pages(&self, path: &str, pages: usize) -> Result<(Vec<Value>, bool), Failure> {
        let base = self.base();
        let mut all = Vec::new();
        let mut path = path.to_owned();
        for _ in 0..pages {
            let page = self.get(&path)?;
            all.extend(page["values"].as_array().cloned().unwrap_or_default());
            // The workspace's and the repository's names in the address come back in their
            // own case, whatever the remote's is.
            let next = text(&page, "next");
            match next.split_at_checked(base.len()) {
                Some((site, rest)) if site.eq_ignore_ascii_case(&base) && !rest.is_empty() => {
                    path = rest.to_owned();
                }
                _ => return Ok((all, !next.is_empty())),
            }
        }
        Ok((all, true))
    }

    /// A GitLab list, page after page of a hundred (at most `pages`).
    fn gitlab_all(&self, path: &str, pages: usize) -> Result<Vec<Value>, Failure> {
        self.gitlab_pages(path, pages).map(|(all, _)| all)
    }

    /// [`Forge::gitlab_all`], and whether there may be more.
    fn gitlab_pages(&self, path: &str, pages: usize) -> Result<(Vec<Value>, bool), Failure> {
        let mut all = Vec::new();
        let join = if path.contains('?') { '&' } else { '?' };
        for page in 1..=pages {
            let list = self.get(&format!("{path}{join}per_page=100&page={page}"))?;
            let list = list.as_array().cloned().unwrap_or_default();
            let last = list.len() < 100;
            all.extend(list);
            if last {
                return Ok((all, false));
            }
        }
        Ok((all, true))
    }

    // MARK: Reading

    fn list(&self, closed: bool, limit: usize) -> Result<Value, Failure> {
        let mut all: Vec<Value> = match self.site() {
            Site::GitLab => {
                let states: &[&str] = if closed {
                    &["merged", "closed"]
                } else {
                    &["opened"]
                };
                let mut all = Vec::new();
                for state in states {
                    let list = self.get(&format!(
                        "merge_requests?state={state}&order_by=updated_at&sort=desc&per_page={}",
                        limit.min(100)
                    ))?;
                    all.extend(list.as_array().cloned().unwrap_or_default());
                }
                all.iter().map(|m| self.gitlab_pull(m)).collect()
            }
            _ => {
                // Superseded: declined for another one, in Bitbucket's words.
                let state = if closed {
                    "state=MERGED&state=DECLINED&state=SUPERSEDED"
                } else {
                    "state=OPEN"
                };
                self.values_all(
                    &format!("pullrequests?{state}&pagelen={PAGE_LEN}&sort=-updated_on"),
                    limit.div_ceil(PAGE_LEN).max(1),
                )?
                .iter()
                .map(|p| self.bitbucket_pull(p))
                .collect()
            }
        };
        all.sort_by(|a, b| text(b, "updated_at").cmp(text(a, "updated_at")));
        all.truncate(limit);
        Ok(Value::Array(all))
    }

    /// The merge or pull request as the site gives it.
    fn raw(&self, number: u64) -> Result<Value, Failure> {
        match self.site() {
            Site::GitLab => self.get(&format!("merge_requests/{number}")),
            _ => self.get(&format!("pullrequests/{number}")),
        }
    }

    /// The same, as it is now and not as it was when it was shown.
    fn raw_now(&self, number: u64) -> Result<Value, Failure> {
        KEPT.with(|k| k.borrow_mut().clear());
        self.raw(number)
    }

    fn one(&self, number: u64) -> Result<Value, Failure> {
        let raw = self.raw(number)?;
        Ok(match self.site() {
            Site::GitLab => self.gitlab_pull(&raw),
            _ => self.bitbucket_pull(&raw),
        })
    }

    /// GitHub's page `page` of a hundred files.
    fn files(&self, number: u64, page: usize) -> Result<Value, Failure> {
        if page > 1 && self.site() != Site::GitLab {
            return Ok(json!([]));
        }
        Ok(Value::Array(match self.site() {
            Site::GitLab => self
                .get(&format!(
                    "merge_requests/{number}/diffs?per_page=100&page={page}"
                ))?
                .as_array()
                .into_iter()
                .flatten()
                .map(gitlab_file)
                .collect(),
            _ => {
                // Bitbucket's own diff of a pull request is elsewhere, where Chita doesn't
                // follow; the same diff is the source's commit against the destination's.
                let pull = self.raw(number)?;
                let from = text(&pull["source"]["commit"], "hash");
                let into = text(&pull["destination"]["commit"], "hash");
                let plain = |h: &str| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit());
                if !plain(from) || !plain(into) {
                    return Err(self.cannot());
                }
                diff_files(&self.ask("GET", &format!("diff/{from}..{into}"), &Value::Null)?)
            }
        }))
    }

    /// GitHub's page `page` of a hundred commits: two of Bitbucket's.
    fn commits(&self, number: u64, page: usize) -> Result<Value, Failure> {
        let bitbucket = || -> Result<Vec<Value>, Failure> {
            let mut both = Vec::new();
            for part in [2 * page - 1, 2 * page] {
                let values = self.values(&format!(
                    "pullrequests/{number}/commits?pagelen={PAGE_LEN}&page={part}"
                ))?;
                let last = values.len() < PAGE_LEN;
                both.extend(values);
                if last {
                    break;
                }
            }
            Ok(both)
        };
        Ok(Value::Array(match self.site() {
            Site::GitLab => self
                .get(&format!(
                    "merge_requests/{number}/commits?per_page=100&page={page}"
                ))?
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    json!({
                        "sha": text(c, "id"),
                        "commit": {
                            "message": text(c, "message"),
                            "author": { "name": text(c, "author_name"), "date": text(c, "authored_date") },
                        },
                    })
                })
                .collect(),
            _ => bitbucket()?
                .iter()
                .map(|c| {
                    let author = &c["author"];
                    let name = author["user"]["display_name"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            let raw = text(author, "raw");
                            raw.split('<').next().unwrap_or(raw).trim().to_owned()
                        });
                    json!({
                        "sha": text(c, "hash"),
                        "commit": {
                            "message": text(c, "message"),
                            "author": { "name": name, "date": text(c, "date") },
                        },
                    })
                })
                .collect(),
        }))
    }

    /// Who approved it (and, on Bitbucket, who asked for changes).
    fn reviews(&self, number: u64) -> Result<Value, Failure> {
        Ok(Value::Array(match self.site() {
            Site::GitLab => self.get(&format!("merge_requests/{number}/approvals"))?["approved_by"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    json!({
                        "user": { "login": text(&a["user"], "username") },
                        "state": "APPROVED",
                        "submitted_at": a["approved_at"],
                    })
                })
                .collect(),
            _ => self.raw(number)?["participants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| {
                    let state = if p["approved"] == true {
                        "APPROVED"
                    } else if p["state"] == "changes_requested" {
                        "CHANGES_REQUESTED"
                    } else {
                        return None;
                    };
                    Some(json!({
                        "user": { "login": bitbucket_login(&p["user"]) },
                        "state": state,
                        "submitted_at": p["participated_on"],
                    }))
                })
                .collect(),
        }))
    }

    /// The comments: on lines (`on_lines`), or the conversation's.
    fn comments(&self, number: u64, on_lines: bool) -> Result<Value, Failure> {
        let mut found = Vec::new();
        match self.site() {
            Site::GitLab => {
                for discussion in self.discussions(number)? {
                    let notes = discussion["notes"].as_array().cloned().unwrap_or_default();
                    let first = notes.first().and_then(|n| n["id"].as_u64());
                    for note in &notes {
                        if note["system"] == true {
                            continue;
                        }
                        let position = &note["position"];
                        if position.is_object() != on_lines {
                            continue;
                        }
                        let mut comment = json!({
                            "id": note["id"].as_u64().unwrap_or_default(),
                            "user": { "login": text(&note["author"], "username") },
                            "body": note["body"],
                            "created_at": text(note, "created_at"),
                        });
                        if on_lines {
                            let new_line = position["new_line"].as_u64();
                            comment["path"] = json!(text(position, "new_path"));
                            comment["line"] = json!(new_line.or(position["old_line"].as_u64()));
                            comment["side"] =
                                json!(if new_line.is_some() { "RIGHT" } else { "LEFT" });
                            if note["id"].as_u64() != first {
                                comment["in_reply_to_id"] = json!(first);
                            }
                        }
                        found.push(comment);
                    }
                }
            }
            _ => {
                let all =
                    self.values_all(&format!("pullrequests/{number}/comments?pagelen=100"), 5)?;
                let parent = |c: &Value| c["parent"]["id"].as_u64();
                // GitHub's replies name the comment the thread starts with.
                let root = |c: &Value| {
                    let mut id = parent(c)?;
                    for _ in 0..all.len() {
                        match all.iter().find(|o| o["id"].as_u64() == Some(id)) {
                            Some(up) => match parent(up) {
                                Some(next) => id = next,
                                None => break,
                            },
                            None => break,
                        }
                    }
                    Some(id)
                };
                for c in &all {
                    let inline = &c["inline"];
                    if c["deleted"] == true || inline.is_object() != on_lines {
                        continue;
                    }
                    let mut comment = json!({
                        "id": c["id"].as_u64().unwrap_or_default(),
                        "user": { "login": bitbucket_login(&c["user"]) },
                        "body": c["content"]["raw"],
                        "created_at": text(c, "created_on"),
                    });
                    if on_lines {
                        let to = inline["to"].as_u64();
                        comment["path"] = json!(text(inline, "path"));
                        comment["line"] = json!(to.or(inline["from"].as_u64()));
                        comment["side"] = json!(if to.is_some() { "RIGHT" } else { "LEFT" });
                        comment["in_reply_to_id"] = json!(root(c));
                    }
                    found.push(comment);
                }
            }
        }
        Ok(Value::Array(found))
    }

    /// A merge request's discussions, each comment's noted for replies.
    fn discussions(&self, number: u64) -> Result<Vec<Value>, Failure> {
        let mut all = Vec::new();
        for page in 1..=3 {
            let list = self.get(&format!(
                "merge_requests/{number}/discussions?per_page=100&page={page}"
            ))?;
            let list = list.as_array().cloned().unwrap_or_default();
            let last = list.len() < 100;
            all.extend(list);
            if last {
                break;
            }
        }
        DISCUSSIONS.with(|d| {
            let mut known = d.borrow_mut();
            known.clear();
            for discussion in &all {
                let id = text(discussion, "id").to_owned();
                for note in discussion["notes"].as_array().into_iter().flatten() {
                    if let Some(note) = note["id"].as_u64() {
                        known.push((note, id.clone()));
                    }
                }
            }
        });
        Ok(all)
    }

    /// A commit's checks, as GitHub's statuses.
    fn statuses(&self, sha: &str) -> Result<Value, Failure> {
        if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(json!({ "statuses": [] }));
        }
        let (read, more) = match self.site() {
            Site::GitLab => {
                self.gitlab_pages(&format!("repository/commits/{sha}/statuses"), LIST_PAGES)?
            }
            _ => self.values_pages(&format!("commit/{sha}/statuses?pagelen=100"), LIST_PAGES)?,
        };
        let statuses: Vec<Value> = match self.site() {
            Site::GitLab => read
                .iter()
                .filter_map(|s| {
                    let state = match text(s, "status") {
                        "success" => "success",
                        "failed" | "canceled" => "failure",
                        // Not run, and not to be.
                        "skipped" | "manual" => return None,
                        _ => "pending",
                    };
                    Some(json!({
                        // A CI job's status is the job: its id is the job's.
                        "id": s["id"],
                        "context": text(s, "name"),
                        "state": state,
                        "description": s["description"],
                        "updated_at": s["finished_at"].as_str().or(s["started_at"].as_str()).or(s["created_at"].as_str()),
                    }))
                })
                .collect(),
            _ => read
                .iter()
                .map(|s| {
                    let state = match text(s, "state") {
                        "SUCCESSFUL" => "success",
                        "INPROGRESS" => "pending",
                        _ => "failure",
                    };
                    json!({
                        "context": s["name"].as_str().unwrap_or(text(s, "key")),
                        "state": state,
                        "description": s["description"],
                        "updated_at": text(s, "updated_on"),
                    })
                })
                .collect(),
        };
        let total = statuses.len() + usize::from(more);
        Ok(json!({ "total_count": total, "statuses": statuses }))
    }

    fn commit_files(&self, sha: &str) -> Result<Vec<Value>, Failure> {
        if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.cannot());
        }
        Ok(match self.site() {
            Site::GitLab => self
                .get(&format!("repository/commits/{sha}/diff?per_page=100"))?
                .as_array()
                .into_iter()
                .flatten()
                .map(gitlab_file)
                .collect(),
            _ => diff_files(&self.ask("GET", &format!("diff/{sha}"), &Value::Null)?),
        })
    }

    // MARK: Changing

    /// A comment in the conversation, or a reply to `parent` (Bitbucket's).
    fn comment(&self, number: u64, body: &str, parent: Option<u64>) -> Result<Value, Failure> {
        match self.site() {
            Site::GitLab => self.json(
                "POST",
                &format!("merge_requests/{number}/notes"),
                &json!({ "body": body }),
            ),
            _ => {
                let mut sent = json!({ "content": { "raw": body } });
                if let Some(parent) = parent {
                    sent["parent"] = json!({ "id": parent });
                }
                self.json("POST", &format!("pullrequests/{number}/comments"), &sent)
            }
        }
    }

    /// Refused when the request isn't at `seen` any more, the commit the user looked at:
    /// Bitbucket takes no commit with what it's asked to do, and does it to the newest.
    fn still_at(&self, seen: &str, request: &Value) -> Result<(), Failure> {
        let now = match self.site() {
            Site::GitLab => text(request, "sha"),
            _ => text(&request["source"]["commit"], "hash"),
        };
        // Bitbucket's are shortened in places.
        if seen.is_empty() || now.is_empty() || now.starts_with(seen) || seen.starts_with(now) {
            return Ok(());
        }
        Err(Failure::NotSent(tr(
            "New commits were pushed since you looked. Look at them first, then choose again.",
        )))
    }

    fn review(&self, number: u64, body: &Value) -> Result<Value, Failure> {
        let approves = text(body, "event") == "APPROVE";
        match (self.site(), approves) {
            (Site::GitLab, true) => {
                let sha = text(body, "commit_id");
                let sent = if sha.is_empty() {
                    Value::Null
                } else {
                    json!({ "sha": sha })
                };
                self.json("POST", &format!("merge_requests/{number}/approve"), &sent)?;
            }
            (Site::GitLab, false) => return Err(self.cannot()),
            (_, approves) => {
                self.still_at(text(body, "commit_id"), &self.raw_now(number)?)?;
                let what = if approves {
                    "approve"
                } else {
                    "request-changes"
                };
                self.json(
                    "POST",
                    &format!("pullrequests/{number}/{what}"),
                    &Value::Null,
                )?;
            }
        }
        let said = text(body, "body");
        if !said.is_empty()
            && let Err(why) = self.comment(number, said, None)
        {
            let why = why.text(&self.hub.repository, None);
            return Err(Failure::Partly(if approves {
                tr_with(
                    "It\u{2019}s approved, but your comment wasn\u{2019}t sent: {why}",
                    &[("why", &why)],
                )
            } else {
                tr_with(
                    "Changes are requested, but your comment wasn\u{2019}t sent: {why}",
                    &[("why", &why)],
                )
            }));
        }
        Ok(json!({}))
    }

    fn line_comment(&self, number: u64, body: &Value) -> Result<Value, Failure> {
        let path = text(body, "path");
        let line = body["line"].as_u64().unwrap_or_default();
        let old = text(body, "side") == "LEFT";
        let said = text(body, "body");
        // The line is one of the version the user looked at.
        let request = self.raw_now(number)?;
        self.still_at(text(body, "commit_id"), &request)?;
        match self.site() {
            Site::GitLab => {
                let refs = request["diff_refs"].clone();
                let mut position = json!({
                    "position_type": "text",
                    "base_sha": refs["base_sha"],
                    "start_sha": refs["start_sha"],
                    "head_sha": refs["head_sha"],
                    "old_path": path,
                    "new_path": path,
                });
                position[if old { "old_line" } else { "new_line" }] = json!(line);
                self.json(
                    "POST",
                    &format!("merge_requests/{number}/discussions"),
                    &json!({ "body": said, "position": position }),
                )
            }
            _ => {
                let mut inline = json!({ "path": path });
                inline[if old { "from" } else { "to" }] = json!(line);
                self.json(
                    "POST",
                    &format!("pullrequests/{number}/comments"),
                    &json!({ "content": { "raw": said }, "inline": inline }),
                )
            }
        }
    }

    fn reply(&self, number: u64, to: u64, body: &str) -> Result<Value, Failure> {
        match self.site() {
            Site::GitLab => {
                let known = || {
                    DISCUSSIONS.with(|d| {
                        d.borrow()
                            .iter()
                            .find(|(n, _)| *n == to)
                            .map(|(_, id)| id.clone())
                    })
                };
                let discussion = match known() {
                    Some(id) => Some(id),
                    None => {
                        self.discussions(number)?;
                        known()
                    }
                };
                let Some(discussion) = discussion
                    .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric()))
                else {
                    return Err(Failure::NotFound);
                };
                self.json(
                    "POST",
                    &format!("merge_requests/{number}/discussions/{discussion}/notes"),
                    &json!({ "body": body }),
                )
            }
            _ => self.comment(number, body, Some(to)),
        }
    }

    fn close(&self, number: u64) -> Result<Value, Failure> {
        match self.site() {
            Site::GitLab => self.json(
                "PUT",
                &format!("merge_requests/{number}"),
                &json!({ "state_event": "close" }),
            ),
            _ => self.json(
                "POST",
                &format!("pullrequests/{number}/decline"),
                &Value::Null,
            ),
        }
    }

    fn reopen(&self, number: u64) -> Result<Value, Failure> {
        match self.site() {
            Site::GitLab => self.json(
                "PUT",
                &format!("merge_requests/{number}"),
                &json!({ "state_event": "reopen" }),
            ),
            // A declined pull request stays declined on Bitbucket.
            _ => Err(self.cannot()),
        }
    }

    /// Who may be asked for a review, by login, with what the site knows them by: GitLab's
    /// project members (their ids), and on Bitbucket those who wrote or took part in the
    /// repository's recent pull requests (their uuids; a workspace's members are another
    /// address, which Chita doesn't sign in to).
    fn people(&self) -> Result<Vec<(String, Value)>, Failure> {
        let mut people: Vec<(String, Value)> = Vec::new();
        let mut add = |login: String, id: Value| {
            if !login.is_empty() && !id.is_null() && !people.iter().any(|(l, _)| *l == login) {
                people.push((login, id));
            }
        };
        match self.site() {
            Site::GitLab => {
                for m in self
                    .gitlab_all("members/all", MEMBER_PAGES)?
                    .iter()
                    .filter(|m| m["bot"] != true && m["state"] != "blocked")
                {
                    add(text(m, "username").to_owned(), m["id"].clone());
                }
            }
            _ => {
                let recent = self.values(&format!(
                    "pullrequests?state=OPEN&state=MERGED&state=DECLINED&pagelen={PAGE_LEN}"
                ))?;
                for p in &recent {
                    let users = std::iter::once(&p["author"])
                        .chain(
                            p["participants"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|x| &x["user"]),
                        )
                        .chain(p["reviewers"].as_array().into_iter().flatten());
                    for user in users {
                        add(bitbucket_login(user), user["uuid"].clone());
                    }
                }
            }
        }
        people.sort_by_key(|(l, _)| l.to_lowercase());
        Ok(people)
    }

    /// Adds who GitHub's request names (`reviewers: [login]`) to those asked already.
    fn ask_review(&self, number: u64, body: &Value) -> Result<Value, Failure> {
        let wanted: Vec<&str> = body["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let people = self.people()?;
        let mut ids = Vec::new();
        for login in &wanted {
            match people.iter().find(|(l, _)| l.eq_ignore_ascii_case(login)) {
                Some((_, id)) => ids.push(id.clone()),
                None => {
                    return Err(Failure::Said(tr_with(
                        "{login} isn\u{2019}t a member of this repository on {site}.",
                        &[("site", &self.hub.site()), ("login", login)],
                    )));
                }
            }
        }
        let raw = self.raw(number)?;
        match self.site() {
            Site::GitLab => {
                let mut all: Vec<Value> = raw["reviewers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| r["id"].clone())
                    .collect();
                all.extend(
                    ids.into_iter()
                        .filter(|id| !all.contains(id))
                        .collect::<Vec<_>>(),
                );
                self.json(
                    "PUT",
                    &format!("merge_requests/{number}"),
                    &json!({ "reviewer_ids": all }),
                )
            }
            _ => {
                let mut all: Vec<Value> = raw["reviewers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| r["uuid"].clone())
                    .collect();
                all.extend(
                    ids.into_iter()
                        .filter(|id| !all.contains(id))
                        .collect::<Vec<_>>(),
                );
                let reviewers: Vec<Value> = all
                    .into_iter()
                    .map(|uuid| json!({ "uuid": uuid }))
                    .collect();
                self.json(
                    "PUT",
                    &format!("pullrequests/{number}"),
                    &json!({ "title": raw["title"], "reviewers": reviewers }),
                )
            }
        }
    }

    fn merge(&self, number: u64, body: &Value) -> Result<Value, Failure> {
        let method = text(body, "merge_method");
        if self.site() != Site::GitLab {
            self.still_at(text(body, "sha"), &self.raw_now(number)?)?;
        }
        // Bitbucket rebases when asked, if the repository allows it; GitLab as the
        // project's merge method says, never when asked.
        if method == "rebase" && self.site() != Site::GitLab {
            return self.json(
                "POST",
                &format!("pullrequests/{number}/merge"),
                &json!({ "merge_strategy": "rebase_fast_forward" }),
            );
        }
        let squash = match method {
            "merge" => false,
            "squash" => true,
            _ => return Err(self.cannot()),
        };
        match self.site() {
            Site::GitLab => {
                let mut sent = json!({ "squash": squash });
                let sha = text(body, "sha");
                if !sha.is_empty() {
                    sent["sha"] = json!(sha);
                }
                self.json("PUT", &format!("merge_requests/{number}/merge"), &sent)
            }
            _ => self.json(
                "POST",
                &format!("pullrequests/{number}/merge"),
                &json!({ "merge_strategy": if squash { "squash" } else { "merge_commit" } }),
            ),
        }
    }

    fn make(&self, body: &Value) -> Result<Value, Failure> {
        // From a fork ("owner:branch"): GitLab makes it in the fork, aimed at this project;
        // Bitbucket here, from the fork's repository.
        let (fork, head) = match text(body, "head").split_once(':') {
            Some((_, branch)) => (Some(text(body, "head_repo")), branch),
            None => (None, text(body, "head")),
        };
        if fork.is_some_and(|f| f.is_empty() || f.contains(['?', '#', '%'])) {
            return Err(self.cannot());
        }
        let (title, base, description) =
            (text(body, "title"), text(body, "base"), text(body, "body"));
        let draft = body["draft"] == true;
        match self.site() {
            Site::GitLab => {
                let title = if draft {
                    format!("Draft: {title}")
                } else {
                    title.to_owned()
                };
                let mut sent = json!({
                    "source_branch": head,
                    "target_branch": base,
                    "title": title,
                    "description": description,
                });
                let made = match fork {
                    Some(fork) => {
                        let here =
                            self.json_at("GET", self.base().trim_end_matches('/'), &Value::Null)?;
                        sent["target_project_id"] = here["id"].clone();
                        let url = format!(
                            "https://{}/api/v4/projects/{}/merge_requests",
                            self.hub.repository.host,
                            fork.replace('/', "%2F")
                        );
                        self.json_at("POST", &url, &sent)?
                    }
                    None => self.json("POST", "merge_requests", &sent)?,
                };
                Ok(self.gitlab_pull(&made))
            }
            _ => {
                let made = self.json(
                    "POST",
                    "pullrequests",
                    &json!({
                        "title": title,
                        "description": description,
                        "source": match fork {
                            Some(fork) => json!({
                                "branch": { "name": head },
                                "repository": { "full_name": fork },
                            }),
                            None => json!({ "branch": { "name": head } }),
                        },
                        "destination": { "branch": { "name": base } },
                        "draft": draft,
                    }),
                )?;
                Ok(self.bitbucket_pull(&made))
            }
        }
    }

    // MARK: GitLab's issues

    /// What only GitLab has of these: Bitbucket's issues aren't read from here.
    fn gitlab_only(&self) -> Result<(), Failure> {
        if self.site() == Site::GitLab {
            Ok(())
        } else {
            Err(self.cannot())
        }
    }

    fn issues(&self, closed: bool, limit: usize) -> Result<Value, Failure> {
        self.gitlab_only()?;
        let list = self.get(&format!(
            "issues?state={}&order_by=updated_at&sort=desc&per_page={}",
            if closed { "closed" } else { "opened" },
            limit.min(100)
        ))?;
        Ok(Value::Array(
            list.as_array()
                .into_iter()
                .flatten()
                .map(gitlab_issue)
                .collect(),
        ))
    }

    fn issue(&self, number: u64) -> Result<Value, Failure> {
        self.gitlab_only()?;
        Ok(gitlab_issue(&self.get(&format!("issues/{number}"))?))
    }

    /// The issue's comments (its notes without GitLab's own), oldest first: the latest
    /// [`NOTES`] when there are more, read newest first page after page.
    fn issue_notes(&self, number: u64) -> Result<Value, Failure> {
        self.gitlab_only()?;
        let mut said: Vec<Value> = Vec::new();
        for page in 1..=NOTE_PAGES {
            let list = self.get(&format!(
                "issues/{number}/notes?sort=desc&order_by=created_at&per_page=100&page={page}"
            ))?;
            let list = list.as_array().cloned().unwrap_or_default();
            let last = list.len() < 100;
            said.extend(list.into_iter().filter(|n| n["system"] != true));
            if last || said.len() >= NOTES {
                break;
            }
        }
        said.truncate(NOTES);
        let mut said: Vec<Value> = said
            .iter()
            .rev()
            .map(|n| {
                json!({
                    "user": { "login": text(&n["author"], "username") },
                    "body": n["body"],
                    "created_at": text(n, "created_at"),
                })
            })
            .collect();
        said.sort_by_key(|n| crate::github::seconds(text(n, "created_at")));
        Ok(Value::Array(said))
    }

    fn issue_comment(&self, number: u64, body: &str) -> Result<Value, Failure> {
        self.gitlab_only()?;
        self.json(
            "POST",
            &format!("issues/{number}/notes"),
            &json!({ "body": body }),
        )
    }

    fn new_issue(&self, body: &Value) -> Result<Value, Failure> {
        self.gitlab_only()?;
        let made = self.json(
            "POST",
            "issues",
            &json!({ "title": text(body, "title"), "description": text(body, "body") }),
        )?;
        Ok(gitlab_issue(&made))
    }

    /// GitHub's change of an issue (state, labels, assignees by login, milestone by
    /// number or `null`), as GitLab's.
    fn change_issue(&self, number: u64, body: &Value) -> Result<Value, Failure> {
        self.gitlab_only()?;
        let mut sent = json!({});
        match text(body, "state") {
            "open" => sent["state_event"] = json!("reopen"),
            "closed" => sent["state_event"] = json!("close"),
            _ => {}
        }
        if let Some(labels) = body["labels"].as_array() {
            let names: Vec<&str> = labels.iter().filter_map(Value::as_str).collect();
            sent["labels"] = json!(names.join(","));
        }
        if let Some(logins) = body["assignees"].as_array() {
            // Those assigned already are known by their ids, members of the project or not.
            let mut people = self.people()?;
            let issue = self.get(&format!("issues/{number}"))?;
            for a in issue["assignees"].as_array().into_iter().flatten() {
                let login = text(a, "username");
                if !login.is_empty()
                    && !a["id"].is_null()
                    && !people.iter().any(|(l, _)| l == login)
                {
                    people.push((login.to_owned(), a["id"].clone()));
                }
            }
            let ids: Vec<Value> = logins
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|login| {
                    people
                        .iter()
                        .find(|(l, _)| l.eq_ignore_ascii_case(login))
                        .map(|(_, id)| id.clone())
                })
                .collect();
            sent["assignee_ids"] = json!(ids);
        }
        if body.get("milestone").is_some() {
            sent["milestone_id"] = json!(body["milestone"].as_u64().unwrap_or(0));
        }
        let changed = self.json("PUT", &format!("issues/{number}"), &sent)?;
        Ok(gitlab_issue(&changed))
    }

    fn labels(&self) -> Result<Value, Failure> {
        self.gitlab_only()?;
        Ok(Value::Array(
            self.gitlab_all("labels", LIST_PAGES)?
                .iter()
                .map(|l| json!({ "name": text(l, "name") }))
                .collect(),
        ))
    }

    fn milestones(&self) -> Result<Value, Failure> {
        self.gitlab_only()?;
        Ok(Value::Array(
            self.gitlab_all("milestones?state=active", LIST_PAGES)?
                .iter()
                .map(|m| json!({ "number": m["id"], "title": text(m, "title") }))
                .collect(),
        ))
    }

    // MARK: As GitHub's

    fn gitlab_pull(&self, m: &Value) -> Value {
        let full = self.hub.repository.full();
        let author = text(&m["author"], "username");
        let source = text(m, "source_branch");
        let fork = m["source_project_id"] != m["target_project_id"];
        let reviewers: Vec<Value> = m["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| json!({ "login": text(r, "username") }))
            .collect();
        // Conflicts first: GitLab names one reason of several.
        let rebase = m["has_conflicts"] != true && m["detailed_merge_status"] == "need_rebase";
        let mergeable = if m["has_conflicts"] == true {
            json!(false)
        } else {
            match text(m, "detailed_merge_status") {
                "conflict" | "need_rebase" => json!(false),
                "mergeable" => json!(true),
                _ => Value::Null,
            }
        };
        // Locked: open, while GitLab merges it. Merged as its state says (an old one may
        // have no time it was merged).
        let open = matches!(text(m, "state"), "opened" | "locked");
        let merged = if m["state"] == "merged" {
            json!(
                m["merged_at"]
                    .as_str()
                    .or(m["closed_at"].as_str())
                    .unwrap_or(text(m, "updated_at"))
            )
        } else {
            Value::Null
        };
        json!({
            "number": m["iid"].as_u64().unwrap_or_default(),
            "title": text(m, "title"),
            "body": m["description"],
            "state": if open { "open" } else { "closed" },
            "draft": m["draft"],
            "merged_at": merged,
            "user": { "login": author },
            "head": {
                "ref": source,
                "sha": text(m, "sha"),
                "label": if fork { json!(format!("{author}:{source}")) } else { Value::Null },
                "repo": { "full_name": if fork { String::new() } else { full.clone() } },
            },
            "base": {
                "ref": text(m, "target_branch"),
                "sha": text(&m["diff_refs"], "base_sha"),
                "repo": { "full_name": full },
            },
            "created_at": text(m, "created_at"),
            "updated_at": text(m, "updated_at"),
            "requested_reviewers": reviewers,
            "mergeable": mergeable,
            "blocked": rebase.then_some("rebase"),
            "comments": m["user_notes_count"].as_u64().unwrap_or_default(),
            "review_comments": 0,
        })
    }

    fn bitbucket_pull(&self, p: &Value) -> Value {
        let head = &p["source"];
        let base = &p["destination"];
        let from = text(&head["repository"], "full_name");
        let into = text(&base["repository"], "full_name");
        let branch = text(&head["branch"], "name");
        let approved: Vec<&Value> = p["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["approved"] == true)
            .map(|x| &x["user"]["uuid"])
            .collect();
        let waiting: Vec<Value> = p["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| !approved.contains(&&r["uuid"]))
            .map(|r| json!({ "login": bitbucket_login(r) }))
            .collect();
        let merged = p["state"] == "MERGED";
        // Bitbucket doesn't say when it was merged: its last change is (only whether it
        // was merged is shown).
        json!({
            "number": p["id"].as_u64().unwrap_or_default(),
            "title": text(p, "title"),
            "body": p["description"],
            "state": if p["state"] == "OPEN" { "open" } else { "closed" },
            "draft": p["draft"],
            "merged_at": if merged { json!(text(p, "updated_on")) } else { Value::Null },
            "user": { "login": bitbucket_login(&p["author"]) },
            "head": {
                "ref": branch,
                "sha": text(&head["commit"], "hash"),
                "label": format!("{from}:{branch}"),
                "repo": { "full_name": from },
            },
            "base": {
                "ref": text(&base["branch"], "name"),
                "sha": text(&base["commit"], "hash"),
                "repo": { "full_name": into },
            },
            "created_at": text(p, "created_on"),
            "updated_at": text(p, "updated_on"),
            "requested_reviewers": waiting,
            "comments": p["comment_count"].as_u64().unwrap_or_default(),
            "review_comments": 0,
        })
    }
}

/// How Bitbucket names someone: their nickname, else the name they show.
/// A GitLab issue as GitHub's: its number is the project's (`iid`), a milestone's its id.
fn gitlab_issue(i: &Value) -> Value {
    json!({
        "number": i["iid"].as_u64().unwrap_or_default(),
        "title": text(i, "title"),
        "body": i["description"],
        "state": if i["state"] == "closed" { "closed" } else { "open" },
        "user": { "login": text(&i["author"], "username") },
        "labels": i["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|name| json!({ "name": name }))
            .collect::<Vec<_>>(),
        "assignees": i["assignees"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| json!({ "login": text(a, "username") }))
            .collect::<Vec<_>>(),
        "milestone": if i["milestone"].is_object() {
            json!({ "number": i["milestone"]["id"], "title": text(&i["milestone"], "title") })
        } else {
            Value::Null
        },
        "comments": i["user_notes_count"].as_u64().unwrap_or_default(),
        "created_at": text(i, "created_at"),
        "updated_at": text(i, "updated_at"),
    })
}

fn bitbucket_login(user: &Value) -> String {
    user["nickname"]
        .as_str()
        .or(user["display_name"].as_str())
        .unwrap_or("ghost")
        .to_owned()
}

/// A file GitLab says a merge request or a commit changes, as GitHub's.
fn gitlab_file(f: &Value) -> Value {
    let patch = text(f, "diff");
    let (additions, deletions) = counted(patch);
    let status = if f["new_file"] == true {
        "added"
    } else if f["deleted_file"] == true {
        "removed"
    } else if f["renamed_file"] == true {
        "renamed"
    } else {
        "modified"
    };
    json!({
        "filename": text(f, "new_path"),
        "previous_filename": if status == "renamed" { f["old_path"].clone() } else { Value::Null },
        "status": status,
        "additions": additions,
        "deletions": deletions,
        "patch": if patch.is_empty() { Value::Null } else { json!(patch) },
    })
}

/// The lines a patch adds and takes away.
fn counted(patch: &str) -> (usize, usize) {
    let mut counts = (0, 0);
    for line in patch.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            counts.0 += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            counts.1 += 1;
        }
    }
    counts
}

/// The files of a git diff, as GitHub's: each one's patch from its first hunk.
fn diff_files(diff: &str) -> Vec<Value> {
    let mut files = Vec::new();
    for part in diff.split("\ndiff --git ").filter(|p| !p.trim().is_empty()) {
        let part = part.strip_prefix("diff --git ").unwrap_or(part);
        let (header, patch) = match part.find("\n@@") {
            Some(at) => (&part[..at], &part[at + 1..]),
            None => (part, ""),
        };
        let field = |prefix: &str| {
            header
                .lines()
                .find_map(|l| l.strip_prefix(prefix))
                .map(str::to_owned)
        };
        let unquoted = |p: String| {
            p.strip_prefix("a/")
                .or_else(|| p.strip_prefix("b/"))
                .unwrap_or(&p)
                .to_owned()
        };
        let old = field("--- ").filter(|p| p != "/dev/null").map(unquoted);
        let new = field("+++ ").filter(|p| p != "/dev/null").map(unquoted);
        let renamed = (field("rename from "), field("rename to "));
        // A file with no lines of text: the names are only in the first line.
        let named = header
            .lines()
            .next()
            .and_then(|l| l.split_once(" b/"))
            .map(|(_, b)| b.to_owned());
        let (status, name, previous) = if let (Some(from), Some(to)) = renamed {
            ("renamed", to, Some(from))
        } else if header.contains("\nnew file mode") {
            ("added", new.or(named).unwrap_or_default(), None)
        } else if header.contains("\ndeleted file mode") {
            ("removed", old.or(named).unwrap_or_default(), None)
        } else {
            ("modified", new.or(old).or(named).unwrap_or_default(), None)
        };
        if name.is_empty() {
            continue;
        }
        let (additions, deletions) = counted(patch);
        files.push(json!({
            "filename": name,
            "previous_filename": previous,
            "status": status,
            "additions": additions,
            "deletions": deletions,
            "patch": if patch.is_empty() { Value::Null } else { json!(patch.trim_end_matches('\n')) },
        }));
    }
    files
}

/// What GitLab or Bitbucket said about a request it refused.
fn said(site: Site, name: &str, status: u16, body: &str) -> String {
    let answer: Value = serde_json::from_str(body).unwrap_or_default();
    let mut words: Vec<String> = Vec::new();
    let mut add = |value: &Value| match value {
        Value::String(s) if !s.trim().is_empty() => words.push(s.trim().to_owned()),
        Value::Array(list) => words.extend(
            list.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_owned()),
        ),
        // GitLab's errors by field: "title": ["can't be blank"].
        Value::Object(fields) => {
            for (field, said) in fields {
                for s in said
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                {
                    words.push(format!("{field} {s}"));
                }
            }
        }
        _ => {}
    };
    match site {
        Site::Bitbucket => {
            add(&answer["error"]["message"]);
            add(&answer["error"]["detail"]);
        }
        _ => {
            add(&answer["message"]);
            add(&answer["error"]);
        }
    }
    if words.is_empty() {
        answered(name, status)
    } else {
        words.join("\n")
    }
}

/// The words of what isn't done, for a merge or pull request's screen.
pub fn closing_note(repository: &crate::github::Repository) -> String {
    match repository.site {
        Site::Bitbucket => tr("Bitbucket can\u{2019}t open it again."),
        _ => tr_with(
            "It can be opened again on {site}.",
            &[("site", &repository.site_name())],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_diff_is_github_s_files() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n same\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 0..3\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hi\ndiff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\ndiff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y\ndiff --git a/i.png b/i.png\nnew file mode 100644\nBinary files /dev/null and b/i.png differ\n";
        let files = diff_files(diff);
        let shown: Vec<String> = files
            .iter()
            .map(|f| {
                format!(
                    "{} {} +{} -{} {}",
                    text(f, "status"),
                    text(f, "filename"),
                    f["additions"],
                    f["deletions"],
                    f["previous_filename"].as_str().unwrap_or("")
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                "modified src/a.rs +1 -1 ",
                "added new.txt +1 -0 ",
                "removed gone.txt +0 -1 ",
                "renamed y +0 -0 x",
                "added i.png +0 -0 "
            ]
        );
        assert_eq!(
            text(&files[0], "patch"),
            "@@ -1,2 +1,2 @@\n-old\n+new\n same"
        );
        assert!(files[3]["patch"].is_null());
    }

    #[test]
    fn gitlab_s_files() {
        let file = gitlab_file(&json!({
            "old_path": "a", "new_path": "b", "renamed_file": true, "new_file": false,
            "deleted_file": false, "diff": "@@ -1 +1,2 @@\n x\n+y\n",
        }));
        assert_eq!(text(&file, "status"), "renamed");
        assert_eq!(text(&file, "previous_filename"), "a");
        assert_eq!(
            (file["additions"].as_u64(), file["deletions"].as_u64()),
            (Some(1), Some(0))
        );
    }

    #[test]
    fn refusals_in_their_words() {
        assert_eq!(
            said(
                Site::GitLab,
                "GitLab",
                409,
                r#"{"message":["Another open merge request already exists"]}"#
            ),
            "Another open merge request already exists"
        );
        assert_eq!(
            said(
                Site::GitLab,
                "GitLab",
                400,
                r#"{"message":{"title":["can't be blank"]}}"#
            ),
            "title can't be blank"
        );
        assert_eq!(
            said(
                Site::GitLab,
                "GitLab",
                405,
                r#"{"message":"405 Method Not Allowed"}"#
            ),
            "405 Method Not Allowed"
        );
        assert_eq!(
            said(
                Site::Bitbucket,
                "Bitbucket",
                400,
                r#"{"type":"error","error":{"message":"Bad request","detail":"You can't merge this"}}"#
            ),
            "Bad request\nYou can't merge this"
        );
        assert_eq!(
            said(Site::Bitbucket, "Bitbucket", 500, "<html>"),
            "Bitbucket answered 500."
        );
    }
}

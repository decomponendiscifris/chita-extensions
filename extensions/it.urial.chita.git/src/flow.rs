//! Flow: feature, release and hotfix branches by the gitflow conventions the repository
//! is set up with (git-flow's `gitflow.branch.master`, `gitflow.prefix.*`, and
//! git-flow-next's `gitflow.branch.<kind>.type`, `.prefix`, `.parent`, `.startpoint` and
//! each branch's `gitflow.branch.<name>.base`), and the commit message convention
//! (`chita.commits`). Pure: the git runs are in `lib.rs`.

use chita_ext_sdk::{Action, ScreenRow, Section, tr, tr_in, tr_with};

/// The flow's branches and prefixes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conventions {
    /// Releases land here ("main").
    pub master: String,
    /// Features land here ("develop").
    pub develop: String,
    pub feature: String,
    pub release: String,
    pub hotfix: String,
    /// Before a release's tag ("v").
    pub versiontag: String,
    /// Set up in the repository's configuration (else these are defaults).
    pub configured: bool,
    /// Where a feature, a release and a hotfix start from, when the configuration names it
    /// (git-flow-next's `startpoint`); else develop, develop and master.
    pub starts: [Option<String>; 3],
    /// What a feature, a release and a hotfix finish into, when the configuration names it
    /// (git-flow-next's `parent`); else develop, master and master.
    pub parents: [Option<String>; 3],
    /// Branches' own bases (git-flow-next's `gitflow.branch.<name>.base`), finished into
    /// and updated from: a feature made from another feature, say.
    pub bases: Vec<(String, String)>,
}

impl Conventions {
    /// From `git config --get-regexp ^gitflow\.` output ("gitflow.branch.master main"),
    /// with `main_branch` as the default master when nothing is set. Both git-flow's keys
    /// and git-flow-next's are read (a branch's name in a key keeps its case; the rest is in
    /// lowercase, as git lists them).
    pub fn parse(output: &str, main_branch: &str) -> Conventions {
        let mut c = Conventions {
            master: main_branch.to_owned(),
            develop: "develop".into(),
            feature: "feature/".into(),
            release: "release/".into(),
            hotfix: "hotfix/".into(),
            versiontag: String::new(),
            configured: false,
            starts: [None, None, None],
            parents: [None, None, None],
            bases: Vec::new(),
        };
        // git-flow-next's: each branch type's settings, by its name.
        let mut bases_without_parent = Vec::new();
        let mut bases_with_parent = Vec::new();
        let mut master = None;
        let mut develop = None;
        let mut tag_prefix = None;
        for line in output.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            let value = value.trim().to_owned();
            match key.trim() {
                "gitflow.branch.master" | "gitflow.branch.main" => master = Some(value),
                "gitflow.branch.develop" => develop = Some(value),
                "gitflow.prefix.feature" => c.feature = value,
                "gitflow.prefix.release" => c.release = value,
                "gitflow.prefix.hotfix" => c.hotfix = value,
                "gitflow.prefix.versiontag" => c.versiontag = value,
                key => {
                    let Some((name, setting)) = key
                        .strip_prefix("gitflow.branch.")
                        .and_then(|rest| rest.rsplit_once('.'))
                    else {
                        continue;
                    };
                    let kind = Kind::named(name);
                    match (setting, kind) {
                        ("prefix", Some(Kind::Feature)) => c.feature = value,
                        ("prefix", Some(Kind::Release)) => c.release = value,
                        ("prefix", Some(Kind::Hotfix)) => c.hotfix = value,
                        ("parent", Some(kind)) => c.parents[kind.index()] = Some(value),
                        ("startpoint", Some(kind)) => c.starts[kind.index()] = Some(value),
                        ("tagprefix", Some(Kind::Release | Kind::Hotfix)) => {
                            tag_prefix.get_or_insert(value);
                        }
                        ("base", _) => c.bases.push((name.to_owned(), value)),
                        ("type", None) if value == "base" => bases_without_parent.push(name),
                        ("parent", None) => bases_with_parent.push(name),
                        ("type" | "prefix" | "startpoint" | "tagprefix", _) => {}
                        _ => continue,
                    }
                }
            }
            c.configured = true;
        }
        if let Some(prefix) = tag_prefix
            && c.versiontag.is_empty()
        {
            c.versiontag = prefix;
        }
        // Releases land on the base branch nothing is made from (main), work on the one
        // features finish into (develop).
        let topmost = bases_without_parent
            .iter()
            .find(|b| !bases_with_parent.contains(b))
            .map(|b| (*b).to_owned());
        let master = master
            .or_else(|| c.parents[Kind::Hotfix.index()].clone())
            .or(topmost);
        let develop = develop.or_else(|| c.parents[Kind::Feature.index()].clone());
        if let Some(master) = master {
            c.master = master;
        }
        if let Some(develop) = develop {
            c.develop = develop;
        }
        c
    }

    /// The base a branch was made with, as git-flow-next keeps it.
    pub fn base_of(&self, branch: &str) -> Option<&str> {
        self.bases
            .iter()
            .rev()
            .find(|(name, _)| name == branch)
            .map(|(_, base)| base.as_str())
            .filter(|base| !base.is_empty())
    }

    /// What the flow branch `name` of `kind` finishes into: its own base, else its kind's.
    pub fn finish_into<'a>(&'a self, name: &str, kind: Kind) -> &'a str {
        self.base_of(name).unwrap_or_else(|| kind.parent(self))
    }

    /// What the flow branch `name` of `kind` is brought up to date from: its own base, else
    /// where its kind starts from.
    pub fn update_from<'a>(&'a self, name: &str, kind: Kind) -> &'a str {
        self.base_of(name).unwrap_or_else(|| kind.base(self))
    }

    /// The configuration lines that set these up.
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        vec![
            ("gitflow.branch.master", self.master.clone()),
            ("gitflow.branch.develop", self.develop.clone()),
            ("gitflow.prefix.feature", self.feature.clone()),
            ("gitflow.prefix.release", self.release.clone()),
            ("gitflow.prefix.hotfix", self.hotfix.clone()),
            ("gitflow.prefix.versiontag", self.versiontag.clone()),
        ]
    }

    /// Which kind of branch `name` is, and its short name.
    pub fn kind_of<'a>(&self, name: &'a str) -> Option<(Kind, &'a str)> {
        if let Some(rest) = name.strip_prefix(&self.feature) {
            Some((Kind::Feature, rest))
        } else if let Some(rest) = name.strip_prefix(&self.release) {
            Some((Kind::Release, rest))
        } else if let Some(rest) = name.strip_prefix(&self.hotfix) {
            Some((Kind::Hotfix, rest))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Feature,
    Release,
    Hotfix,
}

impl Kind {
    /// Its name in git flow's configuration, and its section's id.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Feature => "feature",
            Kind::Release => "release",
            Kind::Hotfix => "hotfix",
        }
    }

    pub fn prefix(self, c: &Conventions) -> &str {
        match self {
            Kind::Feature => &c.feature,
            Kind::Release => &c.release,
            Kind::Hotfix => &c.hotfix,
        }
    }

    /// The kind a branch type's name in git-flow-next's settings is.
    fn named(name: &str) -> Option<Kind> {
        match name {
            "feature" => Some(Kind::Feature),
            "release" => Some(Kind::Release),
            "hotfix" => Some(Kind::Hotfix),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Kind::Feature => 0,
            Kind::Release => 1,
            Kind::Hotfix => 2,
        }
    }

    /// Where it starts from.
    pub fn base(self, c: &Conventions) -> &str {
        c.starts[self.index()].as_deref().unwrap_or(match self {
            Kind::Feature | Kind::Release => &c.develop,
            Kind::Hotfix => &c.master,
        })
    }

    /// What it finishes into (a release or a hotfix is then merged into develop too).
    pub fn parent(self, c: &Conventions) -> &str {
        c.parents[self.index()].as_deref().unwrap_or(match self {
            Kind::Feature => &c.develop,
            Kind::Release | Kind::Hotfix => &c.master,
        })
    }
}

/// The commit message convention the repository asks for (`chita.commits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitStyle {
    /// Anything goes.
    #[default]
    Plain,
    /// A short imperative subject: capitalised, no trailing period, at most 72 characters.
    Imperative,
    /// Conventional Commits: `type(scope): subject`.
    Conventional,
}

impl CommitStyle {
    pub fn parse(value: &str) -> CommitStyle {
        match value.trim() {
            "imperative" => CommitStyle::Imperative,
            "conventional" => CommitStyle::Conventional,
            _ => CommitStyle::Plain,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            CommitStyle::Plain => "plain",
            CommitStyle::Imperative => "imperative",
            CommitStyle::Conventional => "conventional",
        }
    }

    /// The row that says which convention is used.
    pub fn title(self) -> String {
        match self {
            CommitStyle::Plain => tr("Commit messages: no convention"),
            CommitStyle::Imperative => tr("Commit messages: imperative subject"),
            CommitStyle::Conventional => tr("Commit messages: conventional commits"),
        }
    }

    /// What's wrong with `message` under this style, in a sentence; `None` when it's fine.
    pub fn check(self, message: &str) -> Option<String> {
        let subject = message.lines().next().unwrap_or("").trim();
        if subject.is_empty() {
            return Some(tr("The first line is the subject; it\u{2019}s empty."));
        }
        match self {
            CommitStyle::Plain => None,
            CommitStyle::Imperative => {
                if subject.chars().count() > 72 {
                    return Some(tr_with(
                        "The subject is {count} characters; keep it to 72, and put the rest after an empty line.",
                        &[("count", &subject.chars().count().to_string())],
                    ));
                }
                if subject.ends_with('.') {
                    return Some(tr("The subject ends with a period; leave it out."));
                }
                if subject.chars().next().is_some_and(|c| c.is_lowercase()) {
                    return Some(tr("The subject starts with a small letter; capitalize it."));
                }
                let first = subject
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_lowercase();
                if (first.ends_with("ed") && first.len() > 3 && first != "embed" && first != "shed")
                    || (first.ends_with("ing") && first.len() > 4)
                    || first == "fixes"
                    || first == "adds"
                    || first == "changes"
                    || first == "updates"
                {
                    return Some(tr_with(
                        "The subject starts with \u{201C}{word}\u{201D}; say what the commit does, as an order: \u{201C}Fix\u{201D}, \u{201C}Add\u{201D}, \u{201C}Change\u{201D}.",
                        &[("word", subject.split_whitespace().next().unwrap_or(""))],
                    ));
                }
                None
            }
            CommitStyle::Conventional => {
                let Some((head, rest)) = subject.split_once(':') else {
                    return Some(tr(
                        "Conventional Commits: \u{201C}type(scope): subject\u{201D}, as in \u{201C}fix(parser): handle empty input\u{201D}.",
                    ));
                };
                let kind = head.trim_end_matches('!');
                let kind = kind.split_once('(').map(|(k, _)| k).unwrap_or(kind);
                const TYPES: &[&str] = &[
                    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci",
                    "chore", "revert",
                ];
                if !TYPES.contains(&kind) {
                    return Some(tr_with(
                        "\u{201C}{type}\u{201D} isn\u{2019}t a Conventional Commits type: {types}.",
                        &[("type", kind), ("types", &crate::said::listed(TYPES))],
                    ));
                }
                if rest.trim().is_empty() {
                    return Some(tr("Nothing after the colon: say what changed."));
                }
                None
            }
        }
    }
}

/// A flow branch as the screen lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowBranch {
    pub kind: Kind,
    pub name: String,
    pub short: String,
    pub current: bool,
    pub upstream: String,
    /// The last commit's time, in seconds since 1970.
    pub time: i64,
    pub subject: String,
}

/// How Pull brings the upstream in (`pull.rebase`, `pull.ff`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullStyle {
    /// Git's default: a merge commit when needed.
    #[default]
    Merge,
    Rebase,
    /// `pull.ff=only`: fails rather than merging or rebasing.
    FastForwardOnly,
}

impl PullStyle {
    /// From `pull.rebase` and `pull.ff` as `config --get` prints them, written in any of the
    /// ways git reads.
    pub fn parse(rebase: &str, ff: &str) -> PullStyle {
        if ff.trim() == "only" {
            PullStyle::FastForwardOnly
        } else if crate::repo::Config::truth(rebase) == Some(true)
            || matches!(rebase.trim(), "merges" | "m" | "interactive" | "i")
        {
            PullStyle::Rebase
        } else {
            PullStyle::Merge
        }
    }

    pub fn title(self) -> String {
        match self {
            PullStyle::Merge => tr("Pull merges"),
            PullStyle::Rebase => tr("Pull rebases"),
            PullStyle::FastForwardOnly => tr("Pull fast-forwards only"),
        }
    }
}

/// The question before finishing the flow branch `name` (`short` without its prefix) of
/// `kind`.
pub fn finish_question(kind: Kind, name: &str, short: &str, c: &Conventions) -> String {
    let tag = format!("{}{short}", c.versiontag);
    let into = c.finish_into(name, kind);
    match kind {
        Kind::Feature => tr_with(
            "Finish the feature {name}? It\u{2019}s merged into {develop} and its branch deleted.",
            &[("name", short), ("develop", into)],
        ),
        Kind::Release => tr_with(
            "Finish the release {name}? It\u{2019}s merged into {master}, tagged {tag}, merged back into {develop} and its branch deleted.",
            &[
                ("name", short),
                ("master", into),
                ("tag", &tag),
                ("develop", &c.develop),
            ],
        ),
        Kind::Hotfix => tr_with(
            "Finish the hotfix {name}? It\u{2019}s merged into {master}, tagged {tag}, merged into {develop} and its branch deleted.",
            &[
                ("name", short),
                ("master", into),
                ("tag", &tag),
                ("develop", &c.develop),
            ],
        ),
    }
}

/// What the Branches screen shows of the flow: the feature, release and hotfix branches in
/// their sections (when the repository uses git flow), then the conventions (the flow's
/// branches, or that it isn't used; commit messages; how Pull brings changes in).
pub fn sections(
    c: &Conventions,
    branches: &[FlowBranch],
    style: CommitStyle,
    pull: PullStyle,
    fetch_every: Option<u32>,
    offers: &crate::screens::Offers<'_>,
) -> Vec<Section> {
    let mut sections = Vec::new();
    let kinds: Vec<(Kind, String)> = if c.configured {
        vec![
            (Kind::Feature, tr("Features")),
            (Kind::Release, tr_in("git flow", "Releases")),
            (Kind::Hotfix, tr("Hotfixes")),
        ]
    } else {
        Vec::new()
    };
    for (kind, title) in kinds {
        let mut section = Section::new(kind.word(), title);
        for b in branches.iter().filter(|b| b.kind == kind) {
            let mut parts = vec![b.name.clone()];
            if !b.upstream.is_empty() {
                parts.push(tr_with(
                    "published as {upstream}",
                    &[("upstream", &b.upstream)],
                ));
            }
            if !b.subject.is_empty() {
                parts.push(b.subject.clone());
            }
            let finish_text = finish_question(kind, &b.name, &b.short, c);
            let mut row = ScreenRow::new(format!("local:{}", b.name), b.short.clone())
                .subtitle(parts.join(" \u{00B7} "))
                .time(b.time)
                .symbol(
                    match kind {
                        Kind::Feature => "leaf",
                        Kind::Release => "shippingbox",
                        Kind::Hotfix => "bandage",
                    },
                    if b.current { "green" } else { "gray" },
                )
                .action(
                    Action::new("flow-finish", tr("Finish"))
                        .symbol("checkmark.circle")
                        .destructive(finish_text),
                )
                .action(Action::new("flow-publish", tr("Publish")).symbol("arrow.up.to.line"));
            if b.current {
                row = row.badge(tr("current"));
            } else {
                row = row
                    .action(Action::new("checkout", tr("Check Out")).symbol("arrow.right.circle"))
                    .primary("checkout");
            }
            for action in offers.actions(&row.id, &b.name) {
                row = row.action(action);
            }
            section = section.row(row);
        }
        if !section.rows.is_empty() {
            sections.push(section);
        }
    }
    let mut conventions = Section::new("conventions", tr("Conventions"));
    conventions = conventions.row(if c.configured {
        let prefixes = [
            ("feature", c.feature.as_str()),
            ("release", c.release.as_str()),
            ("hotfix", c.hotfix.as_str()),
            ("prefix", c.versiontag.as_str()),
        ];
        ScreenRow::new(
            "branches",
            tr_with(
                "Git flow: releases on {master}, work on {develop}",
                &[("master", &c.master), ("develop", &c.develop)],
            ),
        )
        .subtitle(if c.versiontag.is_empty() {
            tr_with(
                "Prefixes {feature}, {release}, {hotfix}; tags without a prefix",
                &prefixes[..3],
            )
        } else {
            tr_with(
                "Prefixes {feature}, {release}, {hotfix}; tags with \u{201C}{prefix}\u{201D}",
                &prefixes,
            )
        })
        .symbol("point.3.connected.trianglepath.dotted", "accent")
    } else {
        ScreenRow::new("branches", tr("Git flow isn\u{2019}t used here"))
            .subtitle(tr_with(
                "Branches go as you name them. With git flow, work goes on {develop}, releases on {master}, and the branch menu starts and finishes features, releases and hotfixes.",
                &[("develop", &c.develop), ("master", &c.master)],
            ))
            .symbol("point.3.connected.trianglepath.dotted", "gray")
            .action(
                Action::new("flow-setup", tr("Use Git Flow Here\u{2026}"))
                    .symbol("checkmark.circle")
                    .asking(tr_with(
                        "Git flow is a way of working with branches: daily work goes on {develop}, {master} holds only releases, and each feature, release or urgent fix gets a branch of its own. Chita makes {develop} if it isn\u{2019}t there, and the branch menu gets Start and Finish for each kind. Only this repository\u{2019}s settings on this Mac change.",
                        &[("develop", &c.develop), ("master", &c.master)],
                    )),
            )
    });
    conventions = conventions.row(
        ScreenRow::new("commits", style.title())
            .subtitle(match style {
                CommitStyle::Plain => tr("Commit… takes any message."),
                CommitStyle::Imperative => tr("A capitalized imperative subject, no trailing period, 72 characters at most; Commit… asks again if the message doesn\u{2019}t follow this."),
                CommitStyle::Conventional => tr("type(scope): subject, with the usual types; Commit… asks again if the message doesn\u{2019}t follow this."),
            })
            .symbol("text.quote", "accent")
            .action(Action::new("flow-style-imperative", tr("Imperative Subject")).symbol("text.cursor"))
            .action(Action::new("flow-style-conventional", tr("Conventional Commits")).symbol("text.badge.checkmark"))
            .action(Action::new("flow-style-plain", tr("No Convention")).symbol("xmark.circle")),
    );
    conventions = conventions.row(
        ScreenRow::new("pull", pull.title())
            .subtitle(match pull {
                PullStyle::Merge => tr("What the upstream has is merged into your branch (a merge commit when the histories diverged)."),
                PullStyle::Rebase => tr("Your commits are replayed on top of the upstream: a straight history, no merge commits."),
                PullStyle::FastForwardOnly => tr("Pull only moves the branch forward; when the histories diverged it stops and says so."),
            })
            .symbol("arrow.down", "accent")
            .action(Action::new("flow-pull-merge", tr("Merge")).symbol("arrow.triangle.merge"))
            .action(Action::new("flow-pull-rebase", tr("Rebase")).symbol("arrow.triangle.swap"))
            .action(Action::new("flow-pull-ff", tr("Fast-Forward Only")).symbol("arrow.right")),
    );
    let every = |minutes: u32| match minutes {
        0 => tr("Off"),
        60 => tr("Every Hour"),
        m => tr_with("Every {count} Minutes", &[("count", &m.to_string())]),
    };
    let mut fetching = ScreenRow::new(
        "fetch",
        match fetch_every {
            Some(m) => tr_with("Fetch Automatically: {every}", &[("every", &every(m))]),
            None => tr("Fetch Automatically: Off"),
        },
    )
    .subtitle(tr("While this repository is open in Chita, what\u{2019}s new on its servers is fetched on its own and counted in the header. A server that would ask for a password is left for Fetch."))
    .symbol("arrow.triangle.2.circlepath", "accent");
    for minutes in crate::FETCH_EVERY {
        fetching = fetching.action(
            Action::new(format!("fetch-every-{minutes}"), every(minutes)).symbol(if minutes == 0 {
                "xmark.circle"
            } else {
                "clock"
            }),
        );
    }
    conventions = conventions.row(fetching);
    sections.push(conventions);
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conventions_come_from_the_configuration_with_defaults() {
        let c = Conventions::parse(
            "gitflow.branch.master main\ngitflow.prefix.versiontag v\n",
            "master",
        );
        assert!(
            c.configured && c.master == "main" && c.develop == "develop" && c.versiontag == "v"
        );
        assert_eq!(c.kind_of("feature/x"), Some((Kind::Feature, "x")));
        assert_eq!(c.kind_of("hotfix/1.0.1"), Some((Kind::Hotfix, "1.0.1")));
        assert_eq!(c.kind_of("main"), None);
        let d = Conventions::parse("", "trunk");
        assert!(!d.configured && d.master == "trunk");
        assert_eq!(Kind::Hotfix.base(&d), "trunk");
        assert_eq!(Kind::Feature.base(&d), "develop");
        assert_eq!(d.settings().len(), 6);
    }

    #[test]
    fn git_flow_next_settings_are_read_too() {
        // As git-flow-next writes them (this repository's own, in part).
        let c = Conventions::parse(
            "gitflow.version 1.0\n\
             gitflow.branch.main.type base\n\
             gitflow.branch.develop.type base\n\
             gitflow.branch.develop.parent main\n\
             gitflow.branch.feature.type topic\n\
             gitflow.branch.feature.parent develop\n\
             gitflow.branch.feature.startpoint develop\n\
             gitflow.branch.feature.prefix feat/\n\
             gitflow.branch.release.type topic\n\
             gitflow.branch.release.parent main\n\
             gitflow.branch.release.startpoint develop\n\
             gitflow.branch.release.prefix rel/\n\
             gitflow.branch.hotfix.type topic\n\
             gitflow.branch.hotfix.parent main\n\
             gitflow.branch.hotfix.startpoint main\n\
             gitflow.branch.hotfix.prefix fix/\n\
             gitflow.branch.hotfix.tagprefix v\n\
             gitflow.branch.feat/Accounts.base feat/header\n",
            "master",
        );
        assert!(c.configured);
        assert_eq!((c.master.as_str(), c.develop.as_str()), ("main", "develop"));
        assert_eq!(
            (c.feature.as_str(), c.release.as_str(), c.hotfix.as_str()),
            ("feat/", "rel/", "fix/")
        );
        assert_eq!(c.versiontag, "v");
        assert_eq!(
            c.kind_of("feat/Accounts"),
            Some((Kind::Feature, "Accounts"))
        );
        // A branch's own base: finished into, brought up to date from.
        assert_eq!(c.finish_into("feat/Accounts", Kind::Feature), "feat/header");
        assert_eq!(c.update_from("feat/Accounts", Kind::Feature), "feat/header");
        assert_eq!(c.finish_into("feat/other", Kind::Feature), "develop");
        assert_eq!(c.finish_into("rel/1.0", Kind::Release), "main");
        assert_eq!(c.update_from("rel/1.0", Kind::Release), "develop");
        assert_eq!(Kind::Hotfix.base(&c), "main");
        assert!(
            finish_question(Kind::Feature, "feat/Accounts", "Accounts", &c).contains("feat/header")
        );
        // Branches only, named otherwise: main is the one nothing is made from.
        let bases = Conventions::parse(
            "gitflow.branch.trunk.type base\ngitflow.branch.work.type base\ngitflow.branch.work.parent trunk\ngitflow.branch.feature.parent work\n",
            "main",
        );
        assert_eq!(
            (bases.master.as_str(), bases.develop.as_str()),
            ("trunk", "work")
        );
    }

    #[test]
    fn commit_styles_check_the_subject() {
        let i = CommitStyle::Imperative;
        assert_eq!(i.check("Fix the parser on empty input"), None);
        assert!(i.check("fix it").unwrap().contains("small letter"));
        assert!(i.check("Fixed it").unwrap().contains("Fixed"));
        assert!(i.check("Adding things").unwrap().contains("Adding"));
        assert!(i.check("Fix it.").unwrap().contains("period"));
        assert!(i.check(&"A".repeat(80)).unwrap().contains("80 characters"));
        assert!(i.check("").unwrap().contains("empty"));
        let c = CommitStyle::Conventional;
        assert_eq!(c.check("fix(parser): handle empty input"), None);
        assert_eq!(c.check("feat!: drop the old API"), None);
        assert!(c.check("Fix the parser").unwrap().contains("type(scope)"));
        assert!(
            c.check("bug: x")
                .unwrap()
                .contains("isn\u{2019}t a Conventional Commits type")
        );
        assert!(c.check("fix:").unwrap().contains("Nothing after"));
        assert_eq!(CommitStyle::Plain.check("whatever"), None);
        assert_eq!(
            CommitStyle::parse("conventional"),
            CommitStyle::Conventional
        );
        assert_eq!(CommitStyle::parse("x"), CommitStyle::Plain);
    }

    #[test]
    fn the_flow_screen_lists_branches_by_kind() {
        let c = Conventions::parse("gitflow.branch.master main\n", "main");
        let branches = vec![
            FlowBranch {
                kind: Kind::Feature,
                name: "feature/a".into(),
                short: "a".into(),
                current: true,
                upstream: String::new(),
                time: 1_700_000_000,
                subject: "S".into(),
            },
            FlowBranch {
                kind: Kind::Release,
                name: "release/1.0".into(),
                short: "1.0".into(),
                current: false,
                upstream: "origin/release/1.0".into(),
                time: 1_700_000_000,
                subject: "S".into(),
            },
        ];
        let offers = crate::screens::Offers {
            current: "feature/a",
            pulls: false,
        };
        let shown = sections(
            &c,
            &branches,
            CommitStyle::Imperative,
            PullStyle::Rebase,
            None,
            &offers,
        );
        assert!(shown.last().unwrap().rows[2].title.contains("rebases"));
        assert_eq!(PullStyle::parse("", "only"), PullStyle::FastForwardOnly);
        for rebases in ["merges", "m", "i", "True", "yes", "on", "1"] {
            assert_eq!(PullStyle::parse(rebases, ""), PullStyle::Rebase);
        }
        for merges in ["false", "No", "off", "0", ""] {
            assert_eq!(PullStyle::parse(merges, ""), PullStyle::Merge);
        }
        assert_eq!(
            shown.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["feature", "release", "conventions"]
        );
        assert_eq!(shown[0].rows[0].badge, "current");
        assert!(
            shown[1].rows[0]
                .subtitle
                .contains("published as origin/release/1.0")
        );
        assert!(shown[1].rows[0].actions.iter().any(|a| a.id == "checkout"));
        assert!(
            shown.last().unwrap().rows[0]
                .actions
                .iter()
                .all(|a| a.id != "flow-setup")
        );
        // Not using git flow: no flow sections, and the conventions offer it.
        let unset = sections(
            &Conventions::parse("", "main"),
            &[],
            CommitStyle::Plain,
            PullStyle::Merge,
            None,
            &offers,
        );
        assert_eq!(unset.len(), 1);
        assert!(
            unset[0].rows[0]
                .actions
                .iter()
                .any(|a| a.id == "flow-setup")
        );
    }
}

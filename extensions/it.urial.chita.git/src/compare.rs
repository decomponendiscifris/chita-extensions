//! Two branches (or a commit and the one checked out) side by side: the commits only one
//! of them has, and what each changed since they parted.

use crate::history::{Commit, commit_section};
use chita_ext_sdk::{Action, Screen, tr, tr_with};

/// How a ref is named on the screen: a commit by its short hash, a branch by its name.
pub fn label(reference: &str) -> String {
    if reference.len() >= 7
        && reference.len() <= 64
        && reference.bytes().all(|b| b.is_ascii_hexdigit())
    {
        reference[..7].to_owned()
    } else {
        reference.to_owned()
    }
}

/// The screen comparing `other` with what's checked out (`current`, its branch's name or
/// "HEAD"): `theirs` are the commits only `other` has, `ours` those only `current` has.
pub fn screen(
    other: &str,
    current: &str,
    theirs: &[Commit],
    ours: &[Commit],
    branch: Option<&str>,
) -> Screen {
    let other_name = label(other);
    let mut screen = Screen::new()
        .inspector("commit-show")
        .heading(
            tr_with(
                "{one} and {other}",
                &[("one", &other_name), ("other", current)],
            ),
            match (theirs.len(), ours.len()) {
                (0, 0) => tr("Same commits"),
                _ => tr("Commits only one of them has"),
            },
            "arrow.left.arrow.right",
            "gray",
        )
        .empty(tr_with(
            "{one} and {other} have the same commits.",
            &[("one", &other_name), ("other", current)],
        ));
    if !theirs.is_empty() {
        screen = screen.toolbar(
            Action::new(
                "compare-diff-theirs",
                tr_with("What {branch} Changed", &[("branch", &other_name)]),
            )
            .symbol("plus.forwardslash.minus"),
        );
    }
    if !ours.is_empty() {
        screen = screen.toolbar(
            Action::new(
                "compare-diff-ours",
                tr_with("What {branch} Changed", &[("branch", current)]),
            )
            .symbol("plus.forwardslash.minus"),
        );
    }
    if !theirs.is_empty() {
        screen = screen.section(commit_section(
            "theirs",
            tr_with("Only on {branch}", &[("branch", &other_name)]),
            theirs,
            branch,
        ));
    }
    if !ours.is_empty() {
        screen = screen.section(commit_section(
            "ours",
            tr_with("Only on {branch}", &[("branch", current)]),
            ours,
            branch,
        ));
    }
    screen
}

/// The two compared, from the screen's item: `one..two` (two branches, tags or commits;
/// a name git takes never holds ".."), or one alone, with what's checked out.
pub fn pair(item: &str) -> (&str, &str) {
    match item.split_once("..") {
        Some((one, two)) if !one.is_empty() && !two.is_empty() && !two.starts_with('.') => {
            (one, two)
        }
        _ => (item, "HEAD"),
    }
}

/// The ranges for git: commits only `one` has, then those only `two` has; and for `diff`,
/// what `one` changed since the two parted, then what `two` did.
pub fn ranges(one: &str, two: &str) -> [String; 4] {
    [
        format!("{two}..{one}"),
        format!("{one}..{two}"),
        format!("{two}...{one}"),
        format!("{one}...{two}"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
        Commit {
            hash: hash.into(),
            short: hash[..7].into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            author: "Ann".into(),
            time: 0,
            refs: String::new(),
            subject: subject.into(),
        }
    }

    #[test]
    fn each_side_gets_its_own_commits_and_its_diff() {
        let theirs = [commit("aaaaaaa1", &["ccccccc1"], "Feature")];
        let screen = screen("feature/x", "main", &theirs, &[], Some("main"));
        let ids: Vec<&str> = screen.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["theirs"]);
        assert_eq!(screen.sections[0].title, "Only on feature/x");
        let toolbar: Vec<&str> = screen.toolbar.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(toolbar, ["compare-diff-theirs"]);
        assert_eq!(
            super::screen("feature/x", "main", &[], &[], None)
                .sections
                .len(),
            0
        );
        assert_eq!(label("0123456789abcdef0123456789abcdef01234567"), "0123456");
        assert_eq!(label("feature/x"), "feature/x");
        assert_eq!(ranges("dev", "HEAD")[0], "HEAD..dev");
        assert_eq!(ranges("dev", "HEAD")[3], "dev...HEAD");
        assert_eq!(pair("dev"), ("dev", "HEAD"));
        assert_eq!(pair("v1.0..main"), ("v1.0", "main"));
        assert_eq!(pair("a...b"), ("a...b", "HEAD"));
    }
}

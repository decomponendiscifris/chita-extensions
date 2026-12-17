//! Older commits edited: a message changed, a commit folded into the one before, moved
//! earlier or later, or taken out. Each is one rebase, with the list of what to do written
//! here (picks, drops and fixups only, which Chita checks before git gets it).

/// What's done to a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// Its message changed: a commit with the new message and no changes is folded in.
    Reword,
    /// Made one with the commit before it, both messages kept.
    Combine,
    /// Swapped with the commit before it.
    Earlier,
    /// Swapped with the commit after it.
    Later,
    /// Taken out of the branch.
    Remove,
}

impl Edit {
    pub fn from_command(command: &str) -> Option<Edit> {
        Some(match command {
            "edit-message" => Edit::Reword,
            "combine-previous" => Edit::Combine,
            "move-earlier" => Edit::Earlier,
            "move-later" => Edit::Later,
            "remove-commit" => Edit::Remove,
            _ => return None,
        })
    }

    /// Whether the rebase starts before the commit's parent (it touches the parent too).
    pub fn reaches_parent(self) -> bool {
        matches!(self, Edit::Combine | Edit::Earlier)
    }

    /// Whether a commit with a message and no changes is made first, for the rebase to fold in.
    pub fn needs_message(self) -> bool {
        matches!(self, Edit::Reword | Edit::Combine)
    }
}

/// The rebase's list: `commits` are those after where it starts, oldest first; `target` the
/// commit edited; `message` the commit with the message to give it, when the edit makes
/// one. None when the edit can't be made there (no commit before or after it).
pub fn todo(commits: &[String], target: &str, edit: Edit, message: Option<&str>) -> Option<String> {
    let at = commits.iter().position(|c| c == target)?;
    let mut lines: Vec<String> = Vec::with_capacity(commits.len() + 1);
    match edit {
        Edit::Reword => {
            for (i, commit) in commits.iter().enumerate() {
                lines.push(format!("pick {commit}"));
                if i == at {
                    lines.push(format!("fixup -C {}", message?));
                }
            }
        }
        Edit::Combine => {
            if at == 0 {
                return None;
            }
            for (i, commit) in commits.iter().enumerate() {
                if i == at {
                    lines.push(format!("fixup {commit}"));
                    lines.push(format!("fixup -C {}", message?));
                } else {
                    lines.push(format!("pick {commit}"));
                }
            }
        }
        Edit::Earlier | Edit::Later => {
            let (a, b) = if edit == Edit::Earlier {
                (at.checked_sub(1)?, at)
            } else {
                (at, (at + 1 < commits.len()).then_some(at + 1)?)
            };
            let mut order: Vec<&String> = commits.iter().collect();
            order.swap(a, b);
            lines.extend(order.into_iter().map(|c| format!("pick {c}")));
        }
        Edit::Remove => {
            for (i, commit) in commits.iter().enumerate() {
                lines.push(format!(
                    "{} {commit}",
                    if i == at { "drop" } else { "pick" }
                ));
            }
        }
    }
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// The rebase's list for several commits at once: `commits` from where it starts, oldest
/// first; `chosen` those edited, oldest first. With `message` (a commit with the message to
/// give them) they're made one where the oldest is; without, they're taken out. None when
/// one of them isn't in the list.
pub fn todo_several(
    commits: &[String],
    chosen: &[String],
    message: Option<&str>,
) -> Option<String> {
    if chosen.iter().any(|c| !commits.contains(c)) {
        return None;
    }
    let mut lines: Vec<String> = Vec::with_capacity(commits.len() + 1);
    for commit in commits {
        if !chosen.contains(commit) {
            lines.push(format!("pick {commit}"));
            continue;
        }
        let Some(message) = message else {
            lines.push(format!("drop {commit}"));
            continue;
        };
        // The oldest takes the others in, then the message; the others aren't picked again.
        if Some(commit) == chosen.first() {
            lines.push(format!("pick {commit}"));
            lines.extend(chosen[1..].iter().map(|c| format!("fixup {c}")));
            lines.push(format!("fixup -C {message}"));
        }
    }
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// The last of `commits` that `todo` leaves as it is, all those before it too: git starts
/// from there.
pub fn untouched<'a>(commits: &'a [String], todo: &str) -> Option<&'a String> {
    commits
        .iter()
        .zip(todo.lines())
        .take_while(|(commit, line)| line.strip_prefix("pick ") == Some(commit))
        .last()
        .map(|(commit, _)| commit)
}

/// Reads `rev-list --reverse --parents <range>`: the commits oldest first, or None when one
/// of them is a merge (a rebase would flatten it).
pub fn linear(rev_list: &str) -> Option<Vec<String>> {
    rev_list
        .lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let mut words = line.split(' ');
            let commit = words.next()?.to_owned();
            let _parent = words.next();
            words.next().is_none().then_some(commit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebase_starts_after_the_commits_it_leaves() {
        let commits = ["a", "b", "c"].map(String::from);
        for (todo, start) in [
            ("pick a\npick b\nfixup -C m\npick c\n", Some("b")),
            ("pick a\ndrop b\npick c\n", Some("a")),
            ("pick b\npick a\npick c\n", None),
        ] {
            assert_eq!(untouched(&commits, todo).map(String::as_str), start);
        }
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn each_edit_writes_its_list() {
        let c = list(&["aaaa", "bbbb", "cccc"]);
        assert_eq!(
            todo(&c, "bbbb", Edit::Reword, Some("eeee")).unwrap(),
            "pick aaaa\npick bbbb\nfixup -C eeee\npick cccc\n"
        );
        assert_eq!(
            todo(&c, "bbbb", Edit::Combine, Some("eeee")).unwrap(),
            "pick aaaa\nfixup bbbb\nfixup -C eeee\npick cccc\n"
        );
        assert_eq!(
            todo(&c, "bbbb", Edit::Earlier, None).unwrap(),
            "pick bbbb\npick aaaa\npick cccc\n"
        );
        assert_eq!(
            todo(&c, "bbbb", Edit::Later, None).unwrap(),
            "pick aaaa\npick cccc\npick bbbb\n"
        );
        assert_eq!(
            todo(&c, "aaaa", Edit::Remove, None).unwrap(),
            "drop aaaa\npick bbbb\npick cccc\n"
        );
        // Nothing before the first, nothing after the last, nothing without the message.
        assert_eq!(todo(&c, "aaaa", Edit::Earlier, None), None);
        assert_eq!(todo(&c, "aaaa", Edit::Combine, Some("eeee")), None);
        assert_eq!(todo(&c, "cccc", Edit::Later, None), None);
        assert_eq!(todo(&c, "bbbb", Edit::Reword, None), None);
        assert_eq!(todo(&c, "dddd", Edit::Remove, None), None);
    }

    #[test]
    fn merges_are_not_rewritten() {
        assert_eq!(linear("a1 p1\nb2 a1\n"), Some(list(&["a1", "b2"])));
        assert_eq!(linear("r0\na1 r0\n"), Some(list(&["r0", "a1"])));
        assert_eq!(linear("a1 p1\nm2 a1 x9\n"), None);
    }
}

//! Patches: a commit saved as a file to send (as `git format-patch` names and writes it, so
//! `git am` takes it), and a patch file in the folder applied: as commits when it holds
//! them (an email-style patch), or as changes to the files. Pure.

/// The file a commit is saved to: `0001-fix-the-parser.patch`, as `git format-patch`
/// names it.
pub fn file_name(number: usize, subject: &str) -> String {
    let mut slug = String::new();
    for c in subject.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 52 {
            break;
        }
    }
    let slug = slug.trim_matches(|c| c == '-' || c == '.');
    let slug = if slug.is_empty() { "patch" } else { slug };
    format!("{number:04}-{slug}.patch")
}

/// An email-style patch as the `number`th of `count`: its subject's `[PATCH]` made
/// `[PATCH 2/3]`, as `git format-patch` numbers a series.
pub fn numbered(patch: &[u8], number: usize, count: usize) -> Vec<u8> {
    const SUBJECT: &[u8] = b"Subject: [PATCH]";
    let mut done = false;
    let mut out = Vec::with_capacity(patch.len() + 8);
    for line in patch.split_inclusive(|b| *b == b'\n') {
        match line.strip_prefix(SUBJECT) {
            Some(rest) if !done => {
                done = true;
                out.extend(format!("Subject: [PATCH {number}/{count}]").into_bytes());
                out.extend(rest);
            }
            _ => out.extend(line),
        }
    }
    out
}

/// Whether a file's name is one of a numbered series (`0001-fix.patch`).
pub fn numbered_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.len() > 5
        && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && name.as_bytes()[4] == b'-'
        && lower.ends_with(".patch")
}

/// Whether a patch file holds commits (`From <hash> …` then a `From:` and a `Subject:`, as
/// `format-patch` and mail write them) rather than only changes to files.
pub fn holds_commits(text: &str) -> bool {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("");
    first.starts_with("From ")
        && text.lines().take(30).any(|l| l.starts_with("From: "))
        && text.lines().take(30).any(|l| l.starts_with("Subject: "))
}

/// Whether a file in the folder is offered to apply, by its name.
pub fn is_patch_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".patch", ".diff", ".mbox", ".eml"]
        .iter()
        .any(|e| lower.ends_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_patch_is_named_as_format_patch_names_it() {
        assert_eq!(
            file_name(1, "Fix the parser: it lost a byte"),
            "0001-Fix-the-parser-it-lost-a-byte.patch"
        );
        assert_eq!(file_name(12, "   "), "0012-patch.patch");
        assert_eq!(file_name(1, "Ünïcode ok?"), "0001-n-code-ok.patch");
        assert!(file_name(1, &"x".repeat(200)).len() < 70);
    }

    #[test]
    fn a_series_is_numbered_as_format_patch_numbers_it() {
        let mail = b"From 0a1b Mon Sep 17 00:00:00 2001\nFrom: Ann <a@example.com>\nSubject: [PATCH] Fix\n\nSubject: [PATCH] in the body\n";
        assert_eq!(
            numbered(mail, 2, 3),
            b"From 0a1b Mon Sep 17 00:00:00 2001\nFrom: Ann <a@example.com>\nSubject: [PATCH 2/3] Fix\n\nSubject: [PATCH] in the body\n"
        );
        assert!(numbered_name("0001-Fix.patch") && numbered_name("0012-x.PATCH"));
        assert!(
            !numbered_name("fix.patch")
                && !numbered_name("0001-x.diff")
                && !numbered_name("001-x.patch")
        );
    }

    #[test]
    fn email_patches_hold_commits_and_plain_diffs_do_not() {
        let mail = "From 0a1b Mon Sep 17 00:00:00 2001\nFrom: Ann <a@example.com>\nDate: Fri, 1 Jan 2027\nSubject: [PATCH] Fix\n\nbody\n---\ndiff --git a/x b/x\n";
        assert!(holds_commits(mail));
        assert!(!holds_commits("diff --git a/x b/x\n--- a/x\n+++ b/x\n"));
        assert!(
            is_patch_name("0001-Fix.PATCH") && is_patch_name("x.diff") && !is_patch_name("x.txt")
        );
    }
}

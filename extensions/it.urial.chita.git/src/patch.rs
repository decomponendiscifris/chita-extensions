//! Parts of a diff given back to git to stage, unstage or discard: the names in it, as git
//! quotes them, made to start from the repository's root; a new file's diff as git writes
//! it. What's in a hunk is the files' own text, whatever it looks like. Pure.

/// A path as a patch names it (`side` is `a/`, `b/` or nothing): quoted as git quotes it
/// when it holds a quote, a backslash or a control character (a tab, a newline), else as it
/// is.
pub fn quoted(side: &str, path: &str) -> String {
    if !path
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return format!("{side}{path}");
    }
    let mut out = String::from("\"");
    out.push_str(side);
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let mut bytes = [0; 4];
                for b in c.encode_utf8(&mut bytes).bytes() {
                    out.push_str(&format!("\\{b:03o}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A name as it is, from how git writes it: in quotes with C's escapes, or plain.
pub fn unquoted(name: &str) -> String {
    let Some(inner) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else {
        return name.to_owned();
    };
    let mut out: Vec<u8> = Vec::with_capacity(inner.len());
    let mut bytes = inner.bytes().peekable();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b't') => out.push(b'\t'),
            Some(b'n') => out.push(b'\n'),
            Some(b'v') => out.push(11),
            Some(b'f') => out.push(12),
            Some(b'r') => out.push(b'\r'),
            Some(digit @ b'0'..=b'7') => {
                let mut code = u32::from(digit - b'0');
                for _ in 0..2 {
                    if let Some(next @ b'0'..=b'7') = bytes.peek().copied() {
                        code = code * 8 + u32::from(next - b'0');
                        bytes.next();
                    }
                }
                out.push(u8::try_from(code).unwrap_or(b'?'));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A name in a patch without its side: `a/` and `b/`, or what the user's settings have git
/// write there (`diff.mnemonicPrefix`: the commit, the index, the work tree, an object).
fn without_side(name: &str) -> Option<String> {
    let (side, name) = name.split_once('/')?;
    matches!(side, "a" | "b" | "c" | "i" | "w" | "o" | "1" | "2").then(|| name.to_owned())
}

/// The two names of a `diff --git` line (what follows it), without their sides.
pub fn names(rest: &str) -> Option<(String, String)> {
    let bare = |name: &str| without_side(&unquoted(name));
    let (first, second) = if let Some(quoted) = rest.strip_prefix('"') {
        // Its end is the first quote that isn't escaped.
        let mut escaped = false;
        let end = quoted.char_indices().find_map(|(at, c)| {
            let ends = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            ends.then_some(at)
        })?;
        (&rest[..end + 2], rest.get(end + 3..)?)
    } else if rest.ends_with('"') {
        rest.split_once(" \"")
            .map(|(a, _)| (a, &rest[a.len() + 1..]))?
    } else {
        // The same name on both sides, whatever it holds; else a rename.
        let half = rest.len() / 2;
        match (rest.get(..half), rest.get(half..)) {
            (Some(a), Some(b)) if a.get(1..) == b.get(2..) && b.starts_with(' ') => (a, &b[1..]),
            _ => ["b", "w", "i", "c", "o", "2", "1"]
                .iter()
                .find_map(|side| rest.split_once(&format!(" {side}/")))
                .map(|(a, _)| (a, &rest[a.len() + 1..]))?,
        }
    };
    Some((bare(first)?, bare(second)?))
}

/// Whether a patch changes files outside the folder at `prefix` (from the repository's root,
/// with a slash at its end), or may: git's own patches name files from the root.
pub fn reaches_outside(patch: &str, prefix: &str) -> bool {
    !prefix.is_empty()
        && marked(patch)
            .filter(|(_, about)| *about)
            .filter_map(|(line, _)| line.strip_prefix("diff --git "))
            .any(|rest| {
                names(rest).is_none_or(|(a, b)| !a.starts_with(prefix) || !b.starts_with(prefix))
            })
}

/// Lines as they are, carriage returns kept (a file with CRLF line ends has them in its
/// diff, and the patch must match it): split at newlines only.
fn lines(patch: &str) -> impl Iterator<Item = &str> {
    patch
        .split_inclusive('\n')
        .map(|line| line.strip_suffix('\n').unwrap_or(line))
}

/// Each line of a patch, and whether it's about a file (from its `diff --git` to its first
/// hunk) rather than a hunk of it: there, `--- a/x` is a line of the file taken out.
fn marked(patch: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut about = true;
    lines(patch).map(move |line| {
        if line.starts_with("diff --git ") {
            about = true;
        } else if line.starts_with("@@") {
            about = false;
        }
        (line, about)
    })
}

/// The names before and after of each file in a diff.
pub fn files(patch: &str) -> Vec<(String, String)> {
    marked(patch)
        .filter(|(_, about)| *about)
        .filter_map(|(line, _)| names(line.strip_prefix("diff --git ")?))
        .collect()
}

/// A diff in one of each file.
pub fn by_file(patch: &[u8]) -> Vec<&[u8]> {
    const START: &[u8] = b"diff --git ";
    let mut starts: Vec<usize> = (0..patch.len())
        .filter(|&at| (at == 0 || patch[at - 1] == b'\n') && patch[at..].starts_with(START))
        .collect();
    starts.push(patch.len());
    starts.windows(2).map(|w| &patch[w[0]..w[1]]).collect()
}

/// The versions a diff is between, as git names them (shortened) in it, with each file's
/// name after it; nothing for a side without the file.
pub fn versions(patch: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let version = |v: &str| (!v.bytes().all(|b| b == b'0')).then(|| v.to_owned());
    let mut at = None;
    let mut found = Vec::new();
    for (line, about) in marked(patch) {
        if !about {
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            at = names(rest).map(|(_, after)| after);
        } else if let Some((old, new)) = line
            .strip_prefix("index ")
            .and_then(|rest| rest.split(' ').next()?.split_once(".."))
            && let Some(name) = at.take()
        {
            found.push((name, version(old), version(new)));
        }
    }
    found
}

/// A patch whose names have no `a/` and `b/` before them (`--no-prefix`, `diff.noprefix`),
/// with them; `None` for any other. Git would take each file's first folder for that, and
/// change a file of the same name elsewhere.
pub fn with_sides(patch: &str) -> Option<String> {
    // What each file was and is called, in a patch without them: the same name twice, or
    // what's said of a rename or a copy.
    let mut found: Vec<(String, String)> = Vec::new();
    let mut lines = marked(patch).filter(|(_, about)| *about).peekable();
    while let Some((line, _)) = lines.next() {
        let Some(rest) = line.strip_prefix("diff --git ") else {
            continue;
        };
        let (mut before, mut after) = (None, None);
        while let Some((line, _)) = lines.next_if(|(l, _)| !l.starts_with("diff --git ")) {
            let named = |starts: [&str; 2]| starts.iter().find_map(|s| line.strip_prefix(s));
            before = before.or(named(["rename from ", "copy from "]));
            after = after.or(named(["rename to ", "copy to "]));
        }
        let half = rest.get(..rest.len() / 2).unwrap_or_default();
        let (before, after) = match (before, after) {
            (Some(before), Some(after)) => (before, after),
            _ => (half, half),
        };
        if rest != format!("{before} {after}") {
            return None;
        }
        found.push((unquoted(before), unquoted(after)));
    }
    let mut found = found.iter();
    let mut names = None;
    let mut out = String::with_capacity(patch.len() + 256);
    for (line, about) in marked(patch) {
        if about && line.starts_with("diff --git ") {
            names = found.next();
        }
        let sided = names.filter(|_| about).and_then(|(before, after)| {
            if line.starts_with("diff --git ") {
                let (before, after) = (quoted("a/", before), quoted("b/", after));
                return Some(format!("diff --git {before} {after}"));
            }
            let (start, side) = match line.get(..4)? {
                "--- " => ("--- ", "a/"),
                "+++ " => ("+++ ", "b/"),
                _ => return None,
            };
            let name = unquoted(line.strip_prefix(start)?.trim_end_matches('\t'));
            (name != "/dev/null").then(|| format!("{start}{}", side_line(side, &name)))
        });
        out.push_str(sided.as_deref().unwrap_or(line));
        out.push('\n');
    }
    names.map(|_| out)
}

/// The files a diff deletes.
pub fn deleted(patch: &str) -> Vec<String> {
    let mut at = None;
    let mut found = Vec::new();
    for (line, about) in marked(patch) {
        if !about {
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            at = names(rest).map(|(before, _)| before);
        } else if line.starts_with("deleted file mode ") {
            found.extend(at.take());
        }
    }
    found
}

/// The name of a `---` or `+++` line (what follows it) without its side, nor the tab git
/// puts after a name with a space; `None` for `/dev/null`.
pub fn side_name(rest: &str) -> Option<String> {
    let name = unquoted(rest.strip_suffix('\t').unwrap_or(rest));
    without_side(&name)
}

/// A name for a `---` or `+++` line, with that tab.
fn side_line(side: &str, path: &str) -> String {
    let name = quoted(side, path);
    if name.contains(' ') && !name.starts_with('"') {
        format!("{name}\t")
    } else {
        name
    }
}

/// A patch to go in backwards, with part of a new file in it as changes to that file: lines
/// not chosen stay in it (as context), so taking the rest out isn't deleting the file, which
/// `git apply --reverse` refuses for a file that isn't left empty.
pub fn reversible(patch: &str) -> String {
    partly(
        patch,
        "new file mode ",
        ("--- /dev/null", "+++ ", "--- ", "a/"),
        ("@@ -0,", "@@ -1,"),
    )
}

/// The same for part of a deleted file, going in forwards.
pub fn in_part(patch: &str) -> String {
    partly(
        patch,
        "deleted file mode ",
        ("+++ /dev/null", "--- ", "+++ ", "b/"),
        (" +0,0 @@", " +1 @@"),
    )
}

/// `patch` with the files that are `whole` made or deleted in it, but keep lines, as changes
/// to them: the `missing` side's name from the line of the `other`, and hunks starting at a
/// line. How many lines they have is for git to count.
fn partly(
    patch: &str,
    whole: &str,
    (missing, other, start, side): (&str, &str, &str, &str),
    (from, to): (&str, &str),
) -> String {
    // Each file's lines, from its `diff --git`.
    let mut files: Vec<Vec<(&str, bool)>> = vec![Vec::new()];
    for (line, about) in marked(patch) {
        if line.starts_with("diff --git ") && !files.last().is_some_and(Vec::is_empty) {
            files.push(Vec::new());
        }
        if let Some(file) = files.last_mut() {
            file.push((line, about));
        }
    }
    let mut out = String::with_capacity(patch.len());
    for file in files {
        let says = |what: &str| file.iter().any(|(l, about)| *about && l.starts_with(what));
        let kept = file.iter().any(|(l, about)| !about && l.starts_with(' '));
        let partly = says(whole) && says(missing) && kept;
        let name = file
            .iter()
            .filter(|(_, about)| *about)
            .find_map(|(l, _)| side_name(l.strip_prefix(other)?))
            .unwrap_or_default();
        for (line, about) in &file {
            if partly && *about {
                if line.starts_with(whole) || line.starts_with("index ") {
                    continue;
                }
                if *line == missing {
                    out.push_str(&format!("{start}{}\n", side_line(side, &name)));
                    continue;
                }
            }
            if partly && line.starts_with("@@ ") {
                out.push_str(&line.replacen(from, to, 1));
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
    }
    out
}

/// Whether a patch has a part with no lines around its changes (`-U0`) where git, which goes
/// by those, would put it somewhere else: at the end of the file.
pub fn is_bare(patch: &str) -> bool {
    let mut lines = marked(patch).peekable();
    while let Some((line, _)) = lines.next() {
        let Some(old) = line.strip_prefix("@@ -") else {
            continue;
        };
        let old = old.split(' ').next().unwrap_or_default();
        let (start, count) = old.split_once(',').unwrap_or((old, "1"));
        let mut around = false;
        // What comes after a mail's patch isn't its lines, which are as many as it says.
        let mut left: usize = count.parse().unwrap_or(0);
        while let Some((line, _)) =
            lines.next_if(|(l, _)| left > 0 && !l.starts_with(['+', '\\']) || l.starts_with('+'))
        {
            around |= line.starts_with(' ') || line.is_empty();
            left = left.saturating_sub(usize::from(!line.starts_with('+')));
        }
        // All of a file, or a new one's lines, need none.
        let whole = start == "0" || start == "1" && count != "0";
        if !around && !whole {
            return true;
        }
    }
    false
}

/// A patch's paths from the repository's root: git, run in a folder below it, reads a
/// patch's paths from the root and leaves out (without a word) what isn't under the folder.
pub fn rooted(patch: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(patch.len() + 256);
    for (line, about) in marked(patch) {
        match from_root(line, prefix).filter(|_| about && !prefix.is_empty()) {
            Some(rooted) => out.push_str(&rooted),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// A line about a file with its names from the root; `None` when it names none.
fn from_root(line: &str, prefix: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("diff --git ") {
        let (before, after) = names(rest)?;
        return Some(format!(
            "diff --git {} {}",
            quoted("a/", &format!("{prefix}{before}")),
            quoted("b/", &format!("{prefix}{after}"))
        ));
    }
    for (start, side) in [("--- ", "a/"), ("+++ ", "b/")] {
        if let Some(rest) = line.strip_prefix(start) {
            let name = side_name(rest)?;
            return Some(format!(
                "{start}{}",
                side_line(side, &format!("{prefix}{name}"))
            ));
        }
    }
    ["rename from ", "rename to ", "copy from ", "copy to "]
        .into_iter()
        .find_map(|start| {
            let name = unquoted(line.strip_prefix(start)?);
            Some(format!("{start}{}", quoted("", &format!("{prefix}{name}"))))
        })
}

/// An untracked file whole, as git would show it new: every line added, byte for byte
/// (carriage returns kept, and a last line without a newline said so, as `git apply` needs
/// them), a binary one by its size.
pub fn new_file(name: &str, bytes: &[u8], executable: bool) -> String {
    let mut out = format!(
        "diff --git {} {}\nnew file mode {}\n",
        quoted("a/", name),
        quoted("b/", name),
        if executable { "100755" } else { "100644" }
    );
    if bytes.contains(&0) {
        out.push_str(&format!("Binary file {name} ({} bytes)\n", bytes.len()));
        return out;
    }
    if bytes.is_empty() {
        return out;
    }
    let body = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let count = match lines.len() {
        1 => String::new(),
        n => format!(",{n}"),
    };
    out.push_str(&format!(
        "--- /dev/null\n+++ {}\n@@ -0,0 +1{count} @@\n",
        side_line("b/", name)
    ));
    for line in lines {
        out.push('+');
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_as_git_writes_them() {
        for (line, before, after) in [
            ("a/x b/x", "x", "x"),
            ("a/a b/c b/a b/c", "a b/c", "a b/c"),
            ("a/old one b/new", "old one", "new"),
            (
                r#""a/say \"hi\".txt" "b/say \"hi\".txt""#,
                "say \"hi\".txt",
                "say \"hi\".txt",
            ),
            (r#"a/plain "b/t\tab""#, "plain", "t\tab"),
            (r#""a/t\\" b/plain"#, "t\\", "plain"),
            (r#""a/\303\250" b/x"#, "\u{e8}", "x"),
        ] {
            assert_eq!(names(line), Some((before.into(), after.into())), "{line}");
        }
        assert_eq!(names("x y"), None);
        assert_eq!(quoted("a/", &unquoted(r#""u\tv""#)), r#""a/u\tv""#);
    }

    #[test]
    fn only_lines_about_a_file_are_changed() {
        // A line taken out that reads "-- a/x", one added "++ b/x", a name with a space.
        let patch = "diff --git a/a b.sql b/a b.sql\nindex 1..2 100644\n--- a/a b.sql\t\n+++ b/a b.sql\t\n@@ -1 +1 @@\n--- a/x\n+++ b/x\n";
        assert_eq!(
            rooted(patch, "s/"),
            "diff --git a/s/a b.sql b/s/a b.sql\nindex 1..2 100644\n--- a/s/a b.sql\t\n+++ b/s/a b.sql\t\n@@ -1 +1 @@\n--- a/x\n+++ b/x\n"
        );
        assert_eq!(rooted(patch, ""), patch);
        let renamed = "diff --git a/o b/\"n\nrename from o\nrename to \"\\\"n\"\n";
        assert!(rooted(renamed, "s/").contains("rename from s/o\nrename to \"s/\\\"n\"\n"));
        // A folder whose own name git quotes.
        assert!(
            rooted("diff --git a/x b/x\n--- a/x\n", "q\"/")
                .starts_with("diff --git \"a/q\\\"/x\" \"b/q\\\"/x\"\n--- \"a/q\\\"/x\"\n")
        );
    }

    /// Where a hunk with nothing around it goes is for git to guess, whatever comes after it.
    #[test]
    fn hunks_with_nothing_around_them_are_told() {
        let patch = |hunk: &str| format!("diff --git a/f b/f\n--- a/f\n+++ b/f\n{hunk}");
        for bare in [
            "@@ -5 +4,0 @@\n-e\n",
            "@@ -5,0 +6 @@\n+x\n",
            "@@ -5 +5 @@\n-e\n+E\n-- \n2.50.1\n\n a line of the next mail\n",
            "@@ -1,2 +1,3 @@\n a\n+x\n b\n@@ -9 +10 @@\n-i\n+I\n",
        ] {
            assert!(is_bare(&patch(bare)), "{bare}");
        }
        for whole in [
            "@@ -4,3 +4,2 @@\n d\n-e\n f\n",
            "@@ -0,0 +1,2 @@\n+a\n+b\n",
            "@@ -1 +1 @@\n-a\n+b\n",
        ] {
            assert!(!is_bare(&patch(whole)), "{whole}");
        }
    }

    #[test]
    fn a_rename_without_sides_is_given_them() {
        let bare =
            "diff --git src/o src/n\nsimilarity index 100%\nrename from src/o\nrename to src/n\n";
        assert_eq!(
            with_sides(bare).unwrap(),
            "diff --git a/src/o b/src/n\nsimilarity index 100%\nrename from src/o\nrename to src/n\n"
        );
    }

    #[test]
    fn a_new_file_s_name_is_quoted_as_git_does() {
        assert_eq!(
            new_file("t\tab", b"x\n", false),
            "diff --git \"a/t\\tab\" \"b/t\\tab\"\nnew file mode 100644\n--- /dev/null\n+++ \"b/t\\tab\"\n@@ -0,0 +1 @@\n+x\n"
        );
        assert!(new_file("a b", b"x\n", false).contains("+++ b/a b\t\n"));
        // Part of one taken back, its name in quotes.
        let part = "diff --git \"a/t\\tab\" \"b/t\\tab\"\nnew file mode 100644\n--- /dev/null\n+++ \"b/t\\tab\"\n@@ -0,1 +1,2 @@\n+one\n two\n";
        assert!(
            reversible(part).contains("\n--- \"a/t\\tab\"\n+++ \"b/t\\tab\"\n@@ -1,1 +1,2 @@\n")
        );
    }
}

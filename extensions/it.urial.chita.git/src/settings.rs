//! What the user's own git settings change in git's words, taken back for what Chita reads:
//! colors, the names' prefixes in a diff, paths from another folder, encodings… The settings
//! that say what to do (how a pull brings commits in, which branches a push sends, how a
//! diff is worked out) stay as the user has them. Pure.

/// What the options of `git diff` (and of what shows diffs) are when no setting changes
/// them. First in the command, so what it asks for itself wins.
const DIFF: &[&str] = &[
    // color.ui, color.diff
    "--no-color",
    // diff.relative: names are from the root unless asked.
    "--no-relative",
    // diff.noprefix, diff.mnemonicPrefix, diff.srcPrefix, diff.dstPrefix
    "--src-prefix=a/",
    "--dst-prefix=b/",
    // diff.submodule
    "--submodule=short",
    // diff.interHunkContext
    "--inter-hunk-context=0",
    // diff.renames, status.renames
    "-M",
];

/// The same, of a list of commits.
const LOG: &[&str] = &[
    // log.showSignature: gpg's words among the commits.
    "--no-show-signature",
    // i18n.logOutputEncoding: Chita reads UTF-8.
    "--encoding=UTF-8",
    // log.showRoot: the first commit's files.
    "--root",
    // log.follow
    "--no-follow",
];

/// `args` (git's, from the subcommand) with what keeps the user's settings out of the
/// answer.
pub fn neutral<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let (decorated, list) = match args {
        ["diff", ..] => (false, false),
        // log.decorate: names as short as `%D` gives them.
        ["log" | "show", rest @ ..] => (
            rest.iter()
                .any(|a| a.starts_with("--format=") && a.contains("%D")),
            true,
        ),
        // Its options are read after the second word.
        ["stash", "list", ..] => (false, true),
        ["blame", rest @ ..] => {
            return [&["blame", "--encoding=UTF-8"][..], rest].concat();
        }
        _ => return args.to_vec(),
    };
    let (what, rest) = args.split_at(if args[0] == "stash" { 2 } else { 1 });
    let mut all = [what, DIFF].concat();
    if list {
        all.extend(LOG);
    }
    if decorated {
        all.push("--decorate=short");
    }
    all.extend(rest);
    all
}

/// Whether the user's settings (`keys`, as git lists them) have another program show
/// differences in git's place (`diff.external`, or one for a kind of file), whose words
/// aren't a diff.
pub fn another_program<'a>(mut keys: impl Iterator<Item = &'a str>) -> bool {
    keys.any(|k| k == "diff.external" || (k.starts_with("diff.") && k.ends_with(".command")))
}

/// `text` without the colors a terminal takes (`color.ui=always`, `color.status`).
pub fn uncolored(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, code)) = rest.split_once("\u{1b}[") {
        out.push_str(before);
        rest = code.split_once('m').map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_command_asks_for_comes_after_and_wins() {
        let args = neutral(&["diff", "--relative", "--no-renames", "--", "a"]);
        assert_eq!(args[0], "diff");
        assert_eq!(
            args[args.len() - 4..],
            ["--relative", "--no-renames", "--", "a"]
        );
        assert!(args.contains(&"--src-prefix=a/"));
        let args = neutral(&["stash", "list", "-z"]);
        assert_eq!(args[..2], ["stash", "list"]);
        assert_eq!(args.last(), Some(&"-z"));
        assert!(neutral(&["log", "--format=%D"]).contains(&"--decorate=short"));
        assert!(!neutral(&["log", "--format=%H"]).contains(&"--decorate=short"));
        assert_eq!(neutral(&["add", "--", "a"]), ["add", "--", "a"]);
        assert!(neutral(&[]).is_empty());
    }

    #[test]
    fn colors_are_taken_out() {
        assert_eq!(uncolored("a \u{1b}[31mred\u{1b}[m b"), "a red b");
        assert_eq!(uncolored("plain"), "plain");
        assert_eq!(uncolored("cut \u{1b}[3"), "cut ");
    }

    #[test]
    fn a_program_that_shows_differences_is_known_by_its_setting() {
        assert!(another_program(["user.name", "diff.external"].into_iter()));
        assert!(another_program(["diff.image.command"].into_iter()));
        assert!(!another_program(
            ["diff.image.textconv", "diff.renames"].into_iter()
        ));
    }
}

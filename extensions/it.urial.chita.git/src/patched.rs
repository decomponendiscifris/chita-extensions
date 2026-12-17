//! What a patch changes, kept while git applies it: git takes all its files away before it
//! writes any, and one it can't write (locked, in a folder that takes no new file) leaves the
//! others nowhere, with what wasn't committed of them.

use crate::said::{self, Trouble};
use crate::{in_chunks, in_the_way, keep, listed_in_chunks, work};

use chita_ext_sdk::ToolOutput;
use std::collections::HashSet;

/// The files a patch names, as they were before it (from the viewed folder). Those that aren't
/// as the index has them are in the copy of what isn't committed ([`work`]).
#[derive(Default)]
pub struct Files {
    /// As the index has them.
    clean: Vec<String>,
    /// Not there.
    new: Vec<String>,
    /// All of them, from the root.
    named: Vec<String>,
}

impl Files {
    /// `names`, from the viewed folder. An error when what isn't committed can't be kept:
    /// nothing is applied.
    pub fn now(mut names: Vec<String>) -> Result<Files, Trouble> {
        names.sort();
        names.dedup();
        let mut files = Files::default();
        if names.is_empty() {
            return Ok(files);
        }
        let prefix = crate::repo::prefix()?;
        files.named = names.iter().map(|n| format!("{prefix}{n}")).collect();
        work::keep_of(&files.named)?;
        let listed = listed_in_chunks(&["ls-files", "-z", "--cached"], &names)?;
        let tracked: HashSet<String> = keep::each(&listed).into_iter().collect();
        let changed = keep::set_of(&["--relative"])?;
        for name in names {
            match (tracked.contains(&name), changed.contains(&name)) {
                (true, false) => files.clean.push(name),
                (false, _) if !in_the_way(std::slice::from_ref(&name))? => files.new.push(name),
                _ => {}
            }
        }
        Ok(files)
    }

    /// `why`, once everything is as it was before the patch failed with `out`, or with where
    /// what couldn't be put back is.
    pub fn back(self, why: Trouble, out: &ToolOutput) -> Trouble {
        let changed = keep::set_of(&["--relative"]).unwrap_or_default();
        let went: Vec<String> = { self.clean.iter() }
            .filter(|n| changed.contains(*n))
            .cloned()
            .collect();
        // One that can't be written stops none of the others.
        let mut whole = in_chunks(&["restore"], &went).is_ok();
        let made: Vec<String> = { self.new.iter() }
            .filter(|n| in_the_way(std::slice::from_ref(*n)).unwrap_or(false))
            .cloned()
            .collect();
        whole &= in_chunks(&["clean", "-f", "-q"], &made).is_ok();
        let left = work::back(&self.named);
        if left.is_empty() {
            return match said::not_applied(&out.stderr).filter(|_| whole) {
                Some(trouble) => trouble,
                None => why,
            };
        }
        left.iter().fold(why, |why, one| why.and(&work::said(one)))
    }

    /// The same where the patch is commits, and what's done of them is gone on with or
    /// aborted: only what's nowhere comes back.
    pub fn missing_back(self) {
        let gone = keep::set_of(&["--relative", "--diff-filter=D"]).unwrap_or_default();
        let gone: Vec<String> = { self.clean.into_iter() }
            .filter(|n| gone.contains(n))
            .collect();
        let _ = in_chunks(&["restore"], &gone);
    }
}

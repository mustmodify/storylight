//! Photos whose files are not in their folder (#1157): moved or deleted outside the app. Nothing about them is deleted; they are only
//! left out of what is shown.
//!
//! The record is made from listings the app takes anyway (the grouping pass, Synchronize), never from a read of its own, and is kept
//! per folder so a count or a search can leave the photos out without listing anything.

use std::collections::HashSet;

use super::*;

fn key(dir: &str) -> String {
    format!("missing:{}", pathkey::canon(pathkey::trim_trailing(dir)))
}

impl Catalog {
    /// Remember which of the photos the catalog holds for `dir` are not among `present`, the names of the folder's files. `present`
    /// must be a whole listing: a partial one would hide photos that are there.
    pub fn note_listing<'a>(&self, dir: &str, present: impl IntoIterator<Item = &'a str>) -> Result<()> {
        let present: HashSet<String> = present.into_iter().map(str::to_lowercase).collect();
        // Stack members too: one may have no photos row.
        let mut held: HashSet<String> = self.images_of(dir)?.into_iter().map(|i| i.filename.to_lowercase()).collect();
        for s in self.stacks_of(dir)? {
            held.extend(s.files.iter().map(|f| f.to_lowercase()));
        }
        let mut gone: Vec<&String> = held.difference(&present).collect();
        gone.sort();
        let value = if gone.is_empty() { None } else { Some(serde_json::to_string(&gone)?) };
        let slot = key(dir);
        if self.meta_get(&slot)? != value {
            match value {
                Some(v) => self.meta_set(&slot, &v)?,
                None => {
                    self.meta_take(&slot)?;
                }
            }
        }
        Ok(())
    }

    /// Forget what was noted for `dir`, so everything it holds is shown: for a folder that cannot be listed.
    pub fn forget_missing(&self, dir: &str) -> Result<()> {
        self.meta_take(&key(dir))?;
        Ok(())
    }

    /// The lowercased names of `dir`'s photos whose files were not there when it was last listed.
    pub fn missing_in(&self, dir: &str) -> HashSet<String> {
        self.meta_get(&key(dir)).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
    }
}

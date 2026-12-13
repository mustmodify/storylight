//! Collection privacy (#707): a collection can be Archived, Sensitive and/or Locked.
//!
//! The flags are the collection's own (`collections.archived`, `.sensitive`, `.lock_hash`) and they INHERIT down the folder tree: locking,
//! archiving or marking `2025/Private` covers every collection under it, so a locked parent never has visible children. A child can add a flag
//! of its own and cannot undo one it inherits; a child of a locked parent unlocks with the PARENT's password (the topmost locked folder owns the
//! lock). Archived and Sensitive exclude each other on one collection; where a folder and something inside it disagree, Sensitive wins (the
//! stricter), so no collection is both.
//!
//! The catalog stores only the hash of a password (`storylight_ingest::password`), never the password. Whether a lock is open right now is
//! not here at all: the unlock window lives in the app's memory, so a restart locks everything again.

use std::collections::HashMap;

use anyhow::{bail, Result};
use rusqlite::params;
use storylight_ingest::pathkey;

use crate::{Catalog, CatalogTx};

/// What a collection's privacy is, own and inherited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionPrivacy {
    /// Archived, by its own flag or an ancestor's (and not Sensitive: Sensitive wins).
    pub archived: bool,
    /// Sensitive, by its own flag or an ancestor's.
    pub sensitive: bool,
    /// Locked, by its own lock or an ancestor's.
    pub locked: bool,
    /// The collection's own flags.
    pub own_archived: bool,
    pub own_sensitive: bool,
    pub own_locked: bool,
    /// The ancestor an inherited flag comes from (the nearest one), `None` when the flag is the collection's own or not set.
    pub archived_from: Option<String>,
    pub sensitive_from: Option<String>,
    /// The folder whose password unlocks this collection: the topmost locked folder at or above it. `None` when it is not locked.
    pub lock_owner: Option<String>,
}

struct Row {
    path: String,
    archived: bool,
    sensitive: bool,
    lock_hash: Option<String>,
}

impl Catalog {
    fn privacy_rows(&self) -> Result<Vec<Row>> {
        rows_from(&self.reader())
    }

    /// The privacy of every collection, by canonical path (own flags and what they inherit).
    pub fn collection_privacy_all(&self) -> Result<HashMap<String, CollectionPrivacy>> {
        Ok(resolve(&self.privacy_rows()?))
    }

    /// One collection's privacy. A path the catalog does not know has none.
    pub fn collection_privacy(&self, path: &str) -> Result<CollectionPrivacy> {
        Ok(self.collection_privacy_all()?.remove(&pathkey::canon(path)).unwrap_or_default())
    }

    /// Set the collection's OWN Archived and Sensitive flags. They exclude each other: both true is refused. A flag the collection inherits
    /// is not touched (clearing the own flag leaves the inherited one). A collection that is Sensitive through a folder above it cannot also
    /// be Archived; one that is Archived through a folder can be made Sensitive (the stricter), and Sensitive then wins.
    pub fn set_collection_privacy(&self, path: &str, archived: bool, sensitive: bool) -> Result<()> {
        let now = self.collection_privacy_all()?;
        check_flags(path, archived, sensitive, now.get(&pathkey::canon(path)))?;
        self.writer().execute(
            "UPDATE collections SET archived=?2, sensitive=?3 WHERE path=?1 COLLATE NOCASE",
            params![pathkey::canon_keep_case(path), archived, sensitive],
        )?;
        Ok(())
    }

    /// Lock the collection with `hash` (from `storylight_ingest::password::hash`), or take its own lock off with `None`. A collection under a
    /// locked folder is already locked by it: giving it a lock of its own is refused.
    pub fn set_collection_lock(&self, path: &str, hash: Option<&str>) -> Result<()> {
        let key = pathkey::canon(path);
        let now = self.collection_privacy_all()?;
        let Some(p) = now.get(&key) else { bail!("no collection at {path}") };
        if hash.is_some() {
            if p.own_locked {
                bail!("{path} is already locked; take its lock off first");
            }
            if let Some(owner) = p.lock_owner.as_deref().filter(|o| pathkey::canon(o) != key) {
                bail!("{path} is already locked by {owner}; unlock it with that folder's password");
            }
        }
        self.writer().execute("UPDATE collections SET lock_hash=?2 WHERE path=?1 COLLATE NOCASE", params![pathkey::canon_keep_case(path), hash])?;
        Ok(())
    }

    /// The collections that own a lock (their own password), by path. Everything at or under one is locked until its window is open; the
    /// pictures' protocols ask this on every request, so it is one small query on a reader and usually returns nothing.
    pub fn locked_roots(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path FROM collections WHERE lock_hash IS NOT NULL AND removed_at IS NULL")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The folder that owns the lock on this collection and the hash its password is checked against, or `None` when it is not locked.
    pub fn collection_lock(&self, path: &str) -> Result<Option<(String, String)>> {
        let key = pathkey::canon(path);
        let rows = self.privacy_rows()?;
        let owner = resolve(&rows).remove(&key).and_then(|p| p.lock_owner);
        Ok(owner.and_then(|o| {
            let ok = pathkey::canon(&o);
            rows.into_iter().find(|r| pathkey::canon(&r.path) == ok).and_then(|r| r.lock_hash.map(|h| (r.path, h)))
        }))
    }
}

fn rows_from(conn: &rusqlite::Connection) -> Result<Vec<Row>> {
    let mut st = conn.prepare("SELECT path, archived, sensitive, lock_hash FROM collections WHERE removed_at IS NULL ORDER BY id")?;
    let rows = st
        .query_map([], |r| Ok(Row { path: r.get(0)?, archived: r.get::<_, i64>(1)? != 0, sensitive: r.get::<_, i64>(2)? != 0, lock_hash: r.get(3)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The rules for a collection's own Archived and Sensitive flags (`now` is its privacy before the change; `None`: no such collection).
fn check_flags(path: &str, archived: bool, sensitive: bool, now: Option<&CollectionPrivacy>) -> Result<()> {
    if archived && sensitive {
        bail!("a collection is Archived or Sensitive, not both");
    }
    let Some(p) = now else { bail!("no collection at {path}") };
    if archived && p.sensitive_from.is_some() {
        bail!("{path} is Sensitive through {}; it cannot also be Archived", p.sensitive_from.as_deref().unwrap_or(""));
    }
    Ok(())
}

impl CatalogTx<'_> {
    /// A collection's own Archived and Sensitive flags within this transaction; `None` when there is no such collection.
    pub fn collection_own_flags(&self, path: &str) -> Result<Option<(bool, bool)>> {
        Ok(resolve(&rows_from(&self.tx)?).remove(&pathkey::canon(path)).map(|p| (p.own_archived, p.own_sensitive)))
    }

    /// [`Catalog::set_collection_privacy`] within a transaction (the Op that makes the flags undoable).
    pub fn set_collection_flags(&self, path: &str, archived: bool, sensitive: bool) -> Result<()> {
        let now = resolve(&rows_from(&self.tx)?);
        check_flags(path, archived, sensitive, now.get(&pathkey::canon(path)))?;
        self.tx.execute(
            "UPDATE collections SET archived=?2, sensitive=?3 WHERE path=?1 COLLATE NOCASE",
            params![pathkey::canon_keep_case(path), archived, sensitive],
        )?;
        Ok(())
    }
}

/// Each collection's own flags and what it inherits from the folders above it.
/// The collections that are folders above `keys[i]`, nearest first, found by walking its parents through `index` (key -> row). It used to test every pair
/// of collections (a million canonical-path comparisons for a thousand collections: #1059 measured half a second of Welcome's start in it).
fn ancestors_of(keys: &[String], index: &HashMap<&str, usize>, i: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = keys[i].as_str();
    while let Some(parent) = pathkey::parent(at) {
        // a drive root is stored with its separator ("e:/"), its parent text has none ("e:")
        for cand in [parent.to_string(), format!("{parent}/")] {
            if let Some(&j) = index.get(cand.as_str()) {
                if j != i && !out.contains(&j) {
                    out.push(j);
                }
            }
        }
        at = parent;
    }
    out
}

fn resolve(rows: &[Row]) -> HashMap<String, CollectionPrivacy> {
    let keys: Vec<String> = rows.iter().map(|r| pathkey::canon(&r.path)).collect();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (j, k) in keys.iter().enumerate() {
        index.entry(k.as_str()).or_insert(j);
    }
    let mut out = HashMap::new();
    for (i, me) in rows.iter().enumerate() {
        // the folders above this one that are collections, nearest first (the longest path first)
        let above = ancestors_of(&keys, &index, i);
        let nearest = |pick: &dyn Fn(&Row) -> bool| above.iter().copied().find(|&j| pick(&rows[j])).map(|j| rows[j].path.clone());
        let sensitive_from = if me.sensitive { None } else { nearest(&|r: &Row| r.sensitive) };
        let sensitive = me.sensitive || sensitive_from.is_some();
        let archived_from = if me.archived || sensitive { None } else { nearest(&|r: &Row| r.archived) };
        let archived = !sensitive && (me.archived || archived_from.is_some());
        // the topmost locked folder at or above: the shortest path
        let owner = above.iter().copied().chain(std::iter::once(i)).filter(|&j| rows[j].lock_hash.is_some()).min_by_key(|&j| keys[j].len()).map(|j| rows[j].path.clone());
        out.insert(
            keys[i].clone(),
            CollectionPrivacy {
                archived,
                sensitive,
                locked: owner.is_some(),
                own_archived: me.archived,
                own_sensitive: me.sensitive,
                own_locked: me.lock_hash.is_some(),
                archived_from,
                sensitive_from,
                lock_owner: owner,
            },
        );
    }
    out
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    fn row(path: &str, archived: bool, sensitive: bool, lock: bool) -> Row {
        Row { path: path.to_string(), archived, sensitive, lock_hash: lock.then(|| "h".to_string()) }
    }

    /// #1059: the ancestors found by walking parents are the ones the all-pairs test found, nearest first, drive roots and siblings with a shared name prefix included.
    #[test]
    fn the_parent_walk_finds_the_same_ancestors_as_testing_every_pair() {
        let rows = vec![
            row("E:/", false, false, false),
            row("E:/Photos", true, false, false),
            row("E:/Photos/Trip", false, true, false),
            row("E:/Photos/Trip/Day2", false, false, true),
            row("E:/Photos/Trip2", false, false, false),
            row("E:/Photos/Trip/Day2/Deep/Er", false, false, false),
            row("D:/Other", false, false, false),
        ];
        let keys: Vec<String> = rows.iter().map(|r| pathkey::canon(&r.path)).collect();
        let mut index: HashMap<&str, usize> = HashMap::new();
        for (j, k) in keys.iter().enumerate() {
            index.entry(k.as_str()).or_insert(j);
        }
        for i in 0..rows.len() {
            let mut want: Vec<usize> = (0..rows.len()).filter(|&j| j != i && pathkey::is_under(&keys[i], &keys[j])).collect();
            want.sort_by_key(|&j| std::cmp::Reverse(keys[j].len()));
            assert_eq!(ancestors_of(&keys, &index, i), want, "{}", rows[i].path);
        }
    }

    /// A thousand collections resolve in well under the half second the all-pairs version took (this bound is generous; it is ten times the new cost).
    #[test]
    fn a_few_thousand_collections_resolve_fast() {
        let rows: Vec<Row> = (0..3000).map(|n| row(&format!("E:/Photography/{}/shoot{n:04}", 2000 + n % 25), false, false, false)).collect();
        let t = std::time::Instant::now();
        let out = resolve(&rows);
        assert_eq!(out.len(), 3000);
        assert!(t.elapsed().as_millis() < 300, "resolved in {} ms", t.elapsed().as_millis());
    }
}

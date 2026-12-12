//! Collection statuses (#922): a coloured, named status a collection can have, one at most.
//!
//! The list is the user's own and SEPARATE from the photo colour labels (#111, #665). It starts as Unprocessed (orange), To post (blue),
//! Done and posted (green) and is edited in Settings > Organize > Collection statuses: rename, recolour (a small fixed palette,
//! [`STATUS_COLORS`]), add, remove, reorder. A collection's status is `collections.status_id`; NULL is no status. Which status a collection
//! has is a change in the library history ([`crate::Op::SetCollectionStatus`]); editing the list is a setting, not a history step. Never in
//! the XMP: it is a property of the collection, not of a photo.
//!
//! A new import starts at the first status ([`NEW_IMPORT_STATUS`], run where an import's collection is registered); a collection that
//! already exists keeps none, nothing is guessed for it. Removing a status moves the collections that had it to another status or to none,
//! in the same transaction.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use storylight_ingest::pathkey;

use crate::{Catalog, CatalogTx};

/// The colours a status can have: a fixed palette, so they stay distinct and readable on the dark UI. The first three are the defaults'.
pub const STATUS_COLORS: [&str; 8] = ["orange", "blue", "green", "red", "yellow", "purple", "teal", "grey"];

/// The longest status name, in characters.
pub const STATUS_NAME_MAX: usize = 40;

/// Give the collection at `?1` the first status. Run right after a collection whose source is `import` was newly registered.
pub const NEW_IMPORT_STATUS: &str = "UPDATE collections SET status_id = (SELECT id FROM collection_statuses ORDER BY position LIMIT 1) WHERE path=?1 COLLATE NOCASE";

/// One status of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CollectionStatus {
    pub id: i64,
    pub name: String,
    pub color: String,
}

/// One status as the settings edit asks for it: `id` is `None` for a new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusEdit {
    pub id: Option<i64>,
    pub name: String,
    pub color: String,
}

fn rows_of(conn: &rusqlite::Connection) -> Result<Vec<CollectionStatus>> {
    let mut st = conn.prepare("SELECT id, name, color FROM collection_statuses ORDER BY position, id")?;
    let rows = st.query_map([], |r| Ok(CollectionStatus { id: r.get(0)?, name: r.get(1)?, color: r.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

impl Catalog {
    /// The statuses, in the user's order.
    pub fn collection_statuses(&self) -> Result<Vec<CollectionStatus>> {
        rows_of(&self.reader())
    }

    /// The status of every collection that has one: canonical path to status id.
    pub fn collection_status_map(&self) -> Result<HashMap<String, i64>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path, status_id FROM collections WHERE status_id IS NOT NULL AND removed_at IS NULL")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|(p, s)| (pathkey::canon(&p), s)).collect())
    }

    /// How many collections have each status (statuses nobody has are absent).
    pub fn collection_status_counts(&self) -> Result<HashMap<i64, usize>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT status_id, count(*) FROM collections WHERE status_id IS NOT NULL AND removed_at IS NULL GROUP BY status_id")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as usize)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().collect())
    }

    /// Replace the list with `edits` (an edit with an `id` keeps that status, renamed, recoloured or moved; one without is new; a status
    /// not named is removed). The collections that had a removed status get `on_removed` (a status of the new list, or `None`: no status).
    /// One transaction. Refused, with the reason, for an empty or over-long name, a control character, a name used twice (whatever the case),
    /// a colour outside the palette, an id that is not a status, or an `on_removed` that is not in the new list.
    pub fn collection_statuses_replace(&self, edits: &[StatusEdit], on_removed: Option<i64>) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let before = rows_of(&tx)?;
        let known: HashSet<i64> = before.iter().map(|s| s.id).collect();
        let mut seen_names: HashSet<String> = HashSet::new();
        let mut seen_ids: HashSet<i64> = HashSet::new();
        let mut cleaned: Vec<(Option<i64>, String, String)> = Vec::new();
        for e in edits {
            let name = e.name.trim().to_string();
            if name.is_empty() {
                bail!("a status needs a name: it is empty");
            }
            if name.chars().count() > STATUS_NAME_MAX {
                bail!("a status name is at most {STATUS_NAME_MAX} characters");
            }
            if name.chars().any(char::is_control) {
                bail!("a status name cannot hold a control character");
            }
            if !seen_names.insert(name.to_lowercase()) {
                bail!("two statuses are called {name}");
            }
            if !STATUS_COLORS.contains(&e.color.as_str()) {
                bail!("{} is not one of the status colours: {}", e.color, STATUS_COLORS.join(", "));
            }
            if let Some(id) = e.id {
                if !known.contains(&id) {
                    bail!("there is no status {id}");
                }
                if !seen_ids.insert(id) {
                    bail!("status {id} is named twice");
                }
            }
            cleaned.push((e.id, name, e.color.clone()));
        }
        if let Some(t) = on_removed {
            if !seen_ids.contains(&t) {
                bail!("removed statuses can only move to a status that stays");
            }
        }
        // names are unique, so free every kept name first: a swap of two names is then not a clash half way
        for id in &seen_ids {
            tx.execute("UPDATE collection_statuses SET name = char(1) || id WHERE id=?1", [id])?;
        }
        for s in before.iter().filter(|s| !seen_ids.contains(&s.id)) {
            tx.execute("UPDATE collections SET status_id=?2 WHERE status_id=?1", params![s.id, on_removed])?;
            tx.execute("DELETE FROM collection_statuses WHERE id=?1", [s.id])?;
        }
        for (position, (id, name, color)) in cleaned.iter().enumerate() {
            match id {
                Some(id) => {
                    tx.execute("UPDATE collection_statuses SET name=?2, color=?3, position=?4 WHERE id=?1", params![id, name, color, position as i64])?;
                }
                None => {
                    tx.execute("INSERT INTO collection_statuses(position, name, color) VALUES(?1,?2,?3)", params![position as i64, name, color])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}

impl CatalogTx<'_> {
    /// A collection's status: `None` when there is no such collection, `Some(None)` when it has no status.
    pub fn collection_status_of(&self, path: &str) -> Result<Option<Option<i64>>> {
        Ok(self
            .tx
            .query_row("SELECT status_id FROM collections WHERE path=?1 COLLATE NOCASE AND removed_at IS NULL", params![pathkey::canon_keep_case(path)], |r| r.get::<_, Option<i64>>(0))
            .optional()?)
    }

    /// Is there a status with this id?
    pub fn status_exists(&self, id: i64) -> Result<bool> {
        Ok(self.tx.query_row("SELECT 1 FROM collection_statuses WHERE id=?1", [id], |_| Ok(())).optional()?.is_some())
    }

    /// Give the collection this status, or none.
    pub fn set_collection_status(&self, path: &str, status: Option<i64>) -> Result<()> {
        self.tx.execute("UPDATE collections SET status_id=?2 WHERE path=?1 COLLATE NOCASE", params![pathkey::canon_keep_case(path), status])?;
        Ok(())
    }
}

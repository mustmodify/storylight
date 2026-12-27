//! Stacks moved with their photos (#1178): what the destination is given, what the source keeps, and what an undo puts back.
//!
//! - A stack whose photos all move goes along whole: its id, name, draft flag and order.
//! - A stack whose shown photos all move while the Filter hides others: the moved ones arrive as that stack; the hidden ones
//!   stay under the same name (one left is a single).
//! - A stack only some of the shown photos were taken from: the moved ones arrive as one unnamed stack; the rest keep it.
//!
//! No column or table is added: a move's history step holds the [`Arrangement`] to put back.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{delete_emptied_stacks, loosen_stack, photo_id_if_any, set_members, stack_position, CatalogTx, StackSnap};

/// A stack and where it sits among its collection's elements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedStack {
    pub snap: StackSnap,
    pub position: Option<i64>,
}

/// Stacks and loose photos to give a collection, for the photos a move brings it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrangement {
    pub stacks: Vec<PlacedStack>,
    /// Photos that had their own place outside any stack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose: Vec<(String, Option<i64>)>,
}

/// One move's work on stacks, read before the photos move.
#[derive(Debug, Default)]
pub(crate) struct MovePlan {
    /// For the destination, after the photos are there.
    pub give: Arrangement,
    /// Source stacks that keep hidden photos while their id goes with the ones that leave: (old id, new id).
    renamed: Vec<(String, String)>,
    /// Source stacks left with one hidden photo: it becomes a single.
    dissolved: Vec<String>,
    /// Moved photos whose stack name goes with them.
    pub named: Vec<String>,
}

fn low(f: &str) -> String {
    f.to_ascii_lowercase()
}

impl CatalogTx<'_> {
    fn stack_row(&self, uuid: &str) -> Result<Option<(i64, i64)>> {
        Ok(self.tx.query_row("SELECT id, collection_id FROM stacks WHERE uuid=?1", [uuid], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// A stack id for the part of stack `uuid` that is split off: the same one each time the same move is made (a redo), and
    /// one no stack has.
    fn split_uuid(&self, uuid: &str, part: &str, dest: &str) -> Result<String> {
        for n in 0u32.. {
            let half = |salt: u8| {
                let mut h = DefaultHasher::new();
                (salt, uuid, part, dest, n).hash(&mut h);
                h.finish()
            };
            let hex = format!("{:016x}{:016x}", half(0), half(1));
            let id = format!("{}-{}-4{}-8{}-{}", &hex[..8], &hex[8..12], &hex[13..16], &hex[17..20], &hex[20..]);
            if self.stack_row(&id)?.is_none() {
                return Ok(id);
            }
        }
        anyhow::bail!("no free stack id")
    }

    /// What moving `files` from collection `from` does to its stacks, with `hidden` the photos the Filter hides, and the
    /// arrangement an undo gives the source back.
    pub(crate) fn plan_move_stacks(&self, from: &str, to: &str, files: &[String], hidden: &[String]) -> Result<(MovePlan, Arrangement)> {
        let coll = self.collection_row(from)?;
        let moving: HashSet<String> = files.iter().map(|f| low(f)).collect();
        let hidden: HashSet<String> = hidden.iter().map(|f| low(f)).collect();
        let (mut plan, mut before) = (MovePlan { named: files.to_vec(), ..Default::default() }, Arrangement::default());
        let mut stacked: HashSet<String> = HashSet::new();
        for uuid in self.stacks_holding(coll, files)? {
            let Some(snap) = self.stack_snap(&uuid)? else { continue };
            let Some((id, _)) = self.stack_row(&uuid)? else { continue };
            before.stacks.push(PlacedStack { position: stack_position(&self.tx, id)?, snap: snap.clone() });
            let (moved, stays): (Vec<String>, Vec<String>) = snap.files.iter().cloned().partition(|f| moving.contains(&low(f)));
            stacked.extend(moved.iter().map(|f| low(f)));
            let whole = stays.iter().all(|f| hidden.contains(&low(f)));
            if whole {
                match stays.len() {
                    0 => {}
                    1 => plan.dissolved.push(uuid.clone()),
                    _ => plan.renamed.push((uuid.clone(), self.split_uuid(&uuid, "left", to)?)),
                }
                plan.give.stacks.push(PlacedStack { snap: StackSnap { files: moved, ..snap }, position: None });
            } else {
                plan.named.retain(|f| !moved.iter().any(|m| low(m) == low(f)));
                if moved.len() > 1 {
                    let part = StackSnap { uuid: self.split_uuid(&uuid, "moved", to)?, name: None, draft: snap.draft, files: moved };
                    plan.give.stacks.push(PlacedStack { snap: part, position: None });
                }
            }
        }
        for f in files.iter().filter(|f| !stacked.contains(&low(f))) {
            let Some(photo) = photo_id_if_any(&self.tx, coll, f)? else { continue };
            let entry: Option<Option<i64>> = self
                .tx
                .query_row("SELECT position FROM entries WHERE child_kind='photo' AND child_id=?1", [photo], |r| r.get(0))
                .optional()?;
            if let Some(position) = entry {
                before.loose.push((f.clone(), position));
            }
        }
        Ok((plan, before))
    }

    /// The source's side of a plan, once the moving photos have left their stacks.
    pub(crate) fn split_left_stacks(&self, plan: &MovePlan) -> Result<()> {
        for (old, new) in &plan.renamed {
            self.tx.execute("UPDATE stacks SET uuid=?2 WHERE uuid=?1", params![old, new])?;
        }
        for uuid in &plan.dissolved {
            if let Some((id, _)) = self.stack_row(uuid)? {
                loosen_stack(&self.tx, id)?;
                self.tx.execute("DELETE FROM stacks WHERE id=?1", [id])?;
            }
        }
        Ok(())
    }

    /// Give the collection at `path` these stacks and places.
    pub(crate) fn arrange(&self, path: &str, give: &Arrangement) -> Result<()> {
        let coll = self.collection_row(path)?;
        for p in &give.stacks {
            let s = &p.snap;
            let id = match self.stack_row(&s.uuid)? {
                Some((id, c)) if c == coll => {
                    self.tx.execute("UPDATE stacks SET name=?2, draft=?3 WHERE id=?1", params![id, s.name, s.draft as i64])?;
                    id
                }
                other => {
                    // The id is taken in another collection: that stack is given a new one.
                    if other.is_some() {
                        let new = self.split_uuid(&s.uuid, "elsewhere", path)?;
                        self.tx.execute("UPDATE stacks SET uuid=?2 WHERE uuid=?1", params![s.uuid, new])?;
                    }
                    self.tx.execute(
                        "INSERT INTO stacks(collection_id, uuid, name, draft) VALUES(?1, ?2, ?3, ?4)",
                        params![coll, s.uuid, s.name, s.draft as i64],
                    )?;
                    self.tx.last_insert_rowid()
                }
            };
            set_members(&self.tx, id, &s.files)?;
            self.tx.execute("UPDATE entries SET position=?2 WHERE child_kind='stack' AND child_id=?1", params![id, p.position])?;
        }
        for (f, position) in &give.loose {
            let Some(photo) = photo_id_if_any(&self.tx, coll, f)? else { continue };
            self.tx.execute(
                "INSERT INTO entries(parent_kind, parent_id, child_kind, child_id, position) VALUES('collection', ?1, 'photo', ?2, ?3)
                 ON CONFLICT(child_kind, child_id) DO UPDATE SET parent_kind='collection', parent_id=excluded.parent_id, position=excluded.position",
                params![coll, photo, position],
            )?;
        }
        delete_emptied_stacks(&self.tx, coll, None)
    }
}

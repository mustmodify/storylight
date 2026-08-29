//! `pile/update` — the one pile-membership edit: merge, carve, drag between
//! piles, drag out to a new pile, dissolve, and "keep" (a draft promoted by
//! naming). Exclusive membership (`CatalogTx::update_pile`) means all of those
//! are one call.
//!
//! Request payload: `{ "path": <collection>, "uuid"?: <pile>, "images"?:
//! [filenames], "actor"?: "user" }` — `uuid` null creates a pile, `images` null
//! deletes it. The reply carries the collection's new pile state, so the sender
//! can render it directly. Every pile edit, including an undo or redo of one,
//! publishes [`CHANGED`] so any screen showing that collection reloads it.
//!
//! For undo, the receiver snapshots every pile the edit can touch — the target
//! plus every pile holding one of the frames — before and after. Undo puts the
//! "before" set back (same uuids, so a dissolved pile comes back as itself);
//! redo puts the "after" set back. Edits by the clustering algorithm are not
//! recorded (JW: auto piles are not undoable).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, CatalogTx, NewHistory, PileSnap};

use super::{flag, history};

pub const TOPIC: &str = "pile/update";
/// The fact: `{ "path": <collection>, "by": <message id>, "cause": "update" |
/// "undo" | "redo" }`.
pub const CHANGED: &str = "pile/changed";
/// The `last_change` field piles are checked under; the "path" is `pile:<uuid>`.
pub const FIELD: &str = "pile";

pub fn key(uuid: &str) -> String {
    format!("pile:{uuid}")
}

/// What the history stores for one pile edit.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PileEdit {
    /// The collection, canonical keep-case (as the catalog registers it).
    pub collection: String,
    /// Every touched pile as it was (absent uuid = it did not exist).
    pub before: Vec<PileSnap>,
    /// Every touched pile as the edit left it.
    pub after: Vec<PileSnap>,
    /// Per touched uuid, the message that had last changed it before this one.
    pub prev_msg: BTreeMap<String, Option<String>>,
    /// Photos the edit took in that grouping hadn't handled yet (no entry).
    /// Undo returns them to that state, so the next scan groups them.
    #[serde(default)]
    pub ungrouped: Vec<String>,
}

impl PileEdit {
    pub fn uuids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.before.iter().chain(&self.after).map(|p| p.uuid.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// `read_piles` lives in the shell (it decorates piles with stored names), so
/// the receiver is handed it rather than depending on `library_cmds`.
pub fn handle(
    cat: &Catalog,
    msg: &Message,
    read_piles: &dyn Fn(&Catalog, &str) -> Result<Value, String>,
) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let uuid = msg.payload.get("uuid").and_then(Value::as_str);
    let images: Option<Vec<String>> = match msg.payload.get("images") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|_| "images must be a list of filenames")?),
    };
    let actor = flag::actor_of(&msg.payload);
    let new_uuid = update(cat, &msg.id, path, uuid, images.as_deref(), actor).map_err(|e| e.to_string())?;
    publish_changed(path, &msg.id, "update");
    Ok(json!({ "uuid": new_uuid, "groupings": read_piles(cat, path)? }))
}

/// `pile/reset` — "Reset to drafts": forget every kept pile in a collection and
/// re-cluster from scratch. Payload `{ "path", "params"?, "actor"? }`.
pub const RESET: &str = "pile/reset";

/// Reset is the one pile action that throws away the user's own curation, so
/// it is recorded like any pile edit — the whole collection's piles before and
/// after — and one Ctrl+Z brings every kept pile back with its own uuid. It
/// runs the full re-cluster on this receiver's thread; only its inbox waits.
pub fn handle_reset(
    cat: &Catalog,
    msg: &Message,
    scan: &dyn Fn(&Catalog, &str, Option<&Value>) -> Result<Value, String>,
) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let actor = flag::actor_of(&msg.payload);
    let collection = pathkey::canon_keep_case(path);
    let all = |tx: &CatalogTx| -> anyhow::Result<Vec<PileSnap>> {
        let coll = tx.collection_row(&collection)?;
        snaps(tx, &tx.pile_uuids(coll)?)
    };
    let before = cat.transaction(|tx| all(tx)).map_err(|e| e.to_string())?;
    cat.reset_collection_structure(path, super::name::SCOPE).map_err(|e| e.to_string())?;
    let groupings = scan(cat, path, msg.payload.get("params"))?;
    cat.transaction(|tx| {
        let after = all(tx)?;
        if before == after {
            return Ok(());
        }
        let mut prev_msg = BTreeMap::new();
        for p in before.iter().chain(&after) {
            prev_msg.insert(p.uuid.clone(), tx.last_change(&key(&p.uuid), FIELD)?);
            tx.set_last_change(&key(&p.uuid), FIELD, &msg.id)?;
        }
        let kept = before.iter().filter(|p| !p.draft).count();
        let edit = PileEdit { collection: collection.clone(), before, after, prev_msg, ungrouped: Vec::new() };
        tx.history_push(&NewHistory {
            scope: history::LIBRARY.into(),
            msg_id: msg.id.clone(),
            // Undone exactly like a pile edit: put the "before" piles back.
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label: format!("Reset to drafts ({kept} kept pile{})", if kept == 1 { "" } else { "s" }),
            changes: serde_json::to_string(&edit)?,
        })?;
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    publish_changed(path, &msg.id, "update");
    Ok(json!({ "groupings": groupings }))
}

pub fn publish_changed(path: &str, by: &str, cause: &str) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "by": by, "cause": cause }));
}

/// Apply one membership edit and, unless the algorithm made it or it changed
/// nothing, record it in the library history. Returns the pile's uuid (`None`
/// when it deleted one).
pub fn update(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    uuid: Option<&str>,
    images: Option<&[String]>,
    actor: Actor,
) -> anyhow::Result<Option<String>> {
    let collection = pathkey::canon_keep_case(path);
    cat.transaction(|tx| {
        let coll = tx.collection_row(&collection)?;
        let mut touched: Vec<String> = uuid.map(|u| vec![u.to_string()]).unwrap_or_default();
        for u in tx.piles_holding(coll, images.unwrap_or(&[]))? {
            if !touched.contains(&u) {
                touched.push(u);
            }
        }
        let before = snaps(tx, &touched)?;
        let ungrouped = tx.without_entry(coll, images.unwrap_or(&[]))?;
        let result = tx.update_pile(uuid, images, actor, Some(&collection))?;
        if let Some(u) = &result {
            if !touched.contains(u) {
                touched.push(u.clone());
            }
        }
        let after = snaps(tx, &touched)?;
        if actor == Actor::Algorithm || before == after {
            return Ok(result);
        }
        let mut prev_msg = BTreeMap::new();
        for u in &touched {
            prev_msg.insert(u.clone(), tx.last_change(&key(u), FIELD)?);
            tx.set_last_change(&key(u), FIELD, msg_id)?;
        }
        let edit = PileEdit { collection: collection.clone(), before, after, prev_msg, ungrouped };
        tx.history_push(&NewHistory {
            scope: history::LIBRARY.into(),
            msg_id: msg_id.into(),
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label: label(&edit, uuid, images),
            changes: serde_json::to_string(&edit)?,
        })?;
        Ok(result)
    })
}

/// The current state of each uuid that still exists, sorted by uuid so two
/// snapshots of the same piles compare equal.
pub fn snaps(tx: &CatalogTx, uuids: &[String]) -> anyhow::Result<Vec<PileSnap>> {
    let mut out = Vec::new();
    for u in uuids {
        if let Some(s) = tx.pile_snap(u)? {
            out.push(s);
        }
    }
    out.sort_by(|a, b| a.uuid.cmp(&b.uuid));
    Ok(out)
}

/// "Merge 3 piles", "New pile of 4 frames", "Dissolve pile", "Keep pile",
/// "Move 2 frames". A pile's name is added when it has one.
fn label(edit: &PileEdit, uuid: Option<&str>, images: Option<&[String]>) -> String {
    let frames = |n: usize| if n == 1 { "1 frame".to_string() } else { format!("{n} frames") };
    let named = |u: &str| {
        edit.before
            .iter()
            .chain(&edit.after)
            .find(|p| p.uuid == u)
            .and_then(|p| p.name.clone())
            .map(|n| format!(" \"{n}\""))
            .unwrap_or_default()
    };
    let gone = edit.before.iter().filter(|b| !edit.after.iter().any(|a| a.uuid == b.uuid)).count();
    match (uuid, images) {
        (Some(u), None) => format!("Dissolve pile{}", named(u)),
        (None, Some(f)) => format!("New pile of {}", frames(f.len())),
        (Some(u), Some(f)) => {
            let was = edit.before.iter().find(|p| p.uuid == u);
            if gone > 0 {
                format!("Merge {} piles{}", gone + 1, named(u))
            } else if was.map_or(false, |p| p.files == f) {
                format!("Keep pile{}", named(u))
            } else {
                let moved = f.iter().filter(|x| !was.map_or(false, |p| p.files.contains(x))).count();
                format!("Move {} into pile{}", frames(moved.max(1)), named(u))
            }
        }
        (None, None) => "Edit piles".into(),
    }
}

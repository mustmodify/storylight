//! `pile.set` — the one pile-membership edit: merge, carve, drag between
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

use serde_json::{json, Value};
use storylight_bus::{Bus, Message};
use storylight_catalog::{ops, pathkey, Actor, Catalog, CatalogTx, Op, PileKinds, PileSnap};

use super::{flag, history};

pub const TOPIC: &str = "pile.set";
/// The facts, one per kind of change to a collection's piles, each
/// `{ "path": <collection>, "by": <message id>, "cause": "update" | "undo" |
/// "redo" | "order", "uuids": [..] }`.
pub const ADDED: &str = "pile.added";
pub const CHANGED: &str = "pile.changed";
pub const REMOVED: &str = "pile.removed";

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
    storylight_bus::timing::size(images.as_ref().map_or(0, |i| i.len()) as u64);
    let (new_uuid, kinds) =
        update_with_kinds(cat, &msg.id, path, uuid, images.as_deref(), actor).map_err(|e| e.to_string())?;
    publish(path, &msg.id, "update", &kinds);
    Ok(json!({ "uuid": new_uuid, "groupings": read_piles(cat, path)? }))
}

/// `pile.reset` — "Reset to drafts": forget every kept pile in a collection and
/// re-cluster from scratch. Payload `{ "path", "params"?, "actor"? }`.
pub const RESET: &str = "pile.reset";

/// Reset is the one pile action that throws away the user's own curation, so
/// it is recorded like any pile edit — the whole collection's piles before and
/// after — and one Ctrl+Z brings every kept pile back with its own uuid.
///
/// The re-cluster takes seconds, and every command shares one lane (see
/// `commands::init_on`), so the scan must not run on it. Reset is three steps:
/// two quick ones on the lane, one slow one off it. [`RESET_BEGIN`] (on the
/// lane) snapshots the piles and forgets the kept ones; the scan runs here, on
/// this receiver's own thread, while flags, renames and undo are served as usual;
/// [`RESET_FINISH`] (on the lane) snapshots again and records the history
/// entry. The "before" snapshot is taken in the first step, so what the reset
/// removed is exactly what undo restores.
pub const RESET_BEGIN: &str = "pile.reset.begin";
pub const RESET_FINISH: &str = "pile.reset.finish";

/// How long this receiver waits for its turn on the lane: the steps are quick,
/// but a long command may be ahead of them.
const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

pub fn handle_reset(
    bus: &Bus,
    cat: &Catalog,
    msg: &Message,
    scan: &dyn Fn(&Catalog, &str, Option<&Value>) -> Result<Value, String>,
) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let actor = flag::actor_of(&msg.payload);
    let begun = bus.call(Message::backend(RESET_BEGIN, json!({ "path": path })), LANE_TURN)?;
    let scanned = scan(cat, path, msg.payload.get("params"));
    // Recorded even if the scan failed: the kept piles are gone either way, and
    // the entry is what lets undo bring them back.
    bus.call(
        Message::backend(RESET_FINISH, json!({ "path": path, "before": begun["before"], "by": msg.id, "actor": actor })),
        LANE_TURN,
    )?;
    Ok(json!({ "groupings": scanned? }))
}

fn all_piles(tx: &CatalogTx, collection: &str) -> anyhow::Result<Vec<PileSnap>> {
    let coll = tx.collection_row(collection)?;
    snaps(tx, &tx.pile_uuids(coll)?)
}

/// Reset, first step (on the lane): the piles as they are, then forget the kept ones.
pub fn reset_begin(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let collection = pathkey::canon_keep_case(path);
    let before = cat.transaction(|tx| all_piles(tx, &collection)).map_err(|e| e.to_string())?;
    cat.reset_collection_structure(path, super::name::SCOPE).map_err(|e| e.to_string())?;
    Ok(json!({ "before": before }))
}

/// Reset, last step (on the lane): record what the reset did, as one history
/// entry under the original request's id, and say so.
pub fn reset_finish(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let by = msg.payload.get("by").and_then(Value::as_str).ok_or("by (the reset's request id) is required")?;
    let before: Vec<PileSnap> =
        serde_json::from_value(msg.payload.get("before").cloned().unwrap_or(Value::Null)).map_err(|e| format!("before: {e}"))?;
    let actor = flag::actor_of(&msg.payload);
    let collection = pathkey::canon_keep_case(path);
    let kinds = cat
        .transaction(|tx| {
            let after = all_piles(tx, &collection)?;
            if before == after {
                return Ok(PileKinds::default());
            }
            let kinds = kinds_of(&before, &after);
            let kept = before.iter().filter(|p| !p.draft).count();
            let (forward, inverse) = ops_of(&collection, &before, &after, Vec::new());
            history::record(
                tx,
                &history::Entry {
                    scope: history::LIBRARY,
                    msg_id: by,
                    // Undone exactly like a pile edit: put the "before" piles back.
                    topic: TOPIC,
                    actor,
                    label: format!("Reset to drafts ({kept} kept pile{})", if kept == 1 { "" } else { "s" }),
                },
                &forward,
                &inverse,
            )?;
            Ok(kinds)
        })
        .map_err(|e| e.to_string())?;
    publish(path, by, "update", &kinds);
    Ok(Value::Null)
}

/// The facts for a change to a collection's piles, one per kind that happened:
/// `pile.added`, `pile.removed` and `pile.changed`, each
/// `{ path, by, cause, uuids }`. A change that names no pile (a rename, a
/// reorder) is a `pile.changed` with no uuids, so a screen always hears one.
pub fn publish(path: &str, by: &str, cause: &str, kinds: &PileKinds) {
    let say = |topic: &str, uuids: &[String]| {
        crate::bus_bridge::publish(topic, json!({ "path": path, "by": by, "cause": cause, "uuids": uuids }));
    };
    if !kinds.added.is_empty() {
        say(ADDED, &kinds.added);
    }
    if !kinds.removed.is_empty() {
        say(REMOVED, &kinds.removed);
    }
    if !kinds.changed.is_empty() || (kinds.added.is_empty() && kinds.removed.is_empty()) {
        say(CHANGED, &kinds.changed);
    }
}

/// Which piles a change took from `before` to `after` added, changed or removed.
pub fn kinds_of(before: &[PileSnap], after: &[PileSnap]) -> PileKinds {
    let mut k = PileKinds::default();
    for a in after {
        match before.iter().find(|b| b.uuid == a.uuid) {
            None => k.added.push(a.uuid.clone()),
            Some(b) if b != a => k.changed.push(a.uuid.clone()),
            Some(_) => {}
        }
    }
    k.removed = before.iter().filter(|b| !after.iter().any(|a| a.uuid == b.uuid)).map(|b| b.uuid.clone()).collect();
    k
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
    update_with_kinds(cat, msg_id, path, uuid, images, actor).map(|(u, _)| u)
}

/// [`update`], and which piles the edit added, changed and removed.
pub fn update_with_kinds(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    uuid: Option<&str>,
    images: Option<&[String]>,
    actor: Actor,
) -> anyhow::Result<(Option<String>, PileKinds)> {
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
        let kinds = kinds_of(&before, &after);
        if actor == Actor::Algorithm || before == after {
            return Ok((result, kinds));
        }
        let label = label(&before, &after, uuid, images);
        let (forward, inverse) = ops_of(&collection, &before, &after, ungrouped);
        history::record(
            tx,
            &history::Entry { scope: history::LIBRARY, msg_id, topic: TOPIC, actor, label },
            &forward,
            &inverse,
        )?;
        Ok((result, kinds))
    })
}

pub use ops::snaps;

/// The Ops for a pile edit that took `before` to `after`. The forward Op puts
/// the piles as the edit left them and removes the ones it dissolved; the
/// inverse puts `before` back, removes the ones it created, and returns the
/// photos grouping had not handled yet (`ungrouped`) to that state, so the
/// next scan groups them.
pub(super) fn ops_of(collection: &str, before: &[PileSnap], after: &[PileSnap], ungrouped: Vec<String>) -> (Op, Op) {
    let missing = |from: &[PileSnap], other: &[PileSnap]| -> Vec<String> {
        from.iter().filter(|p| !other.iter().any(|o| o.uuid == p.uuid)).map(|p| p.uuid.clone()).collect()
    };
    let forward = Op::SetPiles {
        collection: collection.to_string(),
        piles: after.to_vec(),
        remove: missing(before, after),
        ungroup: Vec::new(),
    };
    let inverse = Op::SetPiles {
        collection: collection.to_string(),
        piles: before.to_vec(),
        remove: missing(after, before),
        ungroup: ungrouped,
    };
    (forward, inverse)
}

/// "Merge 3 piles", "New pile of 4 frames", "Dissolve pile", "Keep pile",
/// "Move 2 frames". A pile's name is added when it has one.
fn label(before: &[PileSnap], after: &[PileSnap], uuid: Option<&str>, images: Option<&[String]>) -> String {
    let frames = |n: usize| if n == 1 { "1 frame".to_string() } else { format!("{n} frames") };
    let named = |u: &str| {
        before
            .iter()
            .chain(after)
            .find(|p| p.uuid == u)
            .and_then(|p| p.name.clone())
            .map(|n| format!(" \"{n}\""))
            .unwrap_or_default()
    };
    let gone = before.iter().filter(|b| !after.iter().any(|a| a.uuid == b.uuid)).count();
    match (uuid, images) {
        (Some(u), None) => format!("Dissolve pile{}", named(u)),
        (None, Some(f)) => format!("New pile of {}", frames(f.len())),
        (Some(u), Some(f)) => {
            let was = before.iter().find(|p| p.uuid == u);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(tag: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-pile-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap().0
    }

    const COLL: &str = "e:/photography/shoot";

    fn files(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// An edit says which piles it added, changed and removed, so a screen
    /// showing a pile can tell a new stack from a dissolved one.
    #[test]
    fn an_edit_reports_which_piles_it_added_changed_and_removed() {
        let c = cat("kinds");
        c.collection_add(COLL, "Shoot", "import").unwrap();
        c.replace_draft_piles(
            COLL,
            &[
                storylight_catalog::NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3"]) },
                storylight_catalog::NewDraftPile { name: None, files: files(&["c.cr3", "d.cr3"]) },
            ],
        )
        .unwrap();
        let piles = c.piles_of(COLL).unwrap();
        let (x, y) = (piles[0].uuid.clone(), piles[1].uuid.clone());

        // A new stack from one frame of each: it is added, both sources shrink.
        let (new, k) = update_with_kinds(&c, "m1", COLL, None, Some(&files(&["a.cr3", "c.cr3"])), Actor::User).unwrap();
        let new = new.unwrap();
        assert_eq!(k.added, vec![new.clone()]);
        let mut changed = k.changed.clone();
        changed.sort();
        let mut want = vec![x.clone(), y.clone()];
        want.sort();
        assert_eq!(changed, want, "the piles the frames came from changed");
        assert!(k.removed.is_empty());

        // Dissolving removes it.
        let (_, k) = update_with_kinds(&c, "m2", COLL, Some(&new), None, Actor::User).unwrap();
        assert_eq!(k.removed, vec![new]);
        assert!(k.added.is_empty());

        // Folding y's frames into x removes y (emptied) and changes x.
        let (_, k) = update_with_kinds(&c, "m3", COLL, Some(&x), Some(&files(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"])), Actor::User).unwrap();
        assert_eq!(k.changed, vec![x]);
        assert_eq!(k.removed, vec![y]);
    }
}

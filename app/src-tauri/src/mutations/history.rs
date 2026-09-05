//! `history/undo` and `history/redo` — step a history scope back or forward.
//!
//! JW's decisions (2026-08-23): one history for the library and one per image
//! (Develop; not moved here yet); kept across restarts; Ctrl+Z undoes the last
//! entry whoever made it; no history panel yet, but reachable over MCP.
//!
//! The conflict check is JW's: each photo remembers the id of the last message
//! that changed it (`last_change`), and an entry only applies if every photo it
//! touches still names the entry's message. If something else changed one of
//! them since, the entry can never apply again, so it is dropped and reported
//! rather than overwriting the newer change.
//!
//! Request payload: `{ "scope"?: "library", "actor"?: "user" | "assistant" }`.
//! Reply: `{ "status": "applied" | "nothing" | "conflict", "label", … }`.

use anyhow::bail;
use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Catalog, SeqId};

use super::flag::{self, Change, Recorded};
use super::cover::{self, CoverEdit};
use super::develop::{self, DevelopStep};
use super::name::{self, Rename};
use super::order;
use super::pile::{self, PileEdit};

pub const UNDO: &str = "history/undo";
pub const REDO: &str = "history/redo";
/// The library's history scope: flags and pile edits.
pub const LIBRARY: &str = "library";

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing to undo (or redo) in this scope.
    Nothing,
    /// Stepped.
    Applied { label: String, effect: Effect },
    /// These photos (or piles) changed since the entry was recorded; the entry
    /// was dropped.
    Conflict { label: String, paths: Vec<String> },
}

/// What a step changed, so the right fact is published.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Flags, before → after as of this step.
    Flags(Vec<Change>),
    /// The piles of this collection.
    Piles { collection: String },
    /// This collection's pinned cover, now `cover`.
    Cover { collection: String, cover: Option<String> },
    /// This photo's whole develop edit, now `edit`.
    Develop { path: String, edit: serde_json::Map<String, Value> },
}

/// The scope a request names: `{ "image": <photo path> }` for that photo's
/// Develop history, else `{ "scope": … }`, defaulting to the library.
fn scope_of(payload: &Value) -> String {
    if let Some(p) = payload.get("image").and_then(Value::as_str) {
        return develop::scope(p);
    }
    payload.get("scope").and_then(Value::as_str).unwrap_or(LIBRARY).to_string()
}

pub fn handle(cat: &Catalog, msg: &Message, redo: bool) -> Result<Value, String> {
    let scope = scope_of(&msg.payload);
    let scope = scope.as_str();
    let actor = flag::actor_of(&msg.payload);
    let cause = if redo { "redo" } else { "undo" };
    match step(cat, scope, redo, actor).map_err(|e| e.to_string())? {
        Outcome::Nothing => Ok(json!({ "status": "nothing", "scope": scope })),
        Outcome::Applied { label, effect: Effect::Flags(changes) } => {
            flag::publish_changed(&changes, &msg.id, actor);
            Ok(json!({ "status": "applied", "scope": scope, "label": label, "redo": redo, "changes": changes }))
        }
        Outcome::Applied { label, effect: Effect::Piles { collection } } => {
            pile::publish_changed(&collection, &msg.id, cause);
            Ok(json!({ "status": "applied", "scope": scope, "label": label, "redo": redo, "collection": collection }))
        }
        Outcome::Applied { label, effect: Effect::Develop { path, edit } } => {
            develop::publish_changed(&path, &edit);
            Ok(json!({ "status": "applied", "scope": scope, "label": label, "redo": redo, "path": path, "edit": edit }))
        }
        Outcome::Applied { label, effect: Effect::Cover { collection, cover } } => {
            cover::publish_changed(&collection, cover.as_deref());
            Ok(json!({ "status": "applied", "scope": scope, "label": label, "redo": redo, "collection": collection }))
        }
        Outcome::Conflict { label, paths } => Ok(json!({
            "status": "conflict", "scope": scope, "label": label, "paths": paths,
            "why": "these were changed since, so undoing would overwrite the newer change; the step was dropped"
        })),
    }
}

/// Undo (or redo) the next entry in `scope`. Photos go back to naming the
/// message whose state they now show — the one below on undo, the entry's own
/// on redo — so a stack of changes to one photo unwinds step by step.
pub fn step(cat: &Catalog, scope: &str, redo: bool, actor: Actor) -> anyhow::Result<Outcome> {
    cat.transaction(|tx| {
        let entry = if redo { tx.history_redo_next(scope)? } else { tx.history_undo_next(scope)? };
        let Some(e) = entry else { return Ok(Outcome::Nothing) };
        match e.topic.as_str() {
            flag::TOPIC => {
                let recorded: Vec<Recorded> = serde_json::from_str(&e.changes)?;
                // JW's check. Undo: each photo must still name this entry's
                // message. Redo: each must still name the message from before it.
                let mut stale = Vec::new();
                for r in &recorded {
                    let now = tx.last_change(&r.change.path, flag::FIELD)?;
                    let expect = if redo { r.prev_msg.as_deref() } else { Some(e.msg_id.as_str()) };
                    // A photo that is no longer there (moved, removed) cannot be
                    // flagged: writing would create a row for a file that does not exist.
                    if now.as_deref() != expect || !tx.photo_exists(&r.change.path)? {
                        stale.push(r.change.path.clone());
                    }
                }
                if !stale.is_empty() {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: stale });
                }
                let seq = SeqId::next();
                let mut applied = Vec::with_capacity(recorded.len());
                for r in &recorded {
                    let c = &r.change;
                    let (from, to) = if redo { (c.before, c.after) } else { (c.after, c.before) };
                    tx.set_flag(&c.path, to, actor, seq)?;
                    // The photo now names whichever message's state it shows.
                    match (redo, &r.prev_msg) {
                        (true, _) => tx.set_last_change(&c.path, flag::FIELD, &e.msg_id)?,
                        (false, Some(prev)) => tx.set_last_change(&c.path, flag::FIELD, prev)?,
                        (false, None) => tx.clear_last_change(&c.path, flag::FIELD)?,
                    }
                    applied.push(Change { path: c.path.clone(), before: from, after: to });
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied { label: e.label, effect: Effect::Flags(applied) })
            }
            pile::TOPIC => {
                let edit: PileEdit = serde_json::from_str(&e.changes)?;
                let uuids = edit.uuids();
                // JW's message-id check, per pile...
                let mut stale = Vec::new();
                for u in &uuids {
                    let now = tx.last_change(&pile::key(u), pile::FIELD)?;
                    let expect = if redo {
                        edit.prev_msg.get(u).cloned().flatten()
                    } else {
                        Some(e.msg_id.clone())
                    };
                    if now != expect {
                        stale.push(u.clone());
                    }
                }
                // ...and a state check, because re-clustering and "Reset to
                // drafts" rewrite piles without going through this history: the
                // piles must still look exactly as this step expects to find them.
                let (expect, target) = if redo { (&edit.before, &edit.after) } else { (&edit.after, &edit.before) };
                if pile::snaps(tx, &uuids)? != *expect {
                    for u in &uuids {
                        if !stale.contains(u) {
                            stale.push(u.clone());
                        }
                    }
                }
                if !stale.is_empty() {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict {
                        label: e.label,
                        paths: stale.iter().map(|u| pile::key(u)).collect(),
                    });
                }
                let coll = tx.collection_row(&edit.collection)?;
                // A member that is no longer in the collection (moved out) cannot
                // be put back: that would create a row for a file that is gone.
                let gone = tx.members_missing(coll, target.iter().flat_map(|p| p.files.iter()))?;
                if !gone.is_empty() {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: gone });
                }
                let remove: Vec<String> =
                    expect.iter().filter(|p| !target.iter().any(|t| t.uuid == p.uuid)).map(|p| p.uuid.clone()).collect();
                tx.restore_piles(coll, target, &remove)?;
                if !redo {
                    tx.clear_entries(coll, &edit.ungrouped)?;
                }
                for u in &uuids {
                    match (redo, edit.prev_msg.get(u).cloned().flatten()) {
                        (true, _) => tx.set_last_change(&pile::key(u), pile::FIELD, &e.msg_id)?,
                        (false, Some(prev)) => tx.set_last_change(&pile::key(u), pile::FIELD, &prev)?,
                        (false, None) => tx.clear_last_change(&pile::key(u), pile::FIELD)?,
                    }
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied { label: e.label, effect: Effect::Piles { collection: edit.collection } })
            }
            order::TOPIC => {
                let edit: order::OrderEdit = serde_json::from_str(&e.changes)?;
                let key = order::key(&edit.collection);
                let coll = tx.collection_row(&edit.collection)?;
                // JW's message-id check, and a state check: the positions must
                // still be exactly what this step left (a regroup or a later
                // pile edit changes them without this history).
                let now = tx.last_change(&key, order::FIELD)?;
                let expect_msg = if redo { edit.prev_msg.clone() } else { Some(e.msg_id.clone()) };
                let (expect, target) = if redo { (&edit.before, &edit.after) } else { (&edit.after, &edit.before) };
                if now != expect_msg || tx.positions(coll)? != *expect {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: vec![key] });
                }
                tx.set_positions(coll, target)?;
                match (redo, edit.prev_msg) {
                    (true, _) => tx.set_last_change(&key, order::FIELD, &e.msg_id)?,
                    (false, Some(prev)) => tx.set_last_change(&key, order::FIELD, &prev)?,
                    (false, None) => tx.clear_last_change(&key, order::FIELD)?,
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied { label: e.label, effect: Effect::Piles { collection: edit.collection } })
            }
            name::TOPIC => {
                let r: Rename = serde_json::from_str(&e.changes)?;
                let now_msg = tx.last_change(&name::key(&r.key), name::FIELD)?;
                let (expect_msg, expect_name, to) = if redo {
                    (r.prev_msg.clone(), &r.before, &r.after)
                } else {
                    (Some(e.msg_id.clone()), &r.after, &r.before)
                };
                // JW's id check, plus the stored name still being what this step
                // left (a rename outside the history would show here).
                if now_msg != expect_msg || tx.name_of(name::SCOPE, &r.key)? != *expect_name {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: vec![r.key.clone()] });
                }
                tx.set_name(name::SCOPE, &r.key, to.as_deref())?;
                if let Some((uuid, pile_before)) = &r.pile {
                    let pile_to = if redo { r.after.as_deref() } else { pile_before.as_deref() };
                    tx.pile_set_name(uuid, pile_to)?;
                }
                match (redo, &r.prev_msg) {
                    (true, _) => tx.set_last_change(&name::key(&r.key), name::FIELD, &e.msg_id)?,
                    (false, Some(prev)) => tx.set_last_change(&name::key(&r.key), name::FIELD, prev)?,
                    (false, None) => tx.clear_last_change(&name::key(&r.key), name::FIELD)?,
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied { label: e.label, effect: Effect::Piles { collection: r.collection().to_string() } })
            }
            develop::TOPIC => {
                let s: DevelopStep = serde_json::from_str(&e.changes)?;
                match develop::step(tx, &e.msg_id, &s, redo)? {
                    Err(keys) => {
                        tx.history_remove(e.id)?;
                        Ok(Outcome::Conflict { label: e.label, paths: keys })
                    }
                    Ok(edit) => {
                        tx.history_set_state(e.id, !redo)?;
                        Ok(Outcome::Applied { label: e.label, effect: Effect::Develop { path: s.path, edit } })
                    }
                }
            }
            cover::TOPIC => {
                let c: CoverEdit = serde_json::from_str(&e.changes)?;
                let (expect_msg, expect_cover, to) = if redo {
                    (c.prev_msg.clone(), &c.before, &c.after)
                } else {
                    (Some(e.msg_id.clone()), &c.after, &c.before)
                };
                if tx.last_change(&cover::key(&c.collection), cover::FIELD)? != expect_msg
                    || tx.cover_of(&c.collection)? != *expect_cover
                {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: vec![c.collection.clone()] });
                }
                tx.set_cover(&c.collection, to.as_deref())?;
                match (redo, &c.prev_msg) {
                    (true, _) => tx.set_last_change(&cover::key(&c.collection), cover::FIELD, &e.msg_id)?,
                    (false, Some(prev)) => tx.set_last_change(&cover::key(&c.collection), cover::FIELD, prev)?,
                    (false, None) => tx.clear_last_change(&cover::key(&c.collection), cover::FIELD)?,
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied {
                    label: e.label,
                    effect: Effect::Cover { collection: c.collection, cover: to.clone() },
                })
            }
            other => bail!("history entry {} is a '{other}', which has no undo", e.id),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_catalog::Catalog;

    fn cat(name: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-history-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap().0
    }

    fn set(c: &Catalog, id: &str, paths: &[&str], f: i8) -> Vec<Change> {
        let paths: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        flag::set(c, id, &paths, f, Actor::User, SeqId::next()).unwrap()
    }

    fn flag_of(c: &Catalog, p: &str) -> i8 {
        c.transaction(|tx| tx.flag_of(p)).unwrap()
    }

    const A: &str = "C:/shoot/a.cr3";
    const B: &str = "C:/shoot/b.cr3";

    #[test]
    fn undo_after_the_photo_moved_does_not_leave_a_row_at_the_old_path() {
        let c = cat("moved");
        let (old, new) = ("C:/shoot/a.cr3", "C:/moved/a.cr3");
        c.collection_add("C:/shoot", "Shoot", "registered").unwrap();
        set(&c, "m1", &[old], 1);
        c.collection_adopt_files("C:/shoot", "C:/moved", "Moved", &["a.cr3".to_string()]).unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "{out:?}");
        assert!(!c.photo_exists(old).unwrap(), "undo must not recreate the old path");
        assert_eq!(flag_of(&c, new), 0, "the moved photo is the one unflagged");
    }

    #[test]
    fn undo_of_a_flag_whose_photo_is_gone_is_a_conflict_not_a_new_row() {
        let c = cat("gone");
        let path = "c:/shoot/never-a-row.cr3";
        c.transaction(|tx| {
            tx.set_last_change(path, flag::FIELD, "m1")?;
            tx.history_push(&storylight_catalog::NewHistory {
                scope: LIBRARY.into(),
                msg_id: "m1".into(),
                topic: flag::TOPIC.into(),
                actor: "user".into(),
                label: "Pick".into(),
                changes: format!(r#"[{{"path":"{path}","before":0,"after":1,"prev_msg":null}}]"#),
            })?;
            Ok(())
        })
        .unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(path).unwrap(), "undo must not create a row for a photo that is not there");
    }

    const MOVED: &str = "e:/photography/moved";

    fn move_out(c: &Catalog, file: &str) {
        c.collection_adopt_files(COLL, MOVED, "Moved", &[file.to_string()]).unwrap();
    }

    #[test]
    fn undoing_a_dissolve_after_a_member_moved_is_a_conflict_not_a_ghost() {
        let (c, x, _y) = two_piles("pile-moved-undo");
        edit(&c, "m1", Some(&x), None); // dissolve X = {a, b, c}
        move_out(&c, "a.cr3");
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&format!("{COLL}/a.cr3")).unwrap(), "no row at the old path");
    }

    #[test]
    fn redoing_a_new_pile_after_a_member_moved_is_a_conflict_not_a_ghost() {
        let (c, _x, _y) = two_piles("pile-moved-redo");
        edit(&c, "m1", None, Some(&["b.cr3", "d.cr3"]));
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        move_out(&c, "b.cr3");
        let out = step(&c, LIBRARY, true, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&format!("{COLL}/b.cr3")).unwrap(), "no row at the old path");
    }

    #[test]
    fn moving_one_photo_leaves_the_history_of_a_longer_name_alone() {
        let c = cat("prefix");
        c.collection_add("C:/shoot", "Shoot", "registered").unwrap();
        set(&c, "m1", &["C:/shoot/img_1.tif"], 1);
        set(&c, "m2", &["C:/shoot/img_1.tiff"], 1);
        c.collection_adopt_files("C:/shoot", "C:/moved", "Moved", &["img_1.tif".to_string()]).unwrap();
        // The longer name did not move; undoing its pick still finds it where it is.
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "{out:?}");
        assert_eq!(flag_of(&c, "C:/shoot/img_1.tiff"), 0, "the tiff's own pick was undone");
        assert!(!c.photo_exists("C:/moved/img_1.tiff").unwrap(), "the tiff was never moved");
    }

    #[test]
    fn undo_then_redo_round_trips() {
        let c = cat("roundtrip");
        set(&c, "m1", &[A, B], 1);
        set(&c, "m2", &[A], -1);
        assert_eq!(flag_of(&c, A), -1);

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(flag_of(&c, A), 1);
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (0, 0));
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);

        // Redo replays oldest-undone first.
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (1, 1));
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), -1);
        assert_eq!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn a_long_stack_on_one_photo_unwinds_fully_and_rewinds() {
        let c = cat("stack");
        for (i, f) in [1, -1, 0, 1, -1].iter().enumerate() {
            set(&c, &format!("m{i}"), &[A], *f);
        }
        for want in [1, 0, -1, 1, 0] {
            assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
            assert_eq!(flag_of(&c, A), want);
        }
        for want in [1, -1, 0, 1, -1] {
            assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
            assert_eq!(flag_of(&c, A), want);
        }
    }

    #[test]
    fn a_change_behind_the_historys_back_blocks_a_redo_too() {
        let c = cat("redoconflict");
        set(&c, "m1", &[A], 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        c.transaction(|tx| {
            tx.set_flag(A, -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(A, flag::FIELD, "sidecar")
        })
        .unwrap();
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(flag_of(&c, A), -1);
    }

    // --- pile edits ---------------------------------------------------------

    const COLL: &str = "e:/photography/shoot";

    fn files(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A collection with two draft piles X = {a,b,c} and Y = {d,e}.
    fn two_piles(name: &str) -> (Catalog, String, String) {
        let c = cat(name);
        c.collection_add(COLL, "Shoot", "import").unwrap();
        c.replace_draft_piles(
            COLL,
            &[
                storylight_catalog::NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
                storylight_catalog::NewDraftPile { name: None, files: files(&["d.cr3", "e.cr3"]) },
            ],
        )
        .unwrap();
        let p = c.piles_of(COLL).unwrap();
        (c, p[0].uuid.clone(), p[1].uuid.clone())
    }

    /// (uuid, files, draft) per pile, sorted — the observable pile state.
    fn state(c: &Catalog) -> Vec<(String, Vec<String>, bool)> {
        let mut v: Vec<_> = c.piles_of(COLL).unwrap().into_iter().map(|p| (p.uuid, p.files, p.draft)).collect();
        v.sort();
        v
    }

    fn edit(c: &Catalog, id: &str, uuid: Option<&str>, images: Option<&[&str]>) -> Option<String> {
        let images = images.map(files);
        pile::update(c, id, COLL, uuid, images.as_deref(), Actor::User).unwrap()
    }

    /// A stack made from the partial results of a first scan takes photos
    /// grouping hasn't handled. Undoing it returns them to that state (no
    /// entry), not to loose, so the next scan still groups them; redo stacks
    /// them again (review of the v14 entries tree).
    #[test]
    fn undoing_a_mid_scan_stack_leaves_its_photos_for_the_scan() {
        let c = cat("pile-midscan");
        c.collection_add(COLL, "Shoot", "import").unwrap();
        let new = edit(&c, "m1", None, Some(&["a.cr3", "b.cr3"])).unwrap();
        assert!(c.entered_files(COLL).unwrap().contains("a.cr3"), "stacked: placed");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert!(c.piles_of(COLL).unwrap().is_empty());
        assert!(c.entered_files(COLL).unwrap().is_empty(), "back to not grouped, so the scan groups them");

        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), [(new, files(&["a.cr3", "b.cr3"]), false)]);
    }

    /// A reorder places the collection's piles; undo puts back the positions
    /// exactly (never placed again), and redo replays it.
    #[test]
    fn a_reorder_undoes_to_unplaced_and_redoes() {
        use storylight_catalog::Element;
        let (c, x, y) = two_piles("pile-order");
        let positions = || c.positions_of(COLL).unwrap();
        let unplaced = positions();
        assert!(unplaced.iter().all(|(_, p)| p.is_none()), "nothing placed yet");

        assert!(order::set(&c, "m1", COLL, &[Element::Pile(y.clone()), Element::Pile(x.clone())], Actor::User).unwrap());
        let placed = positions();
        let pos = |u: &str| placed.iter().find(|(e, _)| *e == Element::Pile(u.into())).unwrap().1.unwrap();
        assert!(pos(&y) < pos(&x), "y now comes first");
        assert!(!order::set(&c, "m2", COLL, &[Element::Pile(y.clone()), Element::Pile(x.clone())], Actor::User).unwrap(),
            "the same order again changes nothing");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(positions(), unplaced);
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(positions(), placed);
    }

    /// After a reorder, what the user does in place stays in place (review of
    /// 47e99c8 #2): a dissolved pile's photos take its position, and a pile
    /// stacked from loose photos takes theirs, rather than going to the end.
    #[test]
    fn edits_after_a_reorder_stay_where_they_happen() {
        use storylight_catalog::Element;
        let (c, x, y) = two_piles("pile-order-inplace");
        order::set(&c, "m1", COLL, &[Element::Pile(y.clone()), Element::Pile(x.clone())], Actor::User).unwrap();
        let pos = |el: Element| c.positions_of(COLL).unwrap().into_iter().find(|(e, _)| *e == el).and_then(|(_, p)| p);
        let x_at = pos(Element::Pile(x.clone())).unwrap();

        edit(&c, "m2", Some(&x), None); // dissolve x
        assert_eq!(pos(Element::Photo("a.cr3".into())), Some(x_at), "a dissolved photo stays where its pile was");
        assert_eq!(
            [pos(Element::Photo("b.cr3".into())), pos(Element::Photo("c.cr3".into()))],
            [Some(x_at + 1), Some(x_at + 2)],
            "...its pile-mates just after it, in the pile's order (no ties)"
        );

        let z = edit(&c, "m3", None, Some(&["a.cr3", "b.cr3"])).unwrap();
        assert_eq!(pos(Element::Pile(z)), Some(x_at), "a pile stacked from those photos stays there too");
        assert!(pos(Element::Pile(y)).unwrap() < x_at, "and the order around it is unchanged");
    }

    /// Dissolving a pile leaves its photos loose: placed, so grouping leaves
    /// them apart (JW, 2026-08-29).
    #[test]
    fn a_dissolve_leaves_its_photos_loose() {
        let (c, x, _y) = two_piles("pile-dissolve-loose");
        edit(&c, "m1", Some(&x), None);
        let placed = c.entered_files(COLL).unwrap();
        assert!(["a.cr3", "b.cr3", "c.cr3"].iter().all(|f| placed.contains(*f)), "still placed: {placed:?}");
    }

    #[test]
    fn a_merge_undoes_to_both_piles_with_their_own_ids_and_redoes() {
        let (c, x, _y) = two_piles("pile-merge");
        let start = state(&c);
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3", "c.cr3", "d.cr3", "e.cr3"]));
        let merged = state(&c);
        assert_eq!(merged.len(), 1);

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), start, "undo restores both piles, same uuids, still drafts");
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), merged);
    }

    #[test]
    fn a_dissolved_pile_comes_back_as_itself() {
        let (c, x, _y) = two_piles("pile-dissolve");
        let start = state(&c);
        edit(&c, "m1", Some(&x), None);
        assert_eq!(state(&c).len(), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(state(&c), start);
    }

    #[test]
    fn carving_a_new_pile_undoes_by_removing_it() {
        let (c, _x, _y) = two_piles("pile-carve");
        let start = state(&c);
        let new = edit(&c, "m1", None, Some(&["b.cr3", "d.cr3"])).unwrap();
        assert!(state(&c).iter().any(|(u, _, _)| *u == new));
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(state(&c), start);
    }

    #[test]
    fn a_recluster_after_an_edit_blocks_its_undo() {
        let (c, x, _y) = two_piles("pile-recluster");
        // Keep X with one frame fewer, then re-cluster (drafts rebuilt; X is kept).
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3"]));
        c.transaction(|tx| {
            tx.update_pile(Some(&x), Some(&files(&["a.cr3"])), Actor::User, None)?;
            Ok(())
        })
        .unwrap();
        let before_undo = state(&c);
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(state(&c), before_undo, "nothing overwritten");
    }

    #[test]
    fn a_rename_undoes_both_the_grouping_name_and_the_piles_own_name() {
        let (c, x, _y) = two_piles("rename");
        let k = format!("{COLL}|a.cr3");
        let pile_name = |c: &Catalog| c.transaction(|tx| Ok(tx.pile_snap(&x)?.unwrap().name)).unwrap();
        let stored = |c: &Catalog| c.transaction(|tx| tx.name_of(name::SCOPE, &k)).unwrap();

        assert!(name::rename(&c, "n1", &k, Some("Sunset"), Actor::User).unwrap());
        assert!(name::rename(&c, "n2", &k, Some("Golden hour"), Actor::User).unwrap());
        assert!(!name::rename(&c, "n3", &k, Some("Golden hour"), Actor::User).unwrap(), "same name = no step");
        assert_eq!((stored(&c), pile_name(&c)), (Some("Golden hour".into()), Some("Golden hour".into())));

        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!((stored(&c), pile_name(&c)), (Some("Sunset".into()), Some("Sunset".into())));
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!((stored(&c), pile_name(&c)), (None, None));
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!(stored(&c), Some("Sunset".into()));
    }

    /// A rename (and a pile merge) made under the old key spelling still undoes
    /// after the keys move to the canonical dir, and lands on the canonical key
    /// (#509).
    #[test]
    fn an_old_rename_and_merge_undo_onto_the_canonical_key_after_the_rekey() {
        let (c, x, _y) = two_piles("rename-rekey");
        let start = state(&c);
        let old = r"e:\photography\shoot|a.cr3".to_string(); // the old spelling: backslashes
        let canon = format!("{COLL}|a.cr3");
        let stored = |k: &str| c.transaction(|tx| tx.name_of(name::SCOPE, k)).unwrap();

        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"])); // a merge
        assert!(name::rename(&c, "n1", &old, Some("Sunset"), Actor::User).unwrap());
        assert_eq!(stored(&old), Some("Sunset".into()));

        // The next open of the catalog by the new exe.
        c.meta_set("grouping_keys_history_rekeyed", "0").unwrap();
        c.rekey_grouping_keys().unwrap();
        assert_eq!((stored(&old), stored(&canon)), (None, Some("Sunset".into())), "the name moved to the canonical key");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }), "the old rename undoes");
        assert_eq!((stored(&old), stored(&canon)), (None, None), "...onto the canonical key, leaving nothing at the old one");
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }), "the old merge undoes");
        assert_eq!(state(&c), start);
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }), "and redoes");
        assert_eq!((stored(&old), stored(&canon)), (None, Some("Sunset".into())));
    }

    #[test]
    fn a_rename_made_outside_the_history_blocks_undo() {
        let (c, _x, _y) = two_piles("rename-conflict");
        let k = format!("{COLL}|a.cr3");
        name::rename(&c, "n1", &k, Some("Sunset"), Actor::User).unwrap();
        c.transaction(|tx| tx.set_name(name::SCOPE, &k, Some("Hand edited"))).unwrap();
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(c.transaction(|tx| tx.name_of(name::SCOPE, &k)).unwrap(), Some("Hand edited".into()));
    }

    #[test]
    fn a_reset_to_drafts_undoes_back_to_every_kept_pile() {
        let (c, x, y) = two_piles("reset");
        // The user keeps both piles (a merge of X with one of Y's frames).
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"]));
        let curated = state(&c);
        // Reset: every pile goes, the algorithm re-clusters into new drafts.
        let msg = storylight_bus::Message::backend(pile::RESET, serde_json::json!({ "path": COLL }));
        let fresh = |c: &Catalog, _p: &str, _params: Option<&Value>| -> Result<Value, String> {
            c.replace_draft_piles(
                COLL,
                &[storylight_catalog::NewDraftPile { name: None, files: files(&["a.cr3", "e.cr3"]) }],
            )
            .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        };
        pile::handle_reset(&c, &msg, &fresh).unwrap();
        assert!(state(&c).iter().all(|(u, _, _)| *u != x && *u != y), "reset replaced every pile");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), curated, "one undo brings the curated piles back, same uuids");
    }

    // --- Develop: one history per photo ------------------------------------

    const IMG: &str = "C:/shoot/a.cr3";

    fn dev(v: serde_json::Value) -> serde_json::Map<String, Value> {
        develop::normalize(&v)
    }

    fn stored(c: &Catalog) -> serde_json::Map<String, Value> {
        let j = c.transaction(|tx| tx.develop_params(IMG)).unwrap().unwrap_or_default();
        dev(serde_json::from_str(&j).unwrap_or(Value::Null))
    }

    fn undo_img(c: &Catalog, redo: bool) -> Outcome {
        step(c, &develop::scope(IMG), redo, Actor::User).unwrap()
    }

    #[test]
    fn develop_gestures_undo_per_photo_and_leave_other_settings_alone() {
        let c = cat("develop");
        let s0 = dev(serde_json::json!({}));
        let s1 = dev(serde_json::json!({ "exposure": 0.7 }));
        let s2 = dev(serde_json::json!({ "exposure": 0.7, "contrast": 20 }));
        assert_eq!(develop::set(&c, "d1", IMG, &s0, &s1, Actor::User).unwrap(), vec!["exposure".to_string()]);
        develop::set(&c, "d2", IMG, &s1, &s2, Actor::User).unwrap();
        // The profile changes outside the history (it is saved, not undoable).
        let mut with_profile = s2.clone();
        with_profile.insert("profile".into(), Value::String("Canon EOS R5".into()));
        c.transaction(|tx| tx.develop_write(IMG, &serde_json::to_string(&with_profile).unwrap())).unwrap();

        // The library history knows nothing of it: Develop is its own scope.
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);

        assert!(matches!(undo_img(&c, false), Outcome::Applied { .. }));
        let now = stored(&c);
        assert_eq!(now.get("contrast"), s1.get("contrast"), "contrast undone");
        assert_eq!(now.get("exposure"), s1.get("exposure"), "exposure untouched");
        assert_eq!(now.get("profile"), Some(&Value::String("Canon EOS R5".into())), "profile kept");

        undo_img(&c, false);
        assert_eq!(stored(&c).get("exposure"), s0.get("exposure"));
        assert_eq!(undo_img(&c, false), Outcome::Nothing);
        undo_img(&c, true);
        undo_img(&c, true);
        assert_eq!(stored(&c).get("contrast"), s2.get("contrast"));
        assert_eq!(stored(&c).get("profile"), Some(&Value::String("Canon EOS R5".into())));
    }

    #[test]
    fn a_setting_changed_since_blocks_its_develop_undo() {
        let c = cat("develop-conflict");
        let s0 = dev(serde_json::json!({}));
        let s1 = dev(serde_json::json!({ "exposure": 0.7 }));
        develop::set(&c, "d1", IMG, &s0, &s1, Actor::User).unwrap();
        // A live save wrote a newer exposure without a gesture (a lost commit).
        let s_other = dev(serde_json::json!({ "exposure": 1.3 }));
        c.transaction(|tx| tx.develop_write(IMG, &serde_json::to_string(&s_other).unwrap())).unwrap();
        assert!(matches!(undo_img(&c, false), Outcome::Conflict { .. }));
        assert_eq!(stored(&c).get("exposure"), s_other.get("exposure"), "not overwritten");
    }

    #[test]
    fn a_cover_pin_undoes_and_redoes() {
        let (c, _x, _y) = two_piles("cover");
        let cover_now = |c: &Catalog| c.transaction(|tx| tx.cover_of(COLL)).unwrap();
        let f1 = format!("{COLL}/a.cr3");
        let f2 = format!("{COLL}/d.cr3");
        assert!(cover::set(&c, "c1", COLL, Some(&f1), Actor::User).unwrap());
        assert!(cover::set(&c, "c2", COLL, Some(&f2), Actor::User).unwrap());
        assert!(!cover::set(&c, "c3", COLL, Some(&f2), Actor::User).unwrap(), "same cover = no step");
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(cover_now(&c), Some(f1.clone()));
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(cover_now(&c), None);
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!(cover_now(&c), Some(f1));
    }

    #[test]
    fn flags_and_pile_edits_share_one_history() {
        let (c, x, _y) = two_piles("pile-mixed");
        let start = state(&c);
        set(&c, "f1", &[A], 1);
        edit(&c, "p1", Some(&x), None);
        set(&c, "f2", &[A], -1);
        step(&c, LIBRARY, false, Actor::User).unwrap(); // the reject
        assert_eq!(flag_of(&c, A), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap(); // the dissolve
        assert_eq!(state(&c), start);
        step(&c, LIBRARY, false, Actor::User).unwrap(); // the pick
        assert_eq!(flag_of(&c, A), 0);
    }

    #[test]
    fn a_new_change_ends_redo() {
        let c = cat("endsredo");
        set(&c, "m1", &[A], 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        set(&c, "m2", &[B], -1);
        assert_eq!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn unchanged_photos_record_nothing() {
        let c = cat("noop");
        set(&c, "m1", &[A], 1);
        assert!(set(&c, "m2", &[A], 1).is_empty());
        // One undo reaches the original pick, not an empty no-op step.
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), 0);
    }

    #[test]
    fn a_change_made_behind_the_historys_back_blocks_the_undo() {
        let c = cat("conflict");
        set(&c, "m1", &[A, B], 1);
        // Something outside the history (a sidecar seed) changes A.
        c.transaction(|tx| {
            tx.set_flag(A, -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(A, flag::FIELD, "sidecar")
        })
        .unwrap();
        match step(&c, LIBRARY, false, Actor::User).unwrap() {
            Outcome::Conflict { paths, .. } => assert_eq!(paths, vec![storylight_catalog::canon(A)]),
            other => panic!("expected a conflict, got {other:?}"),
        }
        // Nothing was overwritten, and the dead entry is gone.
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (-1, 1));
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn history_survives_reopening_the_catalog() {
        let d = std::env::temp_dir().join("storylight-history-test-reopen");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("catalog.slcat");
        {
            let c = Catalog::open_at(&path, None, None).unwrap().0;
            set(&c, "m1", &[A], -1);
        }
        let c = Catalog::open_at(&path, None, None).unwrap().0;
        assert_eq!(c.history_list(LIBRARY, 10).unwrap().len(), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), 0);
    }
}

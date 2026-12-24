//! `history.undo` and `history.redo` — step a history scope back or forward.
//!
//! JW's decisions (2026-08-23): one history for the library and one per image
//! (Develop); kept across restarts; Ctrl+Z undoes the last
//! entry whoever made it; no history panel yet, but reachable over MCP.
//!
//! A change is recorded as the [`Op`] that made it and the Op that reverses it
//! (docs/design/commands-and-ops.md), so one [`step`] undoes or redoes every
//! kind: apply the stored Op for the direction, and check what it found.
//!
//! The conflict check is JW's: each photo remembers the id of the last message
//! that changed it (`last_change`), and an entry only applies if every target it
//! touches still names the entry's message. A second check covers changes made
//! outside the history (a re-cluster, a rename): applying an Op returns the Op
//! that would reverse *it*, and that must have the same effect as the Op the
//! entry holds for the other direction. If either check fails, the entry can
//! never apply again, so it is dropped and reported rather than overwriting the
//! newer change.
//!
//! Request payload: `{ "scope"?: "library", "image"?: <photo path>, "actor"?: "user" | "assistant" }`;
//! `image` names that photo's Develop history and wins over `scope`.
//! Reply: `{ "status": "applied" | "nothing" | "conflict", "label", … }`.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::By, Actor, Catalog, CatalogTx, Conflict, Fact, Op, SeqId};

use super::{develop, flag};

/// What an undo or redo of an HDR region edit leaves to do (#1075).
pub const HDR_BEHIND_NOTE: &str = "The saved merge file updates only after a remake (hdr.output.render).";

pub const UNDO: &str = "history.undo";
pub const REDO: &str = "history.redo";
/// The library's history scope: flags, stacks (stacking, names, order) and covers.
pub const LIBRARY: &str = "library";

/// The Import screen's history scope: its merges, splits and resets of events (#1057). The library's Ctrl+Z never reaches them, and the Import screen's never reaches the library's.
pub const IMPORT: &str = "import";

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing to undo (or redo) in this scope.
    Nothing,
    /// Stepped; these things are now true. `msg_id` is the entry that was stepped (the message
    /// that made it), so a caller that looked at the top entry first can check it is the one.
    Applied { label: String, facts: Vec<Fact>, msg_id: String },
    /// These targets changed since the entry was recorded; the entry was
    /// dropped.
    Conflict { label: String, paths: Vec<String> },
}

/// The scope a request names: `{ "image": <photo path> }` for that photo's
/// Develop history, else `{ "scope": … }`, defaulting to the library.
fn scope_of(payload: &Value) -> String {
    if let Some(p) = payload.get("image").and_then(Value::as_str) {
        return develop::scope(p);
    }
    payload.get("scope").and_then(Value::as_str).unwrap_or(LIBRARY).to_string()
}

/// The sender's guard on which step it is about to undo or redo (#379). `expected` is the history entry id the
/// sender means; `own_only` says it means its own step, whichever that turns out to be. A step made in the gap
/// between the sender looking and the undo arriving is not the sender's to reverse: the reply names it instead.
/// `None`: go ahead.
fn refusal(top: Option<&storylight_catalog::HistoryEntry>, payload: &Value, actor: Actor, scope: &str, redo: bool) -> Option<Value> {
    let top = top?;
    let expected = payload.get("expected").and_then(Value::as_i64);
    let own_only = payload.get("own_only").and_then(Value::as_bool).unwrap_or(false);
    let status = match expected {
        Some(id) if id != top.id => "stale",
        None if own_only && serde_json::to_value(actor).ok().as_ref().and_then(Value::as_str) != Some(top.actor.as_str()) => "not_yours",
        _ => return None,
    };
    Some(json!({
        "status": status, "scope": scope, "redo": redo,
        "top": { "id": top.id, "actor": top.actor, "label": top.label },
    }))
}

pub fn handle(cat: &Catalog, msg: &Message, redo: bool) -> Result<Value, String> {
    let scope = scope_of(&msg.payload);
    let scope = scope.as_str();
    let actor = super::actor_of(&msg.payload);
    let cause = if redo { "redo" } else { "undo" };
    if msg.payload.get("expected").is_some() || msg.payload.get("own_only").is_some() {
        let top = cat.transaction(|tx| if redo { tx.history_redo_next(scope) } else { tx.history_undo_next(scope) }).ok().flatten();
        if let Some(refused) = refusal(top.as_ref(), &msg.payload, actor, scope, redo) {
            return Ok(refused);
        }
    }
    // An HDR merge is a file (hdr-merge-plan.md D1): undoing it sends the file to the Recycle Bin, so the
    // history asks first ("Are you sure? This can't be undone."), unless the sender already has an
    // answer (`confirmed`: the dialog's yes, or Settings turned the question off); redoing it
    // makes the file again from its recipe.
    let hdr = cat
        .transaction(|tx| if redo { tx.history_redo_next(scope) } else { tx.history_undo_next(scope) })
        .ok()
        .flatten()
        .filter(|e| e.topic == super::hdr::TOPIC);
    if let Some(e) = &hdr {
        let confirmed = msg.payload.get("confirmed").and_then(Value::as_bool).unwrap_or(false);
        if !redo && !confirmed {
            let file = super::hdr::output_of(&e.msg_id).and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()));
            return Ok(json!({ "status": "confirm", "scope": scope, "label": e.label, "file": file }));
        }
        if redo {
            // The file is gone and so is its row: the merge is made again first, and the step that
            // follows it on the lane redoes the entry (`hdr::finish`). The reply is the task.
            return super::hdr::redo_start(&e.msg_id, scope, actor, &e.label).map(|task| {
                json!({ "status": "working", "scope": scope, "label": e.label, "redo": true, "task": task })
            });
        }
    }
    // A move is files (#55): they go back (or again) before the catalog steps, and are put as they were if it does not.
    let mover = cat
        .transaction(|tx| if redo { tx.history_redo_next(scope) } else { tx.history_undo_next(scope) })
        .ok()
        .flatten()
        .filter(|e| e.topic == super::photo_collection::SET || e.topic == super::photo_delete::TOPIC);
    let moved = match &mover {
        Some(e) => match if e.topic == super::photo_delete::TOPIC {
            super::photo_delete::step_disk(e, redo, &super::photo_delete::disk())
        } else {
            super::photo_collection::step_disk(e, redo, &super::photo_collection::real_disk())
        } {
            Ok(m) => Some(m),
            Err(why) => return Ok(json!({ "status": "refused", "scope": scope, "label": e.label, "redo": redo, "why": why })),
        },
        None => None,
    };
    // An export Claude made is files too (#55): undo sends them to the bin after the step, redo needs them still there.
    let exported = cat
        .transaction(|tx| if redo { tx.history_redo_next(scope) } else { tx.history_undo_next(scope) })
        .ok()
        .flatten()
        .filter(|e| e.topic == super::photo_export::TOPIC);
    let to_recycle = match &exported {
        Some(e) => match super::photo_export::check(e, redo) {
            Ok(files) => files,
            Err(why) => return Ok(json!({ "status": "refused", "scope": scope, "label": e.label, "redo": redo, "why": why })),
        },
        None => Vec::new(),
    };
    let stepped = step(cat, scope, redo, actor);
    let left_exported = match &stepped {
        Ok(Outcome::Applied { .. }) => super::photo_export::recycle_all(&to_recycle, &super::photo_export::bin),
        _ => Vec::new(),
    };
    let left_in_place = match moved {
        Some(m) if matches!(stepped, Ok(Outcome::Applied { .. })) => m.finish(&super::photo_collection::real_disk()),
        Some(m) => {
            m.rollback();
            Vec::new()
        }
        None => Vec::new(),
    };
    // Undoing a move that MADE a collection takes the new folder away too, but only if it is empty now (#485): a file that stayed, or one that
    // came in later, keeps it. After `finish`, which sends a cross-drive move's originals to the bin. (`remove_dir` refuses a folder with anything in it.)
    if let (false, Some(e), Ok(Outcome::Applied { .. })) = (redo, &mover, &stepped) {
        if e.topic == super::photo_collection::SET {
            if let (Op::MoveFiles { to_name: Some(_), .. }, Op::MoveFiles { from: new_dir, .. }) = (&e.op, &e.inverse) {
                let _ = std::fs::remove_dir(new_dir);
            }
        }
    }
    match stepped.map_err(|e| e.to_string())? {
        Outcome::Nothing => Ok(json!({ "status": "nothing", "scope": scope })),
        Outcome::Applied { label, facts, msg_id } => {
            crate::commands::publish_facts(&facts, &msg.id, actor, cause);
            let mut reply = json!({ "status": "applied", "scope": scope, "label": label, "redo": redo });
            if !left_in_place.is_empty() {
                reply["left_in_source"] = json!(left_in_place);
            }
            if !to_recycle.is_empty() {
                reply["recycled"] = json!(to_recycle.len() - left_exported.len());
            }
            if !left_exported.is_empty() {
                reply["left_exported"] = json!(left_exported);
            }
            // The entry peeked at above is the one that was stepped, or another command got in
            // between and the file is not this step's to delete.
            if let Some(e) = hdr.as_ref().filter(|e| e.msg_id == msg_id) {
                if let Some((file, gone)) = super::hdr::recycle_output(cat, &e.msg_id) {
                    reply[if gone { "recycled" } else { "left_in_place" }] = json!(file.to_string_lossy());
                }
            }
            for fact in &facts {
                match fact {
                    Fact::Flags(changes) => reply["changes"] = json!(changes),
                    Fact::Stacks { collection, .. } | Fact::Cover { collection, .. } => {
                        reply["collection"] = json!(collection)
                    }
                    Fact::Develop { path, edit } => {
                        reply["path"] = json!(path);
                        reply["edit"] = json!(edit);
                    }
                    Fact::HdrRegions { merge } => {
                        reply["merge"] = json!(merge);
                        // #1075: the step is the regions only, so an agent must not think the saved file came back with it
                        reply["note"] = json!(HDR_BEHIND_NOTE);
                    }
                    Fact::Caption { path, caption } => {
                        reply["path"] = json!(path);
                        reply["caption"] = json!(caption);
                    }
                    Fact::Label { path, slot } => {
                        reply["path"] = json!(path);
                        reply["label"] = crate::commands::label::word_of_slot(*slot);
                    }
                    Fact::LabelName { slot, name } => {
                        reply["label"] = crate::commands::label::word_of_slot(Some(*slot));
                        reply["name"] = json!(name);
                    }
                    Fact::Tag { path, .. } => reply["path"] = json!(path),
                    Fact::Score { path, .. } => reply["path"] = json!(path),
                    Fact::Shortlist { path, .. } => reply["path"] = json!(path),
                    Fact::Collection { path, name, removed } => {
                        reply["path"] = json!(path);
                        reply["collection"] = json!({ "path": path, "name": name, "removed": removed });
                    }
                    Fact::Privacy { path, archived, sensitive } => {
                        reply["path"] = json!(path);
                        reply["privacy"] = json!({ "archived": archived, "sensitive": sensitive });
                    }
                    Fact::Status { path, status } => {
                        reply["path"] = json!(path);
                        reply["status"] = json!(status);
                    }
                    Fact::Moved { from, to, files } => reply["moved"] = json!({ "from": from, "to": to, "files": files }),
                    Fact::Removed { collection, files, back } => reply["removed"] = json!({ "collection": collection, "files": files, "back": back }),
                    Fact::EventEdits { scope } => reply["event_edits"] = json!({ "scope": scope }),
                }
            }
            Ok(reply)
        }
        Outcome::Conflict { label, paths } => Ok(json!({
            "status": "conflict", "scope": scope, "label": label, "paths": paths,
            "why": "these were changed since, so undoing would overwrite the newer change; the step was dropped"
        })),
    }
}

/// An entry that can never apply again: rolled back, then removed.
#[derive(Debug)]
struct Dropped {
    id: i64,
    label: String,
    paths: Vec<String>,
    /// An undone entry's own message and what it replaced on each target, to put
    /// the targets back to naming the message below once it is removed.
    undo_of: Option<(String, Vec<storylight_catalog::PrevMsg>)>,
}

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "history entry {} ({}) changed since", self.id, self.label)
    }
}

impl std::error::Error for Dropped {}

/// Undo (or redo) the next entry in `scope`. Targets go back to naming the
/// message whose state they now show — the one below on undo, the entry's own
/// on redo — so a stack of changes to one photo unwinds step by step.
pub fn step(cat: &Catalog, scope: &str, redo: bool, actor: Actor) -> anyhow::Result<Outcome> {
    // #1141: a photo's next step may be part of a library one (Auto, a look, a mask). That part becomes the photo's own first, whole or not at all,
    // so what follows (the check, the apply, a drop) touches this photo only.
    if scope.starts_with(storylight_catalog::PHOTO_SCOPE) {
        cat.transaction(|tx| {
            let next = if redo { tx.history_redo_next(scope)? } else { tx.history_undo_next(scope)? };
            if let Some(e) = next.filter(|e| e.scope != scope) {
                tx.history_split_photo(e.id, scope)?;
            }
            Ok(())
        })?;
    }
    let tried = cat.transaction(|tx| {
        let entry = if redo { tx.history_redo_next(scope)? } else { tx.history_undo_next(scope)? };
        let Some(e) = entry else { return Ok(Outcome::Nothing) };
        let (to_apply, expected) = if redo { (&e.op, &e.inverse) } else { (&e.inverse, &e.op) };
        let dropped =
            |paths: Vec<String>| -> anyhow::Error { Dropped { id: e.id, label: e.label.clone(), paths, undo_of: (!redo).then(|| (e.msg_id.clone(), e.prev.clone())) }.into() };
        // JW's check. Undo: each target must still name this entry's message.
        // Redo: each must still name the message from before it.
        let mut stale = Vec::new();
        for p in &e.prev {
            let now = tx.last_change(&p.key, &p.field)?;
            let want = if redo { p.msg.as_deref() } else { Some(e.msg_id.as_str()) };
            if now.as_deref() != want {
                stale.push(p.key.to_string());
            }
        }
        // A photo that is no longer there (moved, removed) cannot be flagged:
        // writing would create a row for a file that does not exist.
        for path in to_apply.photos() {
            let key = storylight_catalog::canon(path);
            if !crate::commands::photo_known_tx(tx, path)? && !stale.contains(&key) {
                stale.push(key);
            }
        }
        if !stale.is_empty() {
            return Err(dropped(stale));
        }
        let back = match to_apply.apply(tx, &By { actor, seq: SeqId::next() }) {
            Ok(back) => back,
            Err(err) => {
                return Err(match err.downcast::<Conflict>() {
                    Ok(c) => dropped(c.paths),
                    // Any other failure (a collection that is not registered, an
                    // op that no longer fits) is the same to the user: this step
                    // cannot be undone. Drop it with the reason in the log, or it
                    // stays on top and blocks every older step (#377).
                    Err(err) => {
                        crate::applog::warn("history", &format!("history entry {} ({}) cannot be applied: {err:#}; dropping it", e.id, e.label));
                        dropped(to_apply.targets().into_iter().map(|(k, _)| k.to_string()).collect())
                    }
                })
            }
        };
        // The state check: what the Op replaced must be what this entry left.
        if !back.same_effect(expected) {
            return Err(dropped(expected.targets().into_iter().map(|(k, _)| k.to_string()).collect()));
        }
        let facts = to_apply.facts(&back, tx)?;
        for p in &e.prev {
            match (redo, &p.msg) {
                (true, _) => tx.set_last_change(&p.key, &p.field, &e.msg_id)?,
                (false, Some(prev)) => tx.set_last_change(&p.key, &p.field, prev)?,
                (false, None) => tx.clear_last_change(&p.key, &p.field)?,
            }
        }
        tx.history_set_state(e.id, !redo)?;
        Ok(Outcome::Applied { label: e.label, facts, msg_id: e.msg_id })
    });
    match tried {
        Err(err) => match err.downcast::<Dropped>() {
            Ok(d) => {
                cat.transaction(|tx| {
                    tx.history_remove(d.id)?;
                    // The entry still named its targets as the last change. Removed, it
                    // must not: the entry below checks for its own message there, and
                    // would be dropped in turn, one by one, though its state is intact.
                    // A target someone else has changed since keeps its newer name.
                    if let Some((msg_id, prev)) = &d.undo_of {
                        for p in prev {
                            if tx.last_change(&p.key, &p.field)?.as_deref() != Some(msg_id.as_str()) {
                                continue;
                            }
                            match &p.msg {
                                Some(m) => tx.set_last_change(&p.key, &p.field, m)?,
                                None => tx.clear_last_change(&p.key, &p.field)?,
                            }
                        }
                    }
                    Ok(())
                })?;
                Ok(Outcome::Conflict { label: d.label, paths: d.paths })
            }
            Err(err) => Err(err),
        },
        ok => ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{cover, name, order, stack};
    use storylight_catalog::Catalog;

    fn cat(name: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-history-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    fn set(c: &Catalog, id: &str, paths: &[&str], f: i8) -> Vec<flag::Change> {
        let paths: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        flag::set(c, id, &paths, f, Actor::User, SeqId::next()).unwrap()
    }

    fn flag_of(c: &Catalog, p: &str) -> i8 {
        c.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(p).unwrap())).unwrap()
    }

    const A: &str = "C:/history-test/a.cr3";
    const B: &str = "C:/history-test/b.cr3";

    #[test]
    fn undo_after_the_photo_moved_does_not_leave_a_row_at_the_old_path() {
        let c = cat("moved");
        let (old, new) = ("C:/history-test/a.cr3", "C:/moved/a.cr3");
        c.collection_add("C:/history-test", "Shoot", "registered").unwrap();
        set(&c, "m1", &[old], 1);
        c.collection_adopt_files("C:/history-test", "C:/moved", "Moved", &["a.cr3".to_string()]).unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "{out:?}");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse(old).unwrap()).unwrap(), "undo must not recreate the old path");
        assert_eq!(flag_of(&c, new), 0, "the moved photo is the one unflagged");
    }

    #[test]
    fn undo_of_a_flag_whose_photo_is_gone_is_a_conflict_not_a_new_row() {
        let c = cat("gone");
        let path = "c:/history-test/never-a-row.cr3";
        c.transaction(|tx| {
            tx.set_last_change(&storylight_catalog::ChangeKey::photo_text(path), flag::FIELD, "m1")?;
            tx.history_push(&storylight_catalog::NewHistory {
                scope: LIBRARY.into(),
                msg_id: "m1".into(),
                topic: flag::TOPIC.into(),
                actor: "user".into(),
                label: "Pick".into(),
                op: format!(r#"{{"op":"set_flag","path":"{path}","flag":1}}"#),
                inverse: format!(r#"{{"op":"set_flag","path":"{path}","flag":0}}"#),
                prev: format!(r#"[{{"key":"{path}","field":"flag","msg":null}}]"#),
            })?;
            Ok(())
        })
        .unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse(path).unwrap()).unwrap(), "undo must not create a row for a photo that is not there");
    }

    /// Redo writes a flag, so for a photo that is gone it would create a row (a
    /// phantom frame): the existence check turns it into a conflict.
    #[test]
    fn redo_of_a_flag_whose_photo_is_gone_is_a_conflict_not_a_new_row() {
        let c = cat("redo-gone");
        let path = "c:/history-test/never-a-row.cr3";
        c.transaction(|tx| {
            let id = tx.history_push(&storylight_catalog::NewHistory {
                scope: LIBRARY.into(),
                msg_id: "m1".into(),
                topic: flag::TOPIC.into(),
                actor: "user".into(),
                label: "Pick".into(),
                op: format!(r#"{{"op":"set_flag","path":"{path}","flag":1}}"#),
                inverse: format!(r#"{{"op":"set_flag","path":"{path}","flag":0}}"#),
                prev: format!(r#"[{{"key":"{path}","field":"flag","msg":null}}]"#),
            })?;
            tx.history_set_state(id, true)
        })
        .unwrap();
        let out = step(&c, LIBRARY, true, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse(path).unwrap()).unwrap(), "redo must not create a row for a photo that is not there");
    }

    const MOVED: &str = "e:/photography/moved";

    fn move_out(c: &Catalog, file: &str) {
        c.collection_adopt_files(COLL, MOVED, "Moved", &[file.to_string()]).unwrap();
    }

    #[test]
    fn undoing_a_dissolve_after_a_member_moved_is_a_conflict_not_a_ghost() {
        let (c, x, _y) = two_stacks("stack-moved-undo");
        edit(&c, "m1", Some(&x), None); // dissolve X = {a, b, c}
        move_out(&c, "a.cr3");
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse(&format!("{COLL}/a.cr3")).unwrap()).unwrap(), "no row at the old path");
    }

    #[test]
    fn redoing_a_new_stack_after_a_member_moved_is_a_conflict_not_a_ghost() {
        let (c, _x, _y) = two_stacks("stack-moved-redo");
        edit(&c, "m1", None, Some(&["b.cr3", "d.cr3"]));
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        move_out(&c, "b.cr3");
        let out = step(&c, LIBRARY, true, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse(&format!("{COLL}/b.cr3")).unwrap()).unwrap(), "no row at the old path");
    }

    #[test]
    fn moving_one_photo_leaves_the_history_of_a_longer_name_alone() {
        let c = cat("prefix");
        c.collection_add("C:/history-test", "Shoot", "registered").unwrap();
        set(&c, "m1", &["C:/history-test/img_1.tif"], 1);
        set(&c, "m2", &["C:/history-test/img_1.tiff"], 1);
        c.collection_adopt_files("C:/history-test", "C:/moved", "Moved", &["img_1.tif".to_string()]).unwrap();
        // The longer name did not move; undoing its pick still finds it where it is.
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "{out:?}");
        assert_eq!(flag_of(&c, "C:/history-test/img_1.tiff"), 0, "the tiff's own pick was undone");
        assert!(!c.photo_exists(&storylight_ingest::location::File::parse("C:/moved/img_1.tiff").unwrap()).unwrap(), "the tiff was never moved");
    }

    /// #342: an entry that can no longer be undone is dropped, and the entry below
    /// it is still undoable: the dropped one must not stay named as the targets'
    /// last change, or the check on the one below fails and drops it too.
    #[test]
    fn dropping_an_entry_leaves_the_one_below_undoable() {
        let c = cat("drop-chain");
        set(&c, "m1", &[A], 1);
        set(&c, "m2", &[A], -1);
        // Changed behind the history's back, so m2's state check fails on undo.
        c.transaction(|tx| tx.set_flag(&storylight_ingest::location::File::parse(A).unwrap(), 1, Actor::User, SeqId::next())).unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Conflict { .. }), "m2 no longer matches the photo: {out:?}");
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "m1 is intact and must undo: {out:?}");
        assert_eq!(flag_of(&c, A), 0);
    }

    /// #377: a step that fails to apply for any reason (here its collection is not
    /// registered) is dropped like a stale one; it must not stay on top and block
    /// every older step.
    #[test]
    fn a_step_that_errors_is_dropped_and_the_one_below_still_undoes() {
        let c = cat("errors");
        set(&c, "m1", &[A], 1);
        c.transaction(|tx| {
            tx.history_push(&storylight_catalog::NewHistory {
                scope: LIBRARY.into(),
                msg_id: "m2".into(),
                topic: stack::TOPIC.into(),
                actor: "user".into(),
                label: "Stack edit".into(),
                op: r#"{"op":"set_stacks","collection":"C:/nowhere","stacks":[],"remove":[],"ungroup":[]}"#.into(),
                inverse: r#"{"op":"set_stacks","collection":"C:/nowhere","stacks":[],"remove":[],"ungroup":[]}"#.into(),
                prev: "[]".into(),
            })?;
            Ok(())
        })
        .unwrap();
        let out = step(&c, LIBRARY, false, Actor::User).expect("an erroring step is an outcome, not an Err");
        assert!(matches!(out, Outcome::Conflict { .. }), "{out:?}");
        let out = step(&c, LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(out, Outcome::Applied { .. }), "the older step is not blocked: {out:?}");
        assert_eq!(flag_of(&c, A), 0);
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
            tx.set_flag(&storylight_ingest::location::File::parse(A).unwrap(), -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(&storylight_catalog::ChangeKey::photo_text(A), flag::FIELD, "sidecar")
        })
        .unwrap();
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(flag_of(&c, A), -1);
    }

    // --- stack edits ---------------------------------------------------------

    const COLL: &str = "e:/photography/shoot";

    fn files(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A collection with two draft stacks X = {a,b,c} and Y = {d,e}.
    fn two_stacks(name: &str) -> (Catalog, String, String) {
        let c = cat(name);
        c.collection_add(COLL, "Shoot", "import").unwrap();
        c.replace_draft_stacks(
            COLL,
            &[
                storylight_catalog::NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
                storylight_catalog::NewDraftStack { name: None, files: files(&["d.cr3", "e.cr3"]) },
            ],
        )
        .unwrap();
        let p = c.stacks_of(COLL).unwrap();
        (c, p[0].uuid.clone(), p[1].uuid.clone())
    }

    /// (uuid, files, draft) per stack, sorted — the observable stack state.
    fn state(c: &Catalog) -> Vec<(String, Vec<String>, bool)> {
        let mut v: Vec<_> = c.stacks_of(COLL).unwrap().into_iter().map(|p| (p.uuid, p.files, p.draft)).collect();
        v.sort();
        v
    }

    fn edit(c: &Catalog, id: &str, uuid: Option<&str>, images: Option<&[&str]>) -> Option<String> {
        let images = images.map(files);
        stack::update(c, id, COLL, uuid, images.as_deref(), Actor::User).unwrap()
    }

    /// A stack made from the partial results of a first scan takes photos
    /// grouping hasn't handled. Undoing it returns them to that state (no
    /// entry), not to loose, so the next scan still groups them; redo history
    /// them again.
    #[test]
    fn undoing_a_mid_scan_stack_leaves_its_photos_for_the_scan() {
        let c = cat("stack-midscan");
        c.collection_add(COLL, "Shoot", "import").unwrap();
        let new = edit(&c, "m1", None, Some(&["a.cr3", "b.cr3"])).unwrap();
        assert!(c.entered_files(COLL).unwrap().contains("a.cr3"), "stacked: placed");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert!(c.stacks_of(COLL).unwrap().is_empty());
        assert!(c.entered_files(COLL).unwrap().is_empty(), "back to not grouped, so the scan groups them");

        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), [(new, files(&["a.cr3", "b.cr3"]), false)]);
    }

    /// A reorder places the collection's stacks; undo puts back the positions
    /// exactly (never placed again), and redo replays it.
    #[test]
    fn a_reorder_undoes_to_unplaced_and_redoes() {
        use storylight_catalog::Element;
        let (c, x, y) = two_stacks("stack-order");
        let positions = || c.positions_of(COLL).unwrap();
        let unplaced = positions();
        assert!(unplaced.iter().all(|(_, p)| p.is_none()), "nothing placed yet");

        assert!(order::set(&c, "m1", COLL, &[Element::Stack(y.clone()), Element::Stack(x.clone())], Actor::User).unwrap());
        let placed = positions();
        let pos = |u: &str| placed.iter().find(|(e, _)| *e == Element::Stack(u.into())).unwrap().1.unwrap();
        assert!(pos(&y) < pos(&x), "y now comes first");
        assert!(!order::set(&c, "m2", COLL, &[Element::Stack(y.clone()), Element::Stack(x.clone())], Actor::User).unwrap(),
            "the same order again changes nothing");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(positions(), unplaced);
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(positions(), placed);
    }

    /// After a reorder, what the user does in place stays in place: a dissolved stack's
    /// photos take its position, and a stack stacked from loose photos takes theirs,
    /// rather than going to the end.
    #[test]
    fn edits_after_a_reorder_stay_where_they_happen() {
        use storylight_catalog::Element;
        let (c, x, y) = two_stacks("stack-order-inplace");
        order::set(&c, "m1", COLL, &[Element::Stack(y.clone()), Element::Stack(x.clone())], Actor::User).unwrap();
        let pos = |el: Element| c.positions_of(COLL).unwrap().into_iter().find(|(e, _)| *e == el).and_then(|(_, p)| p);
        let x_at = pos(Element::Stack(x.clone())).unwrap();

        edit(&c, "m2", Some(&x), None); // dissolve x
        assert_eq!(pos(Element::Photo("a.cr3".into())), Some(x_at), "a dissolved photo stays where its stack was");
        assert_eq!(
            [pos(Element::Photo("b.cr3".into())), pos(Element::Photo("c.cr3".into()))],
            [Some(x_at + 1), Some(x_at + 2)],
            "...its stack-mates just after it, in the stack's order (no ties)"
        );

        let z = edit(&c, "m3", None, Some(&["a.cr3", "b.cr3"])).unwrap();
        assert_eq!(pos(Element::Stack(z)), Some(x_at), "a stack stacked from those photos stays there too");
        assert!(pos(Element::Stack(y)).unwrap() < x_at, "and the order around it is unchanged");
    }

    /// Dissolving a stack leaves its photos loose: placed, so grouping leaves
    /// them apart (JW, 2026-08-29).
    #[test]
    fn a_dissolve_leaves_its_photos_loose() {
        let (c, x, _y) = two_stacks("stack-dissolve-loose");
        edit(&c, "m1", Some(&x), None);
        let placed = c.entered_files(COLL).unwrap();
        assert!(["a.cr3", "b.cr3", "c.cr3"].iter().all(|f| placed.contains(*f)), "still placed: {placed:?}");
    }

    #[test]
    fn a_merge_undoes_to_both_stacks_with_their_own_ids_and_redoes() {
        let (c, x, _y) = two_stacks("stack-merge");
        let start = state(&c);
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3", "c.cr3", "d.cr3", "e.cr3"]));
        let merged = state(&c);
        assert_eq!(merged.len(), 1);

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), start, "undo restores both stacks, same uuids, still drafts");
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), merged);
    }

    #[test]
    fn a_dissolved_stack_comes_back_as_itself() {
        let (c, x, _y) = two_stacks("stack-dissolve");
        let start = state(&c);
        edit(&c, "m1", Some(&x), None);
        assert_eq!(state(&c).len(), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(state(&c), start);
    }

    #[test]
    fn carving_a_new_stack_undoes_by_removing_it() {
        let (c, _x, _y) = two_stacks("stack-carve");
        let start = state(&c);
        let new = edit(&c, "m1", None, Some(&["b.cr3", "d.cr3"])).unwrap();
        assert!(state(&c).iter().any(|(u, _, _)| *u == new));
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(state(&c), start);
    }

    #[test]
    fn a_recluster_after_an_edit_blocks_its_undo() {
        let (c, x, _y) = two_stacks("stack-recluster");
        // Keep X with one frame fewer, then re-cluster (drafts rebuilt; X is kept).
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3"]));
        c.transaction(|tx| {
            tx.update_stack(Some(&x), Some(&files(&["a.cr3"])), Actor::User, None)?;
            Ok(())
        })
        .unwrap();
        let before_undo = state(&c);
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(state(&c), before_undo, "nothing overwritten");
    }

    #[test]
    fn a_rename_undoes_both_the_grouping_name_and_the_stacks_own_name() {
        let (c, x, _y) = two_stacks("rename");
        let k = format!("{COLL}|a.cr3");
        let stack_name = |c: &Catalog| c.transaction(|tx| Ok(tx.stack_snap(&x)?.unwrap().name)).unwrap();
        let stored = |c: &Catalog| c.transaction(|tx| tx.name_of(name::SCOPE, &k)).unwrap();

        assert!(name::rename(&c, "n1", &k, Some("Sunset"), Actor::User).unwrap());
        assert!(name::rename(&c, "n2", &k, Some("Golden hour"), Actor::User).unwrap());
        assert!(!name::rename(&c, "n3", &k, Some("Golden hour"), Actor::User).unwrap(), "same name = no step");
        assert_eq!((stored(&c), stack_name(&c)), (Some("Golden hour".into()), Some("Golden hour".into())));

        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!((stored(&c), stack_name(&c)), (Some("Sunset".into()), Some("Sunset".into())));
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!((stored(&c), stack_name(&c)), (None, None));
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!(stored(&c), Some("Sunset".into()));
    }

    #[test]
    fn a_rename_made_outside_the_history_blocks_undo() {
        let (c, _x, _y) = two_stacks("rename-conflict");
        let k = format!("{COLL}|a.cr3");
        name::rename(&c, "n1", &k, Some("Sunset"), Actor::User).unwrap();
        c.transaction(|tx| tx.set_name(name::SCOPE, &k, Some("Hand edited"))).unwrap();
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(c.transaction(|tx| tx.name_of(name::SCOPE, &k)).unwrap(), Some("Hand edited".into()));
    }

    #[test]
    fn a_reset_to_drafts_undoes_back_to_every_kept_stack() {
        let (c, x, y) = two_stacks("reset");
        // The user keeps both stacks (a merge of X with one of Y's frames).
        edit(&c, "m1", Some(&x), Some(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"]));
        let curated = state(&c);
        // Reset: every stack goes, the algorithm re-clusters into new drafts.
        let msg = storylight_bus::Message::backend(stack::RESET, serde_json::json!({ "path": COLL }));
        let fresh = |c: &Catalog, _p: &str, _params: Option<&Value>| -> Result<Value, String> {
            c.replace_draft_stacks(
                COLL,
                &[storylight_catalog::NewDraftStack { name: None, files: files(&["a.cr3", "e.cr3"]) }],
            )
            .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        };
        // The two quick steps run on a lane, as they do in the app.
        let c = std::sync::Arc::new(c);
        let bus = storylight_bus::Bus::new();
        let lane_cat = c.clone();
        let _lane = bus.receive_lane(&[stack::RESET_BEGIN, stack::RESET_FINISH], move |m| match m.topic.as_str() {
            stack::RESET_BEGIN => stack::reset_begin(&lane_cat, m),
            _ => stack::reset_finish(&lane_cat, m),
        });
        stack::handle_reset(&bus, &c, &msg, &fresh).unwrap();
        assert!(state(&c).iter().all(|(u, _, _)| *u != x && *u != y), "reset replaced every stack");

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(state(&c), curated, "one undo brings the curated stacks back, same uuids");
    }

    /// Naming a draft keeps it (#321): the name and the promotion are ONE history step. They used to be two requests
    /// (`stack.name.set`, then `stack.set` with the members again), so one Ctrl+Z undid the keep and left the name.
    #[test]
    fn naming_a_draft_keeps_it_with_its_name_in_one_undo_step() {
        let (c, x, _y) = two_stacks("namekeep");
        let key = format!("{COLL}|a.cr3");
        let members = files(&["a.cr3", "b.cr3", "c.cr3"]);
        let named = |c: &Catalog| c.names(name::SCOPE).unwrap().get(&key).cloned();
        let stack_x = |c: &Catalog| c.stacks_of(COLL).unwrap().into_iter().find(|s| s.uuid == x).unwrap();

        stack::update_named(&c, "n1", COLL, Some(&x), Some(&members), Actor::User, Some((&key, Some("Sunset")))).unwrap();
        assert!(!stack_x(&c).draft, "naming kept it");
        assert_eq!(stack_x(&c).name.as_deref(), Some("Sunset"));
        assert_eq!(named(&c).as_deref(), Some("Sunset"));

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert!(stack_x(&c).draft, "one undo: a draft again");
        assert_eq!(stack_x(&c).name, None, "...and without the name");
        assert_eq!(named(&c), None);
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing), "there is no second step");

        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert!(!stack_x(&c).draft && stack_x(&c).name.as_deref() == Some("Sunset") && named(&c).as_deref() == Some("Sunset"), "redo: kept and named again");
    }

    // --- Develop: one history per photo ------------------------------------

    const IMG: &str = "C:/history-test/a.cr3";

    fn dev(v: serde_json::Value) -> serde_json::Map<String, Value> {
        develop::normalize(&v)
    }

    fn stored(c: &Catalog) -> serde_json::Map<String, Value> {
        let j = c.transaction(|tx| tx.develop_params(&storylight_ingest::location::File::parse(IMG).unwrap())).unwrap().unwrap_or_default();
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
        let mut with_profile = stored(&c); // (the first edit also stored the photo's lens choice)
        with_profile.insert("profile".into(), Value::String("Canon EOS R5".into()));
        c.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), &serde_json::to_string(&with_profile).unwrap())).unwrap();

        // The library history knows nothing of it: Develop is its own scope.
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);

        assert!(matches!(undo_img(&c, false), Outcome::Applied { .. }));
        let now = stored(&c);
        assert_eq!(now.get("contrast"), s1.get("contrast"), "contrast undone");
        assert_eq!(now.get("exposure"), s1.get("exposure"), "exposure untouched");
        assert_eq!(now.get("profile"), Some(&Value::String("Canon EOS R5".into())), "profile kept");

        let second = undo_img(&c, false);
        assert!(matches!(second, Outcome::Applied { .. }), "{second:?}");
        assert_eq!(stored(&c).get("exposure"), s0.get("exposure"));
        assert_eq!(undo_img(&c, false), Outcome::Nothing);
        undo_img(&c, true);
        undo_img(&c, true);
        assert_eq!(stored(&c).get("contrast"), s2.get("contrast"));
        assert_eq!(stored(&c).get("profile"), Some(&Value::String("Canon EOS R5".into())));
    }

    /// #791: choosing a colour profile (the look browser's tile, or the dropdown) is ONE undo step: the gesture carries the profile in before and after, an
    /// undo puts the old one back and a redo the new one, and the other settings are left as they are.
    #[test]
    fn a_colour_profile_pick_is_one_undo_step() {
        let c = cat("develop-profile");
        let s0 = dev(serde_json::json!({ "exposure": 0.7 }));
        let s1 = dev(serde_json::json!({ "exposure": 0.7, "profile": "Camera Neutral" }));
        develop::set(&c, "p1", IMG, &s0, &s1, Actor::User).unwrap();
        assert_eq!(stored(&c).get("profile"), Some(&Value::String("Camera Neutral".into())));
        assert!(matches!(undo_img(&c, false), Outcome::Applied { .. }), "the pick is a step");
        let now = stored(&c);
        assert!(now.get("profile").map_or(true, Value::is_null), "undone: the profile is the default again, not {:?}", now.get("profile"));
        assert_eq!(now.get("exposure"), s0.get("exposure"), "the other settings are left alone");
        assert_eq!(undo_img(&c, false), Outcome::Nothing, "and it was one step, not two");
        assert!(matches!(undo_img(&c, true), Outcome::Applied { .. }));
        assert_eq!(stored(&c).get("profile"), Some(&Value::String("Camera Neutral".into())), "redone");
    }

    #[test]
    fn a_setting_changed_since_blocks_its_develop_undo() {
        let c = cat("develop-conflict");
        let s0 = dev(serde_json::json!({}));
        let s1 = dev(serde_json::json!({ "exposure": 0.7 }));
        develop::set(&c, "d1", IMG, &s0, &s1, Actor::User).unwrap();
        // A live save wrote a newer exposure without a gesture (a lost commit).
        let s_other = dev(serde_json::json!({ "exposure": 1.3 }));
        c.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(IMG).unwrap(), &serde_json::to_string(&s_other).unwrap())).unwrap();
        assert!(matches!(undo_img(&c, false), Outcome::Conflict { .. }));
        assert_eq!(stored(&c).get("exposure"), s_other.get("exposure"), "not overwritten");
    }

    #[test]
    fn a_cover_pin_undoes_and_redoes() {
        let (c, _x, _y) = two_stacks("cover");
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

    /// A cover pinned and then changed outside the history is not put back over
    /// the newer pin; a reorder likewise (the state check, one code path).
    #[test]
    fn a_state_change_outside_the_history_is_a_conflict_for_cover_and_order() {
        use storylight_catalog::Element;
        let (c, x, y) = two_stacks("outside-state");
        let f1 = format!("{COLL}/a.cr3");
        cover::set(&c, "c1", COLL, Some(&f1), Actor::User).unwrap();
        c.transaction(|tx| tx.set_cover(COLL, Some(&format!("{COLL}/d.cr3")))).unwrap();
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(c.transaction(|tx| tx.cover_of(COLL)).unwrap(), Some(format!("{COLL}/d.cr3")), "the newer pin stands");

        order::set(&c, "o1", COLL, &[Element::Stack(y.clone()), Element::Stack(x.clone())], Actor::User).unwrap();
        c.transaction(|tx| {
            let coll = tx.collection_row(COLL)?;
            tx.set_positions(coll, &[(Element::Stack(x.clone()), Some(1)), (Element::Stack(y.clone()), Some(2))])
        })
        .unwrap();
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing, "both dead entries are gone");
    }

    /// One history, one step: a change of every kind undoes newest-first back to
    /// the start and redoes oldest-first back to the end.
    #[test]
    fn every_kind_of_change_undoes_and_redoes_through_the_one_step() {
        use storylight_catalog::Element;
        let (c, x, y) = two_stacks("every-kind");
        let k = format!("{COLL}|a.cr3");
        let snapshot = |c: &Catalog| {
            (
                flag_of(c, &format!("{COLL}/a.cr3")),
                state(c),
                c.positions_of(COLL).unwrap(),
                c.transaction(|tx| tx.name_of(name::SCOPE, &k)).unwrap(),
                c.transaction(|tx| tx.cover_of(COLL)).unwrap(),
                c.transaction(|tx| tx.develop_params(&storylight_ingest::location::File::parse(IMG).unwrap())).unwrap(),
            )
        };
        let start = snapshot(&c);
        set(&c, "e1", &[&format!("{COLL}/a.cr3")], 1);
        edit(&c, "e2", Some(&x), Some(&["a.cr3", "b.cr3"]));
        order::set(&c, "e3", COLL, &[Element::Stack(y.clone()), Element::Stack(x.clone())], Actor::User).unwrap();
        name::rename(&c, "e4", &k, Some("Sunset"), Actor::User).unwrap();
        cover::set(&c, "e5", COLL, Some(&format!("{COLL}/d.cr3")), Actor::User).unwrap();
        let end = snapshot(&c);
        assert_ne!(start, end);

        for n in 0..5 {
            let out = step(&c, LIBRARY, false, Actor::User).unwrap();
            assert!(matches!(out, Outcome::Applied { .. }), "undo {n}: {out:?}");
        }
        assert_eq!(snapshot(&c), start, "five undos put everything back");
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);
        for n in 0..5 {
            let out = step(&c, LIBRARY, true, Actor::User).unwrap();
            assert!(matches!(out, Outcome::Applied { .. }), "redo {n}: {out:?}");
        }
        assert_eq!(snapshot(&c), end, "five redos put everything back");
    }

    #[test]
    fn flags_and_stack_edits_share_one_history() {
        let (c, x, _y) = two_stacks("stack-mixed");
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
            tx.set_flag(&storylight_ingest::location::File::parse(A).unwrap(), -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(&storylight_catalog::ChangeKey::photo_text(A), flag::FIELD, "sidecar")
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
        // One folder per test process: a fixed name was shared by copies of the test binary run at once (a loaded sweep ran 8), and two
        // of them opening the same catalog file at once failed the schema migration (#811).
        let d = std::env::temp_dir().join(format!("storylight-history-test-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("catalog.slcat");
        {
            let c = Catalog::open_at(&path, None).unwrap().0;
            set(&c, "m1", &[A], -1);
        }
        let c = Catalog::open_at(&path, None).unwrap().0;
        assert_eq!(c.history_list(LIBRARY, 10).unwrap().len(), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), 0);
        drop(c);
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- #1141: Develop's undo finds a photo's newest change wherever it is recorded ----

    const P: &str = "c:/undo1141/p.cr3";
    const Q: &str = "c:/undo1141/q.cr3";
    const R: &str = "c:/undo1141/r.cr3";

    fn u_cat(name: &str) -> Catalog {
        let c = cat(name);
        for p in [P, Q, R] {
            c.transaction(|tx| tx.set_exif(p, None, None, None, Some(6000), Some(4000))).unwrap(); // the photo is in the catalog
            c.develop_set(p, "{}").unwrap();
        }
        c
    }

    fn send(c: &Catalog, payload: Value) -> Message {
        let msg = Message::backend("develop.set", payload);
        crate::commands::execute(crate::commands::find("develop.set").unwrap(), c, storylight_bus::bus(), &msg).unwrap();
        msg
    }

    fn slider(c: &Catalog, p: &str, from: f64, to: f64) {
        // as the page sends a gesture's end: the whole edit, before and after
        let mut before: Value = c.develop_get(p).unwrap().map(|(j, _)| serde_json::from_str(&j).unwrap()).unwrap_or_else(|| json!({}));
        before["exposure"] = json!(from);
        let mut after = before.clone();
        after["exposure"] = json!(to);
        send(c, json!({ "path": p, "before": before, "after": after }));
    }

    /// What Auto sends: one `develop.set` with `paths`, recorded in the library history.
    fn auto(c: &Catalog, paths: &[&str]) -> Message {
        send(c, json!({ "paths": paths, "settings": { "contrast": 20.0 }, "auto": true }))
    }

    fn value(c: &Catalog, p: &str, key: &str) -> f64 {
        let stored: Value = c.develop_get(p).unwrap().map(|(j, _)| serde_json::from_str(&j).unwrap()).unwrap_or(Value::Null);
        stored.get(key).and_then(Value::as_f64).unwrap_or(0.0)
    }

    fn look(c: &Catalog, p: &str) -> (f64, f64) {
        (value(c, p, "exposure"), value(c, p, "contrast"))
    }

    fn u(c: &Catalog, payload: Value, redo: bool) -> String {
        handle(c, &Message::backend(if redo { REDO } else { UNDO }, payload), redo).unwrap()["status"].as_str().unwrap().to_string()
    }

    fn photo_undo(c: &Catalog, p: &str) -> String {
        u(c, json!({ "image": p }), false)
    }

    fn photo_redo(c: &Catalog, p: &str) -> String {
        u(c, json!({ "image": p }), true)
    }

    fn lib(c: &Catalog) -> String {
        u(c, json!({ "scope": "library" }), false)
    }

    #[test]
    fn develop_undo_takes_back_auto_then_the_slider_before_it_and_redo_returns() {
        let c = u_cat("u-slider-auto");
        slider(&c, P, 0.0, 0.5);
        auto(&c, &[P]);
        assert_eq!(look(&c, P), (0.5, 20.0));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 0.0), "Auto first");
        assert_eq!(photo_undo(&c, P), "applied", "the older slider step is still there");
        assert_eq!(look(&c, P), (0.0, 0.0));
        assert_eq!(photo_undo(&c, P), "nothing");
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 0.0));
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 20.0));
        assert_eq!(photo_redo(&c, P), "nothing");
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 0.0), "and round again");
    }

    #[test]
    fn develop_undo_takes_back_an_added_mask_and_removed_spots() {
        let c = u_cat("u-mask-spots");
        let count = |key: &str| {
            let stored: Value = serde_json::from_str(&c.develop_get(P).unwrap().unwrap().0).unwrap();
            stored.get(key).and_then(Value::as_array).map_or(0, |a| a.len())
        };
        slider(&c, P, 0.0, 0.5);
        send(&c, json!({ "paths": [P], "settings": { "masks": [{ "id": "m1", "name": "Disc", "components": [{ "op": "add", "kind": "radial", "cx": 50.0, "cy": 50.0, "rx": 25.0, "ry": 25.0 }] }] } }));
        send(&c, json!({ "paths": [P], "settings": { "removals": [{ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01, "feather": 20 }] } }));
        assert_eq!((count("masks"), count("removals")), (1, 1));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!((count("masks"), count("removals")), (1, 0));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!((count("masks"), count("removals")), (0, 0));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(value(&c, P, "exposure"), 0.0);
        for n in 1..=3 {
            assert_eq!(photo_redo(&c, P), "applied", "redo {n}");
        }
        assert_eq!((count("masks"), count("removals")), (1, 1));
    }

    #[test]
    fn develop_undo_of_a_run_over_three_photos_puts_back_this_one_only() {
        let c = u_cat("u-three");
        slider(&c, P, 0.0, 0.5);
        auto(&c, &[P, Q, R]);
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!((look(&c, P), look(&c, Q), look(&c, R)), ((0.5, 0.0), (0.0, 20.0), (0.0, 20.0)));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.0, 0.0));
        // the library still holds the run for the other two, and takes them back together
        assert_eq!(lib(&c), "applied");
        assert_eq!((look(&c, P), look(&c, Q), look(&c, R)), ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0)));
        // and this photo's part is still its own to redo, in order
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 0.0));
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 20.0));
    }

    #[test]
    fn develop_undo_of_one_photo_after_another_of_the_same_run() {
        let c = u_cat("u-two-of-three");
        auto(&c, &[P, Q, R]);
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(photo_undo(&c, Q), "applied");
        assert_eq!(photo_undo(&c, R), "applied");
        assert_eq!((look(&c, P), look(&c, Q), look(&c, R)), ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0)));
        assert_eq!(lib(&c), "nothing");
    }

    #[test]
    fn the_library_undo_still_takes_back_a_run_whole() {
        let c = u_cat("u-lib-whole");
        auto(&c, &[P, Q]);
        assert_eq!(lib(&c), "applied");
        assert_eq!((look(&c, P), look(&c, Q)), ((0.0, 0.0), (0.0, 0.0)));
        // Develop's redo brings back this photo's part of it
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!((look(&c, P), look(&c, Q)), ((0.0, 20.0), (0.0, 0.0)));
    }

    /// The order of steps survives a split: the split part is older than the steps already undone above it.
    #[test]
    fn redo_after_a_split_goes_oldest_first_and_no_step_changes_its_id() {
        let c = u_cat("u-order");
        auto(&c, &[P, Q]);
        slider(&c, P, 0.0, 0.5);
        let slider_id = c.history_list(&develop::scope(P), 10).unwrap()[0].id;
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.0, 0.0));
        assert!(c.history_list(&develop::scope(P), 10).unwrap().iter().any(|h| h.id == slider_id && h.undone), "the slider step keeps its id");
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.0, 20.0), "Auto, the older, first");
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 20.0));
    }

    /// The photo's history lists what Develop's undo would take back, the library's part of it too.
    #[test]
    fn a_photos_history_list_includes_the_library_steps_on_it() {
        let c = u_cat("u-list");
        slider(&c, P, 0.0, 0.5);
        auto(&c, &[P, Q]);
        let list = c.history_list(&develop::scope(P), 10).unwrap();
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[0].scope, LIBRARY, "newest first: the run");
        assert!(c.history_list(&develop::scope(R), 10).unwrap().is_empty());
    }

    /// A step made outside the history since is still refused, and only this photo's part is dropped.
    #[test]
    fn a_stale_part_of_a_run_is_dropped_alone() {
        let c = u_cat("u-stale");
        auto(&c, &[P, Q]);
        c.develop_set(P, r#"{"contrast":55.0}"#).unwrap();
        assert_eq!(photo_undo(&c, P), "conflict");
        assert_eq!(value(&c, P, "contrast"), 55.0);
        assert_eq!(lib(&c), "applied");
        assert_eq!(look(&c, Q), (0.0, 0.0), "the other photo's part is whole");
    }

    /// A new change ends a photo's redo, a change recorded in the library as much as one of its own.
    #[test]
    fn a_new_auto_ends_the_photos_redo() {
        let c = u_cat("u-ends-redo");
        slider(&c, P, 0.0, 0.5);
        assert_eq!(photo_undo(&c, P), "applied");
        auto(&c, &[P, Q]);
        assert_eq!(photo_redo(&c, P), "nothing");
        assert_eq!(look(&c, P), (0.0, 20.0));
    }

    /// #1132's late Auto Texture pass is part of the Auto it follows: one Ctrl+Z.
    #[test]
    fn a_late_pass_folds_into_its_auto_step_when_nothing_came_between() {
        let c = u_cat("u-fold");
        let first = auto(&c, &[P, Q]);
        let late = json!({ "paths": [P, Q], "settings": { "clarity": 15.0 }, "auto": true, "fold_into": first.id });
        send(&c, late);
        assert_eq!(c.history_list(LIBRARY, 10).unwrap().len(), 1, "one step");
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!((look(&c, P), value(&c, P, "clarity")), ((0.0, 0.0), 0.0));
        assert_eq!(photo_undo(&c, P), "nothing");
        assert_eq!(photo_redo(&c, P), "applied");
        assert_eq!((value(&c, P, "contrast"), value(&c, P, "clarity")), (20.0, 15.0));
        assert_eq!(lib(&c), "applied");
        assert_eq!((value(&c, Q, "contrast"), value(&c, Q, "clarity")), (0.0, 0.0));
    }

    #[test]
    fn a_late_pass_stays_its_own_step_when_something_came_between() {
        let c = u_cat("u-nofold");
        let first = auto(&c, &[P, Q]);
        slider(&c, P, 0.0, 0.5);
        send(&c, json!({ "paths": [P, Q], "settings": { "clarity": 15.0 }, "auto": true, "fold_into": first.id }));
        assert_eq!(c.history_list(LIBRARY, 10).unwrap().len(), 2);
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!((look(&c, P), value(&c, P, "clarity")), ((0.5, 20.0), 0.0), "the late pass alone");
    }

    /// Rows as v1 wrote them: the library step of an Auto made from Develop, over an older slider step of the photo's own.
    #[test]
    fn steps_v1_stored_undo_in_develop() {
        let c = u_cat("u-v1");
        c.develop_set(P, r#"{"exposure":0.5,"contrast":20.0}"#).unwrap();
        c.transaction(|tx| {
            let key = storylight_catalog::ChangeKey::photo_text(P);
            let row = |scope: String, msg: &str, after: &str, before: &str, prev: &str| storylight_catalog::NewHistory {
                scope,
                msg_id: msg.into(),
                topic: "develop.set".into(),
                actor: "user".into(),
                label: "v1".into(),
                op: format!(r#"{{"op":"batch","ops":[{{"op":"set_develop","path":"{P}","keys":{after}}}]}}"#),
                inverse: format!(r#"{{"op":"batch","ops":[{{"op":"set_develop","path":"{P}","keys":{before}}}]}}"#),
                prev: format!(r#"[{{"key":"{P}","field":"develop","msg":{prev}}}]"#),
            };
            tx.history_push(&row(develop::scope(P), "v1a", r#"{"exposure":0.5}"#, r#"{"exposure":0.0}"#, "null"))?;
            tx.history_push(&row(LIBRARY.into(), "v1b", r#"{"contrast":20.0}"#, r#"{"contrast":0.0}"#, r#""v1a""#))?;
            tx.set_last_change(&key, "develop", "v1b")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.5, 0.0));
        assert_eq!(photo_undo(&c, P), "applied");
        assert_eq!(look(&c, P), (0.0, 0.0));
    }
}

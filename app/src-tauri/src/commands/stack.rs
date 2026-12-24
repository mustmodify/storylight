//! `stack.set` — the one stack-membership edit: merge, carve, drag between
//! stacks, drag out to a new stack, dissolve, and "keep" (a draft promoted by
//! naming). Exclusive membership (`CatalogTx::update_stack`) means all of those
//! are one call.
//!
//! Request payload: `{ "path": <collection>, "uuid"?: <stack>, "images"?:
//! [filenames], "actor"?: "user", "key"?: <grouping key>, "name"?: <text> }` — `uuid` null creates a stack,
//! `images` null deletes it. `key` and `name` together name the grouping in the same step (naming a draft keeps
//! it: one request, one history entry, #321). The reply carries the collection's new stack state, so the sender
//! can render it directly. Every stack edit, including an undo or redo of one,
//! publishes [`CHANGED`] so any screen showing that collection reloads it.
//!
//! For undo, the receiver snapshots every stack the edit can touch — the target
//! plus every stack holding one of the frames — before and after. Undo puts the
//! "before" set back (same uuids, so a dissolved stack comes back as itself);
//! redo puts the "after" set back. Edits by the clustering algorithm are not
//! recorded (JW: auto stacks are not undoable).

use serde_json::{json, Value};
use storylight_bus::{Bus, Message};
use storylight_catalog::{ops, pathkey, Actor, Catalog, CatalogTx, Op, StackKinds, StackSnap};

use super::history;

pub const TOPIC: &str = "stack.set";
/// The facts, one per kind of change to a collection's stacks, each
/// `{ "path": <collection>, "by": <message id>, "cause": "update" | "undo" |
/// "redo" | "order", "uuids": [..] }`.
pub const ADDED: &str = "stack.added";
pub const CHANGED: &str = "stack.changed";
pub const REMOVED: &str = "stack.removed";

/// `read_stacks` lives in the shell (it decorates stacks with stored names), so
/// the receiver is handed it rather than depending on `library_cmds`.
pub fn handle(
    cat: &Catalog,
    msg: &Message,
    read_stacks: &dyn Fn(&Catalog, &str) -> Result<Value, String>,
) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let uuid = msg.payload.get("uuid").and_then(Value::as_str);
    let images: Option<Vec<String>> = match msg.payload.get("images") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|_| "images must be a list of filenames")?),
    };
    let actor = super::actor_of(&msg.payload);
    storylight_bus::timing::size(images.as_ref().map_or(0, |i| i.len()) as u64);
    let key = msg.payload.get("key").and_then(Value::as_str);
    let name = msg.payload.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    let naming = key.zip(name).map(|(k, n)| (k, Some(n)));
    let (new_uuid, kinds) = update_named_with_kinds(cat, &msg.id, path, uuid, images.as_deref(), actor, naming).map_err(|e| e.to_string())?;
    publish(path, &msg.id, "update", &kinds);
    Ok(json!({ "uuid": new_uuid, "groupings": read_stacks(cat, path)? }))
}

/// `stack.reset` — "Reset to drafts": forget every kept stack in a collection and
/// re-cluster from scratch. Payload `{ "path", "params"?, "actor"? }`.
pub const RESET: &str = "stack.reset";

/// Reset is the one stack action that throws away the user's own curation, so
/// it is recorded like any stack edit — the whole collection's stacks before and
/// after — and one Ctrl+Z brings every kept stack back with its own uuid.
///
/// The re-cluster takes seconds, and every command shares one lane (see
/// `commands::init_on`), so the scan must not run on it. Reset is three steps:
/// two quick ones on the lane, one slow one off it. [`RESET_BEGIN`] (on the
/// lane) snapshots the stacks and forgets the kept ones; the scan runs here, on
/// this receiver's own thread, while flags, renames and undo are served as usual;
/// [`RESET_FINISH`] (on the lane) snapshots again and records the history
/// entry. The "before" snapshot is taken in the first step, so what the reset
/// removed is exactly what undo restores.
pub const RESET_BEGIN: &str = "stack.reset.begin";
pub const RESET_FINISH: &str = "stack.reset.finish";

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
    let actor = super::actor_of(&msg.payload);
    let keep_kept = keep_kept_of(&msg.payload);
    let begun = bus.call(Message::backend(RESET_BEGIN, json!({ "path": path, "keep_kept": keep_kept })), LANE_TURN)?;
    let scanned = scan(cat, path, msg.payload.get("params"));
    // Recorded even if the scan failed: the stacks are gone (or, keeping the kept ones, the drafts) either way, and
    // the entry is what lets undo bring them back.
    bus.call(
        Message::backend(
            RESET_FINISH,
            json!({ "path": path, "before": begun["before"], "by": msg.id, "actor": actor, "keep_kept": keep_kept }),
        ),
        LANE_TURN,
    )?;
    // The Similarity slider's value is kept for the collection once the re-cluster has run with it (#304).
    if keep_kept && scanned.is_ok() {
        if let Some(p) = msg.payload.get("params") {
            if let (Some(d), Some(g)) = (p.get("max_distance").and_then(Value::as_u64), p.get("gap_secs").and_then(Value::as_i64)) {
                if let Err(e) = cat.stacking_params_set(path, d as u32, g) {
                    crate::applog::warn("proc", &format!("the Similarity value for {} was not kept: {e}", pathkey::display(path)));
                }
            }
        }
    }
    Ok(json!({ "groupings": scanned? }))
}

/// `keep_kept` on a `stack.reset`: re-cluster only the drafts and leave every kept stack as it is (the Similarity slider, #304).
fn keep_kept_of(payload: &Value) -> bool {
    payload.get("keep_kept").and_then(Value::as_bool).unwrap_or(false)
}

fn all_stacks(tx: &CatalogTx, collection: &str) -> anyhow::Result<Vec<StackSnap>> {
    let coll = tx.collection_row(collection)?;
    snaps(tx, &tx.stack_uuids(coll)?)
}

/// The note a reset leaves while it runs: what it is about to forget (#257).
const PENDING_PREFIX: &str = "stack.reset.pending:";

fn pending_key(collection: &str) -> String {
    format!("{PENDING_PREFIX}{}", pathkey::canon(collection))
}

/// `stack.reset` is refused up front when the collection's folder is not there or cannot be read: the re-cluster
/// could not run, and the kept stacks must not be forgotten for nothing (#257).
pub fn reset_enabled(ctx: &crate::commands::Ctx) -> Result<(), String> {
    match ctx.msg.payload.get("path").and_then(Value::as_str) {
        Some(path) => check_folder(path),
        None => Ok(()), // the missing path is the request's own error
    }
}

pub fn check_folder(path: &str) -> Result<(), String> {
    match std::fs::read_dir(path) {
        Ok(_) => Ok(()),
        Err(_) => Err(format!("Reset to drafts needs the collection's folder, and {} cannot be read: nothing was changed.", pathkey::display(path))),
    }
}

/// Reset, first step (on the lane): the stacks as they are, then forget the kept ones. What is about to be forgotten is
/// written down first, so a quit or a crash before the re-cluster finishes does not lose it ([`recover_resets`]).
pub fn reset_begin(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let collection = pathkey::canon_keep_case(path);
    let before = cat.transaction(|tx| all_stacks(tx, &collection)).map_err(|e| e.to_string())?;
    if keep_kept_of(&msg.payload) {
        // Only drafts change, and the re-cluster replaces them: nothing is forgotten here, so there is no note to recover from.
        return Ok(json!({ "before": before }));
    }
    let note = json!({ "collection": collection, "before": before }).to_string();
    cat.meta_set(&pending_key(&collection), &note).map_err(|e| e.to_string())?;
    if let Err(e) = cat.reset_collection_structure(path, super::name::SCOPE) {
        let _ = cat.meta_take(&pending_key(&collection)); // nothing was forgotten
        return Err(e.to_string());
    }
    Ok(json!({ "before": before }))
}

/// At startup: a reset that was cut off (the app quit or crashed between forgetting the kept stacks and the end of
/// the re-cluster) gets its kept stacks back, as themselves, and the note is cleared. Returns how many were put back.
pub fn recover_resets(cat: &Catalog) -> usize {
    let mut put_back = 0;
    for (key, note) in cat.meta_prefixed(PENDING_PREFIX).unwrap_or_default() {
        let parsed: Option<(String, Vec<StackSnap>)> = serde_json::from_str::<Value>(&note).ok().and_then(|v| {
            let coll = v.get("collection")?.as_str()?.to_string();
            let before: Vec<StackSnap> = serde_json::from_value(v.get("before")?.clone()).ok()?;
            Some((coll, before))
        });
        if let Some((collection, before)) = parsed {
            let restore = Op::SetStacks { collection: collection.clone(), stacks: before, remove: Vec::new(), ungroup: Vec::new() };
            let by = ops::By { actor: Actor::User, seq: storylight_catalog::SeqId::next() };
            match cat.transaction(|tx| restore.apply(tx, &by).map(|_| ())) {
                Ok(()) => {
                    put_back += 1;
                    crate::applog::warn("proc", &format!("a Reset to drafts of {} was cut off: its kept stacks are back", pathkey::display(&collection)));
                }
                Err(e) => {
                    crate::applog::warn("proc", &format!("could not put back the kept stacks of {}: {e}", pathkey::display(&collection)));
                    continue; // the note stays for the next start
                }
            }
        }
        let _ = cat.meta_take(&key);
    }
    put_back
}

/// Reset, last step (on the lane): record what the reset did, as one history
/// entry under the original request's id, and say so.
pub fn reset_finish(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path (the collection) is required")?;
    let by = msg.payload.get("by").and_then(Value::as_str).ok_or("by (the reset's request id) is required")?;
    let before: Vec<StackSnap> =
        serde_json::from_value(msg.payload.get("before").cloned().unwrap_or(Value::Null)).map_err(|e| format!("before: {e}"))?;
    let actor = super::actor_of(&msg.payload);
    let collection = pathkey::canon_keep_case(path);
    let kinds = super::record_change(cat, TOPIC, by, history::LIBRARY, actor, |tx| {
            let after = all_stacks(tx, &collection)?;
            if before == after {
                return Ok((StackKinds::default(), None));
            }
            let kinds = kinds_of(&before, &after);
            let kept = before.iter().filter(|p| !p.draft).count();
            let (forward, inverse) = ops_of(&collection, &before, &after, Vec::new());
            // Undone exactly like a stack edit (the topic is stack.set's): put the "before" stacks back.
            let label = if keep_kept_of(&msg.payload) {
                format!("Similarity changed ({kept} kept stack{} kept)", if kept == 1 { "" } else { "s" })
            } else {
                format!("Reset to drafts ({kept} kept stack{})", if kept == 1 { "" } else { "s" })
            };
            Ok((kinds, Some(super::Recorded { forward, inverse, label })))
        })
        .map_err(|e| e.to_string())?;
    let _ = cat.meta_take(&pending_key(&collection)); // the reset is over: nothing to put back
    publish(path, by, "update", &kinds);
    Ok(Value::Null)
}

/// The facts for a change to a collection's stacks, one per kind that happened:
/// `stack.added`, `stack.removed` and `stack.changed`, each
/// `{ path, by, cause, uuids }`. A change that names no stack (a rename, a
/// reorder) is a `stack.changed` with no uuids, so a screen always hears one.
pub fn publish(path: &str, by: &str, cause: &str, kinds: &StackKinds) {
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

/// Which stacks a change took from `before` to `after` added, changed or removed.
pub fn kinds_of(before: &[StackSnap], after: &[StackSnap]) -> StackKinds {
    let mut k = StackKinds::default();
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
/// nothing, record it in the library history. Returns the stack's uuid (`None`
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

/// [`update`], and which stacks the edit added, changed and removed.
pub fn update_with_kinds(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    uuid: Option<&str>,
    images: Option<&[String]>,
    actor: Actor,
) -> anyhow::Result<(Option<String>, StackKinds)> {
    update_named_with_kinds(cat, msg_id, path, uuid, images, actor, None)
}

/// [`update`] that also names the grouping `(key, name)` in the same step: one transaction, one history entry.
pub fn update_named(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    uuid: Option<&str>,
    images: Option<&[String]>,
    actor: Actor,
    naming: Option<(&str, Option<&str>)>,
) -> anyhow::Result<Option<String>> {
    update_named_with_kinds(cat, msg_id, path, uuid, images, actor, naming).map(|(u, _)| u)
}

/// The sender lists the frames it is shown: a member of the edited stack whose file has gone from the folder is not among them, and
/// stays in the stack (#1157).
fn with_hidden(cat: &Catalog, path: &str, uuid: Option<&str>, images: Option<&[String]>) -> anyhow::Result<Option<Vec<String>>> {
    let Some(images) = images else { return Ok(None) };
    let mut out = images.to_vec();
    let gone = crate::missing::in_dir(cat, path);
    if let (Some(uuid), false, false) = (uuid, images.is_empty(), gone.is_empty()) {
        for stack in cat.stacks_of(path)?.into_iter().filter(|s| s.uuid == uuid) {
            out.extend(stack.files.into_iter().filter(|f| gone.contains(&f.to_lowercase()) && !images.iter().any(|i| i.eq_ignore_ascii_case(f))));
        }
    }
    Ok(Some(out))
}

fn update_named_with_kinds(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    uuid: Option<&str>,
    images: Option<&[String]>,
    actor: Actor,
    naming: Option<(&str, Option<&str>)>,
) -> anyhow::Result<(Option<String>, StackKinds)> {
    let collection = pathkey::canon_keep_case(path);
    let images = with_hidden(cat, path, uuid, images)?;
    let images = images.as_deref();
    super::record_change(cat, TOPIC, msg_id, history::LIBRARY, actor, |tx| {
        let coll = tx.collection_row(&collection)?;
        let mut touched: Vec<String> = uuid.map(|u| vec![u.to_string()]).unwrap_or_default();
        for u in tx.stacks_holding(coll, images.unwrap_or(&[]))? {
            if !touched.contains(&u) {
                touched.push(u);
            }
        }
        let before = snaps(tx, &touched)?;
        let ungrouped = tx.without_entry(coll, images.unwrap_or(&[]))?;
        let result = tx.update_stack(uuid, images, actor, Some(&collection))?;
        if let Some(u) = &result {
            if !touched.contains(u) {
                touched.push(u.clone());
            }
        }
        // The name, in the same transaction: the stored grouping name and the stack's own (the Op's inverse says
        // what both were).
        let named = match naming {
            Some((key, name)) => {
                let stack = result.clone().or_else(|| uuid.map(str::to_string));
                let op = Op::SetName {
                    scope: super::name::SCOPE.into(),
                    key: pathkey::canon_grouping_key(key),
                    name: name.map(str::to_string),
                    stack: stack.map(|u| ops::StackName { uuid: u, name: name.map(str::to_string) }),
                };
                let inverse = op.apply(tx, &ops::By { actor, seq: storylight_catalog::SeqId::next() })?;
                Some((op, inverse))
            }
            None => None,
        };
        let after = snaps(tx, &touched)?;
        let kinds = kinds_of(&before, &after);
        if actor == Actor::Algorithm || (before == after && named.as_ref().map_or(true, |(_, i)| i.is_empty())) {
            return Ok(((result, kinds), None));
        }
        let mut label = label(&before, &after, uuid, images);
        let (mut forward, mut inverse) = ops_of(&collection, &before, &after, ungrouped);
        if let (Some((op, undo)), Some((_, Some(name)))) = (named, naming) {
            forward = Op::Batch { ops: vec![forward, op] };
            // the stacks first: they carry the stack's own name, which the name's undo then finds as the entry left it
            inverse = Op::Batch { ops: vec![inverse, undo] };
            label = format!("Name and keep \"{name}\"");
        }
        Ok(((result, kinds), Some(super::Recorded { forward, inverse, label })))
    })
}

pub use ops::snaps;

/// The Ops for a stack edit that took `before` to `after`. The forward Op puts
/// the stacks as the edit left them and removes the ones it dissolved; the
/// inverse puts `before` back, removes the ones it created, and returns the
/// photos grouping had not handled yet (`ungrouped`) to that state, so the
/// next scan groups them.
pub(super) fn ops_of(collection: &str, before: &[StackSnap], after: &[StackSnap], ungrouped: Vec<String>) -> (Op, Op) {
    let missing = |from: &[StackSnap], other: &[StackSnap]| -> Vec<String> {
        from.iter().filter(|p| !other.iter().any(|o| o.uuid == p.uuid)).map(|p| p.uuid.clone()).collect()
    };
    let forward = Op::SetStacks {
        collection: collection.to_string(),
        stacks: after.to_vec(),
        remove: missing(before, after),
        ungroup: Vec::new(),
    };
    let inverse = Op::SetStacks {
        collection: collection.to_string(),
        stacks: before.to_vec(),
        remove: missing(after, before),
        ungroup: ungrouped,
    };
    (forward, inverse)
}

/// "Merge 3 stacks", "New stack of 4 frames", "Dissolve stack", "Keep stack",
/// "Move 2 frames". A stack's name is added when it has one.
fn label(before: &[StackSnap], after: &[StackSnap], uuid: Option<&str>, images: Option<&[String]>) -> String {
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
        (Some(u), None) => format!("Dissolve stack{}", named(u)),
        (None, Some(f)) => format!("New stack of {}", frames(f.len())),
        (Some(u), Some(f)) => {
            let was = before.iter().find(|p| p.uuid == u);
            if gone > 0 {
                format!("Merge {} stacks{}", gone + 1, named(u))
            } else if was.map_or(false, |p| p.files == f) {
                format!("Keep stack{}", named(u))
            } else {
                let moved = f.iter().filter(|x| !was.map_or(false, |p| p.files.contains(x))).count();
                format!("Move {} into stack{}", frames(moved.max(1)), named(u))
            }
        }
        (None, None) => "Edit stacks".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(tag: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-stack-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    const COLL: &str = "e:/photography/shoot";

    fn files(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A collection folder that exists, registered, with a kept stack of two frames and a draft (#257).
    fn kept_shoot(tag: &str) -> (Catalog, String, String) {
        let c = cat(tag);
        let dir = std::env::temp_dir().join(format!("storylight-stack-reset-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["a", "b", "c", "d"] {
            image::RgbImage::new(4, 4).save(dir.join(format!("{n}.png"))).unwrap();
        }
        let coll = pathkey::canon_keep_case(&dir.to_string_lossy());
        c.collection_add(&coll, "Shoot", "import").unwrap();
        c.replace_draft_stacks(&coll, &[storylight_catalog::NewDraftStack { name: None, files: files(&["a.png", "b.png"]) }, storylight_catalog::NewDraftStack { name: None, files: files(&["c.png", "d.png"]) }]).unwrap();
        let (kept, _) = update_with_kinds(&c, "keep-1", &coll, None, Some(&files(&["a.png", "b.png"])), Actor::User).unwrap();
        (c, coll, kept.expect("a kept stack"))
    }

    fn kept_uuids(c: &Catalog, coll: &str) -> Vec<String> {
        c.stacks_of(coll).unwrap().into_iter().filter(|s| !s.draft).map(|s| s.uuid).collect()
    }

    /// Reset to drafts forgets the kept stacks first and re-clusters after. A quit or a crash between the two lost them
    /// for good (#257): the begin step now leaves a note of what it forgot, and the next start puts the kept stacks back.
    #[test]
    fn a_reset_cut_off_by_a_quit_gives_the_kept_stacks_back_at_the_next_start() {
        let (c, coll, kept) = kept_shoot("cutoff");
        assert_eq!(kept_uuids(&c, &coll), vec![kept.clone()]);
        let msg = Message::backend(RESET_BEGIN, json!({ "path": coll }));
        reset_begin(&c, &msg).unwrap();
        assert!(kept_uuids(&c, &coll).is_empty(), "the reset forgot the kept stack");
        // ... and the app quits here: no scan finished, no RESET_FINISH ...
        assert_eq!(recover_resets(&c), 1, "one reset was cut off");
        assert_eq!(kept_uuids(&c, &coll), vec![kept.clone()], "the kept stack is back, as itself");
        assert_eq!(recover_resets(&c), 0, "and there is nothing more to do");
    }

    /// #304: moving the Similarity slider re-clusters the drafts and keeps every kept stack, as one undo step, and remembers the
    /// value for the collection.
    #[test]
    fn a_reset_that_keeps_the_kept_stacks_replaces_only_the_drafts_in_one_undo_step() {
        let (c, coll, kept) = kept_shoot("keepkept");
        let drafts_before: Vec<String> = c.stacks_of(&coll).unwrap().into_iter().filter(|s| s.draft).map(|s| s.uuid).collect();
        assert_eq!(drafts_before.len(), 1, "c and d are a draft");
        let c = std::sync::Arc::new(c);
        let bus = storylight_bus::Bus::new();
        let lane_cat = c.clone();
        let _lane = bus.receive_lane(&[RESET_BEGIN, RESET_FINISH], move |m| match m.topic.as_str() {
            RESET_BEGIN => reset_begin(&lane_cat, m),
            _ => reset_finish(&lane_cat, m),
        });
        // The new clustering splits c and d apart.
        let coll2 = coll.clone();
        let fresh = move |c: &Catalog, _p: &str, _params: Option<&Value>| -> Result<Value, String> {
            c.replace_draft_stacks(
                &coll2,
                &[
                    storylight_catalog::NewDraftStack { name: None, files: files(&["c.png"]) },
                    storylight_catalog::NewDraftStack { name: None, files: files(&["d.png"]) },
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        };
        let msg = Message::backend(RESET, json!({ "path": coll, "keep_kept": true, "params": { "max_distance": 5, "gap_secs": 120 } }));
        handle_reset(&bus, &c, &msg, &fresh).unwrap();
        assert_eq!(kept_uuids(&c, &coll), vec![kept.clone()], "the kept stack is untouched, same uuid");
        assert_eq!(c.stacks_of(&coll).unwrap().iter().filter(|s| s.draft).count(), 2, "the drafts were re-clustered");
        assert_eq!(c.stacking_params_get(&coll).unwrap(), Some((5, 120)), "the value is kept for the collection");
        assert_eq!(recover_resets(&c), 0, "nothing was forgotten, so nothing is pending");
        // One undo brings the old drafts back and still has the kept stack.
        assert!(matches!(super::history::step(&c, super::history::LIBRARY, false, Actor::User).unwrap(), super::history::Outcome::Applied { .. }));
        let now = c.stacks_of(&coll).unwrap();
        assert_eq!(now.iter().filter(|s| s.draft).count(), 1, "undo: the one draft again");
        assert!(now.iter().any(|s| s.uuid == kept && !s.draft));
    }

    #[test]
    fn a_collection_with_no_chosen_similarity_has_none_and_an_unregistered_one_keeps_nothing() {
        let (c, coll, _kept) = kept_shoot("simdefault");
        assert_eq!(c.stacking_params_get(&coll).unwrap(), None, "none chosen: the default applies");
        c.stacking_params_set("C:/not/registered", 9, 60).unwrap();
        assert_eq!(c.stacking_params_get("C:/not/registered").unwrap(), None);
        c.stacking_params_set(&coll, 20, 90).unwrap();
        assert_eq!(c.stacking_params_get(&coll).unwrap(), Some((20, 90)));
    }

    #[test]
    fn a_reset_that_finished_leaves_nothing_to_recover() {
        let (c, coll, _kept) = kept_shoot("finished");
        let begun = reset_begin(&c, &Message::backend(RESET_BEGIN, json!({ "path": coll }))).unwrap();
        reset_finish(&c, &Message::backend(RESET_FINISH, json!({ "path": coll, "before": begun["before"], "by": "reset-1", "actor": "user" }))).unwrap();
        assert_eq!(recover_resets(&c), 0, "a finished reset is not undone at the next start");
        assert!(kept_uuids(&c, &coll).is_empty(), "the reset stands");
    }

    #[test]
    fn a_reset_of_a_folder_that_is_gone_is_refused_and_forgets_nothing() {
        let (c, coll, kept) = kept_shoot("gone");
        assert!(check_folder(&coll).is_ok(), "a folder that is there passes");
        std::fs::remove_dir_all(&coll).unwrap();
        let err = check_folder(&coll).unwrap_err();
        assert!(err.contains("folder") && err.contains("nothing was changed"), "{err}");
        // the command is refused by `enabled` before its steps run: the kept stack is still there and nothing is pending
        assert_eq!(kept_uuids(&c, &coll), vec![kept], "nothing was forgotten");
        assert_eq!(recover_resets(&c), 0);
    }

    /// An edit says which stacks it added, changed and removed, so a screen
    /// showing a stack can tell a new stack from a dissolved one.
    #[test]
    fn an_edit_reports_which_stacks_it_added_changed_and_removed() {
        let c = cat("kinds");
        c.collection_add(COLL, "Shoot", "import").unwrap();
        c.replace_draft_stacks(
            COLL,
            &[
                storylight_catalog::NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) },
                storylight_catalog::NewDraftStack { name: None, files: files(&["c.cr3", "d.cr3"]) },
            ],
        )
        .unwrap();
        let stacks = c.stacks_of(COLL).unwrap();
        let (x, y) = (stacks[0].uuid.clone(), stacks[1].uuid.clone());

        // A new stack from one frame of each: it is added, both sources shrink.
        let (new, k) = update_with_kinds(&c, "m1", COLL, None, Some(&files(&["a.cr3", "c.cr3"])), Actor::User).unwrap();
        let new = new.unwrap();
        assert_eq!(k.added, vec![new.clone()]);
        let mut changed = k.changed.clone();
        changed.sort();
        let mut want = vec![x.clone(), y.clone()];
        want.sort();
        assert_eq!(changed, want, "the stacks the frames came from changed");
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

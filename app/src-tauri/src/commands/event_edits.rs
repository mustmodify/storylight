//! The Import screen's choices about events, as command rows (#1048 4d): merge events, split one at a frame, reset an event's merges and splits, and point an import
//! record at a folder that has moved. The page used to call four Tauri commands; each answers the card's events as they now group (`{ groups }`), except the relink.
//!
//! * `ingest.event.merge.run { root, volume_id, keys }`, `ingest.event.split.run { root, volume_id, key, filename }`, `ingest.event.edits.reset { root, volume_id, key }`:
//!   change the stored merge sets and splits as ONE library history step (label "Merge events", "Split an event", "Reset an event's merges and splits"). The step's
//!   inverse is [`Op::SetEventEdits`] holding what was there before, so undo puts back the same lists in the same order. The card is then scanned again for the answer.
//! * `ingest.event.folder.set { key, new_path }`: the import record, its collection and every row keyed by its paths move together (`relink_import`). No history step.
//!
//! Where each runs: all four are OFF the command lane (they read the disk: the card scan, the folder check) and send the lane ONE quick step for the write
//! ([`EDITS_WRITE`], [`RELINK_WRITE`]; not commands): reads off the lane, writes on it.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::By, Actor, Catalog, Op, SeqId};
use storylight_ingest as ing;

use super::{history, Ctx, Run};

pub const MERGE: &str = "ingest.event.merge.run";
pub const SPLIT: &str = "ingest.event.split.run";
pub const RESET: &str = "ingest.event.edits.reset";
/// The id of the newest step of the Import screen made for one source (the card or folder key): what its Ctrl+Z (or Ctrl+Y, `redo`) means (#1057).
pub const STEP_GET: &str = "ingest.event.step.get";

pub const FOLDER_SET: &str = "ingest.event.folder.set";
/// The catalog half of the three edits, served on the command lane: `{ scope, merges, splits, label, topic, actor }`.
pub const EDITS_WRITE: &str = "ingest.edits.write";
/// The catalog half of the relink, served on the command lane: `{ key, new_path }`.
pub const RELINK_WRITE: &str = "ingest.relink.write";

/// The fact an undo or a redo of an event edit makes true: the Import screen reads the card again.
pub const CHANGED: &str = "ingest.event.edits.changed";

pub fn publish_changed(scope: &str) {
    crate::bus_bridge::publish(CHANGED, json!({ "scope": scope }));
}

const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

fn text<'a>(c: &'a Ctx, key: &str) -> Result<&'a str, String> {
    c.msg.payload.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} is required"))
}

/// `EDITS_WRITE`: store the new lists and record the step (nothing is recorded when they are the lists already there).
pub fn edits_write(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let p = &m.payload;
    let scope = p.get("scope").and_then(Value::as_str).ok_or("scope is required")?.to_string();
    let merges: Vec<Vec<String>> = serde_json::from_value(p.get("merges").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    let splits: Vec<(String, String)> = serde_json::from_value(p.get("splits").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    let label = p.get("label").and_then(Value::as_str).unwrap_or("Change events").to_string();
    let topic = p.get("topic").and_then(Value::as_str).unwrap_or(MERGE).to_string();
    let actor = super::actor_of(p);
    let source = p.get("source").and_then(Value::as_str).unwrap_or_default().to_string();
    let op = Op::SetEventEdits { scope, merges, splits, source };
    let recorded = super::record_change(cat, &topic, &m.id, history::IMPORT, actor, |tx| {
        let (forward, inverse) = op.apply_recorded(tx, &By { actor, seq: SeqId::next() })?;
        if inverse.is_empty() {
            return Ok((false, None));
        }
        Ok((true, Some(super::Recorded { forward, inverse, label })))
    })
    .map_err(|e| e.to_string())?;
    // The id of the step just recorded, for the sender's own undo guard (#379): this runs on the lane, so nothing is recorded between the write and this read.
    let step = if recorded { cat.history_list(history::IMPORT, 1).map_err(|e| e.to_string())?.first().map(|e| e.id) } else { None };
    Ok(json!({ "step": step }))
}

/// Read the stored lists (a read, off the lane), let `change` make the new ones, send the lane the write, then scan the card for the answer. Two of these at once could
/// interleave their read and write and lose one, so the lists are held across the read and the write ([`crate::ingest_cmds::EVENT_EDITS`]).
fn edit(c: &Ctx, label: &str, change: impl FnOnce(&mut Vec<Vec<String>>, &mut Vec<(String, String)>)) -> Result<Run, String> {
    let (root, volume_id) = (text(c, "root")?, text(c, "volume_id")?);
    let step;
    {
        let _held = crate::ingest_cmds::EVENT_EDITS.lock().unwrap_or_else(|e| e.into_inner());
        let scope = crate::ingest_cmds::SCOPE;
        let mut merges = c.cat.merges(scope).map_err(|e| e.to_string())?;
        let mut splits = c.cat.splits(scope).map_err(|e| e.to_string())?;
        change(&mut merges, &mut splits);
        let mut payload = json!({ "scope": scope, "merges": merges, "splits": splits, "label": label, "topic": c.msg.topic, "source": volume_id });
        if let Some(a) = c.msg.payload.get("actor") {
            payload["actor"] = a.clone();
        }
        step = c.bus.call(Message::backend(EDITS_WRITE, payload), LANE_TURN)?.get("step").cloned().unwrap_or(Value::Null);
    }
    let groups = crate::ingest_cmds::ingest_scan_now(c.cat, root, volume_id)?;
    Ok(Run::Done(json!({ "groups": groups, "step": step })))
}

pub fn merge_run(c: &Ctx) -> Result<Run, String> {
    let keys: Vec<String> = c.msg.payload.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if keys.len() < 2 {
        return Err("keys is required: the events to merge (two or more)".into());
    }
    edit(c, "Merge events", |merges, _| ing::record_merge(merges, &keys))
}

pub fn split_run(c: &Ctx) -> Result<Run, String> {
    let (key, filename) = (text(c, "key")?.to_string(), text(c, "filename")?.to_string());
    edit(c, "Split an event", |merges, splits| ing::record_split(merges, splits, &key, &filename))
}

pub fn edits_reset(c: &Ctx) -> Result<Run, String> {
    let key = text(c, "key")?.to_string();
    edit(c, "Reset an event's merges and splits", |merges, splits| ing::forget_edits(merges, splits, &key))
}

/// `RELINK_WRITE`.
pub fn relink_write(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let get = |k: &str| m.payload.get(k).and_then(Value::as_str).ok_or(format!("{k} is required"));
    cat.relink_import(get("key")?, get("new_path")?).map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

/// `ingest.event.step.get { volume_id, redo? }`: the id of the newest step made for this source that Ctrl+Z would undo (the newest applied), or for `redo` the one Ctrl+Y
/// would redo (the earliest undone, as the history redoes); `null` when this source has none. The Import screen sends it back as `expected`, so a newer edit made for another
/// source is never undone from this one (#379).
pub fn step_get(c: &Ctx) -> Result<Run, String> {
    let volume_id = text(c, "volume_id")?;
    let redo = c.msg.payload.get("redo").and_then(Value::as_bool).unwrap_or(false);
    let entries = c.cat.history_list(history::IMPORT, 500).map_err(|e| e.to_string())?; // newest first
    let mine = |e: &&storylight_catalog::HistoryEntry| matches!(&e.op, Op::SetEventEdits { source, .. } if source == volume_id);
    let step = if redo { entries.iter().filter(|e| e.undone).filter(mine).last() } else { entries.iter().filter(|e| !e.undone).find(mine) };
    Ok(Run::Done(json!({ "step": step.map(|e| e.id) })))
}

/// `ingest.event.folder.set`: the folder is checked (a disk read), then the write goes to the lane.
pub fn folder_set(c: &Ctx) -> Result<Run, String> {
    let (key, new_path) = (text(c, "key")?, text(c, "new_path")?);
    let p = std::path::PathBuf::from(new_path);
    if !p.is_dir() {
        return Err(format!("Not a folder: {new_path}"));
    }
    // A folder on this event's own card is not a place photos are kept: pointing the record there would make the card's files look like their own copies.
    // (Any other drive is fine, even one that holds an old DCIM folder.)
    if let Some(card) = ing::card_dcim_for_volume(key.split('|').next().unwrap_or_default()) {
        if ing::on_card_volume(&p, &[card]) {
            return Err(format!("{new_path} is on the card this event came from; choose a folder on your library drive."));
        }
    }
    c.bus.call(Message::backend(RELINK_WRITE, c.msg.payload.clone()), LANE_TURN)?;
    Ok(Run::Done(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{find, Store, Undo};
    use std::sync::Arc;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(20);

    /// The fact `ingest.event.edits.changed` is published on the process-wide bus, which every test in this binary shares: a test that counts it (or undoes a step, which
    /// publishes it) takes this lock, so another test's undo cannot land in its count (a full filtered run once counted 3 for 1, #1057).
    static FACT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        FACT.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lanes(name: &str) -> (&'static storylight_bus::Bus, Arc<Catalog>, Vec<storylight_bus::Receiver>, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("sl-event-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("card")).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let rx = crate::commands::init_on(bus, cat.clone());
        (bus, cat, rx, d)
    }

    fn ask(bus: &storylight_bus::Bus, topic: &str, payload: Value) -> Result<Value, String> {
        bus.call(Message::backend(topic, payload), WAIT)
    }

    /// #1048 4d: the four choices are command rows off the lane, no tool of their own; the three edits are one undoable library step each, and the write is a lane step.
    #[test]
    fn the_event_choices_are_rows_off_the_lane_and_the_edits_are_undoable() {
        for (id, undo) in [(MERGE, Undo::Undoable), (SPLIT, Undo::Undoable), (RESET, Undo::Undoable), (FOLDER_SET, Undo::Not)] {
            let spec = find(id).unwrap_or_else(|| panic!("{id} is a row"));
            assert!(spec.mcp.is_none() && spec.effects.undo == undo, "{id}: not an agent tool, undo {:?}", spec.effects.undo);
            assert!(spec.effects.writes.contains(&Store::Catalog), "{id} writes the catalog");
            assert!(crate::commands::list::OFF_LANE.contains(&id), "{id} runs off the lane");
        }
        for step in [EDITS_WRITE, RELINK_WRITE] {
            assert!(find(step).is_none() && !crate::commands::list::OFF_LANE.contains(&step), "{step} is a lane step, not a command");
        }
    }

    /// A merge, a split and a reset each leave one step; the reset's undo restores the merges and splits exactly; undoing the steps in turn walks back to nothing.
    #[test]
    fn merge_split_and_reset_are_steps_and_undo_restores_the_lists_exactly() {
        let _one = one_at_a_time();
        let (bus, cat, _rx, d) = lanes("steps");
        let card = d.join("card").to_string_lossy().into_owned();
        let base = json!({ "root": card, "volume_id": "vol" });
        let with = |extra: Value| {
            let mut p = base.clone();
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            p
        };
        ask(bus, MERGE, with(json!({ "keys": ["a", "b"] }))).unwrap();
        ask(bus, MERGE, with(json!({ "keys": ["x", "y", "z"] }))).unwrap();
        ask(bus, SPLIT, with(json!({ "key": "q", "filename": "IMG_2.CR3" }))).unwrap();
        ask(bus, SPLIT, with(json!({ "key": "w", "filename": "IMG_9.CR3" }))).unwrap();
        let (merges, splits) = (cat.merges("event").unwrap(), cat.splits("event").unwrap());
        assert_eq!((merges.len(), splits.len()), (2, 2), "{merges:?} {splits:?}");
        assert_eq!(cat.history_list("import", 20).unwrap().len(), 4, "one step each");
        let r = ask(bus, RESET, with(json!({ "key": "x" }))).unwrap();
        assert!(r["groups"].is_array(), "the answer is the card's events: {r}");
        assert_eq!(cat.merges("event").unwrap(), vec![vec!["a".to_string(), "b".to_string()]], "x's merge went and a's stayed");
        assert_eq!(cat.splits("event").unwrap(), splits, "the splits were not involved");
        assert_eq!(cat.history_list("import", 20).unwrap().len(), 5);
        let (seen, _watch) = {
            let seen = Arc::new(std::sync::Mutex::new(0usize));
            let s = seen.clone();
            (seen, storylight_bus::bus().subscribe(storylight_bus::Filter::exact(CHANGED), move |_| *s.lock().unwrap() += 1))
        };
        let u = ask(bus, "history.undo", json!({ "scope": "import" })).unwrap();
        assert_eq!(u["status"], "applied", "{u}");
        // the bus delivers on its own thread: wait for the fact itself, not for an idle moment
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while *seen.lock().unwrap() == 0 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*seen.lock().unwrap(), 1, "the undo published the fact the Import screen repaints on");
        assert_eq!((cat.merges("event").unwrap(), cat.splits("event").unwrap()), (merges, splits), "undoing the reset puts back exactly what was there, in order");
        // a reset that finds nothing to forget records nothing
        let n = cat.history_list("import", 50).unwrap().len();
        ask(bus, RESET, with(json!({ "key": "nothing-here" }))).unwrap();
        assert_eq!(cat.history_list("import", 50).unwrap().len(), n, "no step for a change of nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1057 (Tech Lead 4232): the Import screen's edits are the 'import' history: the library's Ctrl+Z never reaches them, the Import screen's undoes and redoes them,
    /// and an import that cannot start (merge, then undo) leaves nothing to undo.
    #[test]
    fn the_import_screens_edits_have_their_own_history() {
        let _one = one_at_a_time();
        let (bus, cat, _rx, d) = lanes("scope");
        let card = d.join("card").to_string_lossy().into_owned();
        let first = ask(bus, MERGE, json!({ "root": card, "volume_id": "vol", "keys": ["a", "b"] })).unwrap();
        assert_eq!(first["step"].as_i64(), cat.history_list("import", 20).unwrap().first().map(|e| e.id), "the merge answers the id of the step it recorded: {first}");
        assert_eq!(cat.history_list("library", 20).unwrap().len(), 0, "the library history has no Import step");
        assert_eq!(cat.history_list("import", 20).unwrap().len(), 1);
        let top = || cat.history_list("import", 20).unwrap().first().map(|e| e.id);
        let again_merge = ask(bus, MERGE, json!({ "root": card, "volume_id": "vol", "keys": ["a", "b"] })).unwrap();
        assert!(again_merge["step"].is_null(), "a merge that changed nothing recorded no step and says so: {again_merge}");
        let lib = ask(bus, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(lib["status"], "nothing", "the library's Ctrl+Z finds nothing to undo: {lib}");
        assert_eq!(cat.merges("event").unwrap().len(), 1, "the merge is still there");
        // another edit lands between the merge and a refusal: the guard names the step the sender means, so the undo does not reverse the wrong one
        ask(bus, SPLIT, json!({ "root": card, "volume_id": "vol", "key": "c", "filename": "IMG_3.CR3" })).unwrap();
        let stale = ask(bus, "history.undo", json!({ "scope": "import", "expected": first["step"] })).unwrap();
        assert_eq!(stale["status"], "stale", "{stale}");
        assert!((cat.merges("event").unwrap().len(), cat.splits("event").unwrap().len()) == (1, 1), "a stale undo leaves both the merge and the split");
        assert_eq!(top().is_some(), true);
        let _ = ask(bus, "history.undo", json!({ "scope": "import" })).unwrap(); // the split, by hand
        assert!(cat.splits("event").unwrap().is_empty());
        let u = ask(bus, "history.undo", json!({ "scope": "import", "expected": first["step"] })).unwrap();
        assert_eq!(u["status"], "applied", "{u}");
        assert!(cat.merges("event").unwrap().is_empty(), "the Import screen's Ctrl+Z undid it");
        let again = ask(bus, "history.undo", json!({ "scope": "import" })).unwrap();
        assert_eq!(again["status"], "nothing", "an import that cannot start, after its undo, leaves nothing to undo: {again}");
        let r = ask(bus, "history.redo", json!({ "scope": "import" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
        assert_eq!(cat.merges("event").unwrap().len(), 1, "Ctrl+Y brought the merge back");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1057 (Tech Lead 4292): each step carries the card it was made for. Card B's Ctrl+Z never undoes card A's merge: B has no step of its own, and a newer step of
    /// another card makes the guarded undo `stale`.
    #[test]
    fn a_card_finds_only_its_own_steps_and_never_undoes_another_cards() {
        let _one = one_at_a_time();
        let (bus, cat, _rx, d) = lanes("source");
        let card = d.join("card").to_string_lossy().into_owned();
        let step = |vol: &str, redo: bool| ask(bus, STEP_GET, json!({ "volume_id": vol, "redo": redo })).unwrap()["step"].as_i64();
        assert!(find(STEP_GET).is_some() && crate::commands::list::OFF_LANE.contains(&STEP_GET), "a read row off the lane");
        let a = ask(bus, MERGE, json!({ "root": card, "volume_id": "vA", "keys": ["a1", "a2"] })).unwrap()["step"].as_i64().unwrap();
        assert_eq!(step("vA", false), Some(a));
        assert_eq!(step("vB", false), None, "card B has no step: its Ctrl+Z has nothing to undo, and A's merge stays");
        let b = ask(bus, SPLIT, json!({ "root": card, "volume_id": "vB", "key": "b1", "filename": "IMG_1.CR3" })).unwrap()["step"].as_i64().unwrap();
        assert_eq!((step("vA", false), step("vB", false)), (Some(a), Some(b)), "each card finds its own");
        // card A's Ctrl+Z, with B's step newer: guarded by A's id it is stale, and neither edit is touched
        let stale = ask(bus, "history.undo", json!({ "scope": "import", "expected": a })).unwrap();
        assert_eq!(stale["status"], "stale", "{stale}");
        assert_eq!((cat.merges("event").unwrap().len(), cat.splits("event").unwrap().len()), (1, 1));
        // card B undoes its own step; then A's is the newest and A's Ctrl+Z works; redo finds the card's own undone step
        assert_eq!(ask(bus, "history.undo", json!({ "scope": "import", "expected": b })).unwrap()["status"], "applied");
        assert_eq!((step("vB", false), step("vB", true)), (None, Some(b)));
        assert_eq!(step("vA", true), None, "A has nothing undone to redo");
        assert_eq!(ask(bus, "history.undo", json!({ "scope": "import", "expected": a })).unwrap()["status"], "applied");
        assert!(cat.merges("event").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_relink_to_something_that_is_not_a_folder_is_refused_before_the_lane() {
        let (bus, _cat, _rx, d) = lanes("relink");
        let e = ask(bus, FOLDER_SET, json!({ "key": "vol|2026", "new_path": d.join("nope").to_string_lossy() })).unwrap_err();
        assert!(e.starts_with("Not a folder"), "{e}");
        assert!(ask(bus, FOLDER_SET, json!({ "key": "vol|2026" })).unwrap_err().contains("new_path is required"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

//! `develop/set` — one Develop gesture on one photo (a slider drag, a click, a
//! crop drag, a group Reset), recorded in that photo's own history.
//!
//! JW (2026-08-23): one history per image for Develop, kept across restarts
//! (this absorbs TODO #81). The UI still saves live during a drag with the
//! debounced `develop_save`; at the end of each gesture it sends this request
//! with the state before and after. The receiver writes the "after" edit and
//! records **only the settings that gesture changed**. Undo puts back just
//! those, and checks just those — so changing the colour profile (saved
//! without an undo step) or another group never blocks an undo or gets
//! reverted by one.
//!
//! Request payload: `{ "path", "before": {edit}, "after": {edit}, "actor"? }`.
//! Every change, including an undo or redo, publishes [`CHANGED`]
//! `{ path, edit }` with the photo's whole edit, which Develop applies.

use serde_json::{json, Map, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, NewHistory};

use super::flag;

pub const TOPIC: &str = "develop/set";
pub const CHANGED: &str = "develop/changed";
/// The `last_change` field Develop edits are checked under (per photo path).
pub const FIELD: &str = "develop";

/// A photo's own history scope.
pub fn scope(path: &str) -> String {
    format!("image:{}", pathkey::canon(path))
}

/// What the history stores for one gesture: the settings it changed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DevelopStep {
    pub path: String,
    pub before: Map<String, Value>,
    pub after: Map<String, Value>,
    pub prev_msg: Option<String>,
}

/// An edit as the catalog stores it: through `DevelopEdit`, so defaults are
/// filled and every number has been through the same f32 rounding. Comparing
/// two edits only makes sense in this form.
pub fn normalize(v: &Value) -> Map<String, Value> {
    let e: crate::DevelopEdit = serde_json::from_value(v.clone()).unwrap_or_default();
    match serde_json::to_value(e) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

pub fn publish_changed(path: &str, edit: &Map<String, Value>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "edit": edit }));
}

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let before = normalize(msg.payload.get("before").unwrap_or(&Value::Null));
    let after = normalize(msg.payload.get("after").unwrap_or(&Value::Null));
    let actor = flag::actor_of(&msg.payload);
    let keys = set(cat, &msg.id, path, &before, &after, actor).map_err(|e| e.to_string())?;
    Ok(json!({ "path": path, "changed": keys }))
}

/// Write the "after" edit and record the keys that differ from "before".
/// Returns those keys (empty = nothing to record).
pub fn set(
    cat: &Catalog,
    msg_id: &str,
    path: &str,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    actor: Actor,
) -> anyhow::Result<Vec<String>> {
    let keys: Vec<String> = after.keys().filter(|k| before.get(*k) != after.get(*k)).cloned().collect();
    cat.transaction(|tx| {
        tx.develop_write(path, &serde_json::to_string(after)?)?;
        if keys.is_empty() {
            return Ok(());
        }
        let prev_msg = tx.last_change(path, FIELD)?;
        tx.set_last_change(path, FIELD, msg_id)?;
        let pick = |m: &Map<String, Value>| -> Map<String, Value> {
            keys.iter().filter_map(|k| m.get(k).map(|v| (k.clone(), v.clone()))).collect()
        };
        let step = DevelopStep { path: pathkey::canon(path), before: pick(before), after: pick(after), prev_msg };
        tx.history_push(&NewHistory {
            scope: scope(path),
            msg_id: msg_id.into(),
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label: label(&keys),
            changes: serde_json::to_string(&step)?,
        })?;
        Ok(())
    })?;
    Ok(keys)
}

/// "Exposure", "Exposure, Contrast", "Exposure, Contrast + 3 more".
fn label(keys: &[String]) -> String {
    let nice = |k: &str| {
        let mut s = k.replace('_', " ");
        if let Some(c) = s.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        s
    };
    let shown: Vec<String> = keys.iter().take(2).map(|k| nice(k)).collect();
    match keys.len() {
        0 => "Develop edit".into(),
        1 | 2 => shown.join(", "),
        n => format!("{} + {} more", shown.join(", "), n - 2),
    }
}

/// Apply one step back (undo) or forward (redo) inside a history transaction.
/// Returns the photo's whole edit afterwards, or `Err(conflict_keys)` when a
/// setting this step owns was changed since (JW's message-id check, plus the
/// values themselves).
pub fn step(
    tx: &storylight_catalog::CatalogTx,
    entry_msg: &str,
    s: &DevelopStep,
    redo: bool,
) -> anyhow::Result<Result<Map<String, Value>, Vec<String>>> {
    let (expect_msg, expect, to) = if redo {
        (s.prev_msg.clone(), &s.before, &s.after)
    } else {
        (Some(entry_msg.to_string()), &s.after, &s.before)
    };
    let mut current = match tx.develop_params(&s.path)? {
        Some(j) => normalize(&serde_json::from_str::<Value>(&j).unwrap_or(Value::Null)),
        None => normalize(&Value::Null),
    };
    let mut stale: Vec<String> = expect.iter().filter(|(k, v)| current.get(*k) != Some(*v)).map(|(k, _)| k.clone()).collect();
    if tx.last_change(&s.path, FIELD)? != expect_msg && stale.is_empty() {
        stale.push("(changed since)".into());
    }
    if !stale.is_empty() {
        return Ok(Err(stale));
    }
    for (k, v) in to {
        current.insert(k.clone(), v.clone());
    }
    tx.develop_write(&s.path, &serde_json::to_string(&current)?)?;
    match (redo, &s.prev_msg) {
        (true, _) => tx.set_last_change(&s.path, FIELD, entry_msg)?,
        (false, Some(prev)) => tx.set_last_change(&s.path, FIELD, prev)?,
        (false, None) => tx.clear_last_change(&s.path, FIELD)?,
    }
    Ok(Ok(current))
}

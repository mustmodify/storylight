//! `flag/set` — set or clear the pick/reject flag on photos.
//!
//! Request payload: `{ "paths": [..], "flag": 1 | -1 | 0, "actor"?: "user" |
//! "assistant", "seq"?: "<guid>" }`. The reply lists what actually changed.
//! Every flag change, whatever caused it (this request, an undo, a redo),
//! publishes [`CHANGED`] so any screen showing those photos repaints.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, NewHistory, SeqId};

use super::history;

pub const TOPIC: &str = "flag/set";
/// The fact: `{ "changes": [{path, before, after}], "by": <message id>, "actor" }`.
pub const CHANGED: &str = "flag/changed";
/// The `last_change` field flags are checked under.
pub const FIELD: &str = "flag";

/// One photo's flag change. `path` is canonical (the UI's flag-map key).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Change {
    pub path: String,
    pub before: i8,
    pub after: i8,
}

/// A change as the history stores it: plus the id of the message that last
/// changed this photo's flag *before* this one (`None` if none did). Undo puts
/// that id back, so after undoing the newest of several changes to one photo
/// the photo again names the one below it, and that one can be undone next.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Recorded {
    #[serde(flatten)]
    pub change: Change,
    #[serde(default)]
    pub prev_msg: Option<String>,
}

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    let flag = msg
        .payload
        .get("flag")
        .and_then(Value::as_i64)
        .ok_or("flag is required (1 pick, -1 reject, 0 clear)")?
        .clamp(-1, 1) as i8;
    let actor = actor_of(&msg.payload);
    let seq = SeqId::or_new(msg.payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));

    let t0 = std::time::Instant::now();
    let changes = set(cat, &msg.id, &paths, flag, actor, seq).map_err(|e| e.to_string())?;
    publish_changed(&changes, &msg.id, actor);
    // Culling sends this per keystroke — it must stay single-digit ms, and the
    // log stays quiet unless it doesn't.
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 20.0 {
        crate::applog::perf("flag/set", ms, 20.0);
    }
    Ok(json!({ "changes": changes, "count": changes.len(), "flag": flag, "actor": actor, "seq": seq.to_string() }))
}

/// Apply the flag to every path that doesn't already have it, in one
/// transaction (a rubber-band flag of 40 frames is one commit, all-or-nothing),
/// and record the change in the library history. Photos already at `flag` are
/// left alone, so pressing P on a pick records nothing to undo.
pub fn set(
    cat: &Catalog,
    msg_id: &str,
    paths: &[String],
    flag: i8,
    actor: Actor,
    seq: SeqId,
) -> anyhow::Result<Vec<Change>> {
    cat.transaction(|tx| {
        let mut recorded: Vec<Recorded> = Vec::new();
        for p in paths {
            let key = pathkey::canon(p);
            if recorded.iter().any(|r| r.change.path == key) {
                continue;
            }
            let before = tx.flag_of(&key)?;
            if before == flag {
                continue;
            }
            let prev_msg = tx.last_change(&key, FIELD)?;
            tx.set_flag(&key, flag, actor, seq)?;
            tx.set_last_change(&key, FIELD, msg_id)?;
            recorded.push(Recorded { change: Change { path: key, before, after: flag }, prev_msg });
        }
        let changes: Vec<Change> = recorded.iter().map(|r| r.change.clone()).collect();
        if !changes.is_empty() {
            tx.history_push(&NewHistory {
                scope: history::LIBRARY.into(),
                msg_id: msg_id.into(),
                topic: TOPIC.into(),
                actor: actor_name(actor),
                label: label(flag, changes.len(), actor),
                changes: serde_json::to_string(&recorded)?,
            })?;
        }
        Ok(changes)
    })
}

pub fn publish_changed(changes: &[Change], by: &str, actor: Actor) {
    if !changes.is_empty() {
        crate::bus_bridge::publish(CHANGED, json!({ "changes": changes, "by": by, "actor": actor }));
    }
}

/// "Pick 3 frames", "Claude: Reject 1 frame", "Clear flag on 2 frames".
fn label(flag: i8, n: usize, actor: Actor) -> String {
    let frames = if n == 1 { "1 frame".to_string() } else { format!("{n} frames") };
    let what = match flag {
        1 => format!("Pick {frames}"),
        -1 => format!("Reject {frames}"),
        _ => format!("Clear flag on {frames}"),
    };
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

pub fn actor_of(payload: &Value) -> Actor {
    payload
        .get("actor")
        .and_then(|a| serde_json::from_value(a.clone()).ok())
        .unwrap_or(Actor::User)
}

pub fn actor_name(actor: Actor) -> String {
    serde_json::to_value(actor)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "user".into())
}

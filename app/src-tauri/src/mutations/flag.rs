//! `photo.flag.set` — set or clear the pick/reject flag on photos.
//!
//! Request payload: `{ "paths": [..], "flag": "pick" | "reject" | null, "actor"?: "user" |
//! "assistant", "seq"?: "<guid>" }`. The reply lists what actually changed.
//! Every flag change, whatever caused it (this request, an undo, a redo),
//! publishes [`CHANGED`] so any screen showing those photos repaints.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::By, pathkey, Actor, Catalog, Fact, Op, SeqId};

use super::history;

pub const TOPIC: &str = "photo.flag.set";
/// The fact: `{ "changes": [{path, before, after}], "by": <message id>, "actor" }`.
pub const CHANGED: &str = "photo.flag.changed";
/// The `last_change` field flags are checked under.
pub const FIELD: &str = storylight_catalog::ops::FLAG;

/// One photo's flag change. `path` is canonical (the UI's flag-map key).
pub use storylight_catalog::FlagChange as Change;

/// The request's `flag`: `"pick"`, `"reject"`, or `null` to clear. Nothing else:
/// a missing or misspelt flag is an error, never a silent clear.
pub fn flag_of_word(v: Option<&Value>) -> Result<i8, String> {
    match v {
        Some(Value::String(s)) if s == "pick" => Ok(1),
        Some(Value::String(s)) if s == "reject" => Ok(-1),
        Some(Value::Null) => Ok(0),
        _ => Err("flag is required: \"pick\", \"reject\" or null (clear)".into()),
    }
}

/// The word for a flag value, as a request carries it.
pub fn word_of_flag(f: i8) -> Value {
    match f {
        1 => json!("pick"),
        -1 => json!("reject"),
        _ => Value::Null,
    }
}

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    let flag = flag_of_word(msg.payload.get("flag"))?;
    let actor = actor_of(&msg.payload);
    let seq = SeqId::or_new(msg.payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));

    let t0 = std::time::Instant::now();
    let changes = set(cat, &msg.id, &paths, flag, actor, seq).map_err(|e| e.to_string())?;
    publish_changed(&changes, &msg.id, actor);
    // Culling sends this per keystroke — it must stay single-digit ms, and the
    // log stays quiet unless it doesn't.
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 20.0 {
        crate::applog::perf("photo.flag.set", ms, 20.0);
    }
    Ok(json!({ "changes": changes, "count": changes.len(), "flag": word_of_flag(flag), "actor": actor, "seq": seq.to_string() }))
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
        let mut ops: Vec<Op> = Vec::new();
        for p in paths {
            let key = pathkey::canon(p);
            if !ops.iter().any(|o| matches!(o, Op::SetFlag { path, .. } if *path == key)) {
                ops.push(Op::SetFlag { path: key, flag });
            }
        }
        let op = Op::batch(ops);
        let inverse = op.apply(tx, &By { actor, seq })?;
        let changes: Vec<Change> = match op.facts(&inverse, tx)?.into_iter().next() {
            Some(Fact::Flags(changes)) => changes,
            _ => Vec::new(),
        };
        if !changes.is_empty() {
            // Only the photos that changed are recorded: the ones already at
            // `flag` are not part of this step.
            let forward = Op::batch(changes.iter().map(|c| Op::SetFlag { path: c.path.clone(), flag }).collect());
            history::record(
                tx,
                &history::Entry {
                    scope: history::LIBRARY,
                    msg_id,
                    topic: TOPIC,
                    actor,
                    label: label(flag, changes.len(), actor),
                },
                &forward,
                &inverse,
            )?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The request names the flag in words, with null for none; a number or a
    /// missing flag is refused rather than read as a clear.
    #[test]
    fn the_flag_is_pick_reject_or_null_and_nothing_else() {
        assert_eq!(flag_of_word(Some(&json!("pick"))), Ok(1));
        assert_eq!(flag_of_word(Some(&json!("reject"))), Ok(-1));
        assert_eq!(flag_of_word(Some(&Value::Null)), Ok(0));
        for bad in [json!(1), json!(-1), json!(0), json!("clear"), json!("Pick"), json!("")] {
            assert!(flag_of_word(Some(&bad)).is_err(), "{bad} must be refused");
        }
        assert!(flag_of_word(None).is_err(), "a missing flag must not clear");
        for f in [1, -1, 0] {
            assert_eq!(flag_of_word(Some(&word_of_flag(f))), Ok(f));
        }
    }
}

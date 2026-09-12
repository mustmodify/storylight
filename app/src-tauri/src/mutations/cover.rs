//! `pile.cover.set` — pin (or unpin) the frame a collection's tile shows.
//!
//! Request payload: `{ "collection": <path>, "cover": <frame path> | "" (unpin),
//! "actor"?: "user" }`. Replies with the re-described collection so the sender
//! can repaint. Every cover change, including an undo or redo, publishes
//! [`CHANGED`] `{ collection, cover }`.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::By, Actor, Catalog, Op, SeqId};

use super::{flag, history};

pub const TOPIC: &str = "pile.cover.set";
pub const CHANGED: &str = "collection.cover.changed";

pub use storylight_catalog::ops::cover_key as key;

pub fn handle(
    cat: &Catalog,
    msg: &Message,
    describe: &dyn Fn(&Catalog, &str, Option<&str>) -> Result<Value, String>,
) -> Result<Value, String> {
    let collection = msg.payload.get("collection").and_then(Value::as_str).ok_or("collection is required")?;
    let cover = msg.payload.get("cover").and_then(Value::as_str).filter(|s| !s.is_empty());
    let actor = flag::actor_of(&msg.payload);
    if set(cat, &msg.id, collection, cover, actor).map_err(|e| e.to_string())? {
        publish_changed(collection, cover);
    }
    describe(cat, collection, cover)
}

pub fn publish_changed(collection: &str, cover: Option<&str>) {
    crate::bus_bridge::publish(CHANGED, json!({ "collection": collection, "cover": cover }));
}

/// Pin the cover and record it. Returns whether anything changed.
pub fn set(cat: &Catalog, msg_id: &str, collection: &str, cover: Option<&str>, actor: Actor) -> anyhow::Result<bool> {
    cat.transaction(|tx| {
        let op = Op::SetCover { collection: collection.to_string(), cover: cover.map(str::to_string) };
        let inverse = op.apply(tx, &By { actor, seq: SeqId::next() })?;
        if inverse.is_empty() {
            return Ok(false);
        }
        let label = if cover.is_some() { "Set collection cover" } else { "Clear collection cover" };
        history::record(
            tx,
            &history::Entry { scope: history::LIBRARY, msg_id, topic: TOPIC, actor, label: label.into() },
            &op,
            &inverse,
        )?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::key;

    #[test]
    fn the_cover_guard_key_ignores_slashes_case_and_a_trailing_slash() {
        assert_eq!(key(r"E:\Photos\Shoot\"), key("e:/photos/shoot"));
        assert_eq!(key("E:/Photos/Shoot/"), key("e:/photos/shoot"));
    }
}

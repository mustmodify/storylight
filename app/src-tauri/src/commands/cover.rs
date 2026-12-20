//! `stack.cover.set` — pin (or unpin) the frame a collection's tile shows.
//!
//! Request payload: `{ "collection": <path>, "cover": <frame path> | "" (unpin),
//! "actor"?: "user" }`. Replies with the re-described collection so the sender
//! can repaint. Every cover change, including an undo or redo, publishes
//! [`CHANGED`] `{ collection, cover }`.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Catalog, Op, SeqId};

use super::history;
use crate::commands::{apply_change, Change, Run};

pub const TOPIC: &str = "stack.cover.set";
pub const CHANGED: &str = "collection.cover.changed";

/// Parse the request into the change it asks for; the reply re-describes the
/// collection with its new cover so the sender can repaint.
pub fn run(msg: &Message) -> Result<Run, String> {
    let collection = msg.payload.get("collection").and_then(Value::as_str).ok_or("collection is required")?;
    let cover = msg.payload.get("cover").and_then(Value::as_str).filter(|s| !s.is_empty());
    let actor = super::actor_of(&msg.payload);
    let (c, v) = (collection.to_string(), cover.map(str::to_string));
    Ok(Run::Ops(change(collection, cover, actor, Box::new(move |cat, _| super::describe(cat, &c, v.as_deref())))))
}

type Reply = Box<dyn FnOnce(&Catalog, &crate::commands::Done) -> Result<Value, String>>;

fn change(collection: &str, cover: Option<&str>, actor: Actor, reply: Reply) -> Change {
    let op = Op::SetCover { collection: collection.to_string(), cover: cover.map(str::to_string) };
    let label = if cover.is_some() { "Set collection cover" } else { "Clear collection cover" };
    Change {
        build: Box::new(move |_| Ok(vec![op])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| label.into()),
        reply,
    }
}

pub fn publish_changed(collection: &str, cover: Option<&str>) {
    crate::bus_bridge::publish(CHANGED, json!({ "collection": collection, "cover": cover }));
}

/// Pin the cover and record it. Returns whether anything changed.
pub fn set(cat: &Catalog, msg_id: &str, collection: &str, cover: Option<&str>, actor: Actor) -> anyhow::Result<bool> {
    let change = change(collection, cover, actor, Box::new(|_, _| Ok(Value::Null)));
    apply_change(cat, TOPIC, msg_id, change).map(|d| !d.facts.is_empty()).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use storylight_catalog::ChangeKey;

    fn key(c: &str) -> ChangeKey {
        ChangeKey::cover(c)
    }

    #[test]
    fn the_cover_guard_key_ignores_slashes_case_and_a_trailing_slash() {
        assert_eq!(key(r"E:\Photos\Shoot\"), key("e:/photos/shoot"));
        assert_eq!(key("E:/Photos/Shoot/"), key("e:/photos/shoot"));
    }
}

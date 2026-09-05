//! `cover/set` — pin (or unpin) the frame a collection's tile shows.
//!
//! Request payload: `{ "collection": <path>, "cover": <frame path> | "" (unpin),
//! "actor"?: "user" }`. Replies with the re-described collection so the sender
//! can repaint. Every cover change, including an undo or redo, publishes
//! [`CHANGED`] `{ collection, cover }`.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, NewHistory};

use super::{flag, history};

pub const TOPIC: &str = "cover/set";
pub const CHANGED: &str = "collection/cover";
pub const FIELD: &str = "cover";

pub fn key(collection: &str) -> String {
    format!("cover:{}", pathkey::canon(collection))
}

/// What the history stores for one cover change.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CoverEdit {
    pub collection: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub prev_msg: Option<String>,
}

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
        let before = tx.cover_of(collection)?;
        if before.as_deref() == cover {
            return Ok(false);
        }
        tx.set_cover(collection, cover)?;
        let prev_msg = tx.last_change(&key(collection), FIELD)?;
        tx.set_last_change(&key(collection), FIELD, msg_id)?;
        let label = if cover.is_some() { "Set collection cover" } else { "Clear collection cover" };
        let edit = CoverEdit {
            collection: collection.to_string(),
            before,
            after: cover.map(str::to_string),
            prev_msg,
        };
        tx.history_push(&NewHistory {
            scope: history::LIBRARY.into(),
            msg_id: msg_id.into(),
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label: label.into(),
            changes: serde_json::to_string(&edit)?,
        })?;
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

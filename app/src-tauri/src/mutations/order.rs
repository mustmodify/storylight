//! `pile/order` — the user reorders a collection's piles and loose photos
//! (TODO #131/#140; JW, 2026-08-29: the order persists per collection and
//! overrides capture order).
//!
//! Request payload: `{ "path": <collection>, "order": [{"pile": uuid} |
//! {"photo": filename}, …], "actor"?: "user" }`: the collection's top-level
//! elements in their new order, as the grid shows them after the drop. Each
//! listed element is placed; one grouping hasn't handled yet has no entry and
//! is left out (JW: the UI holds such a move until grouping is done). Replies
//! with the collection's groupings in their new order, and publishes
//! [`super::pile::CHANGED`].

use serde_json::Value;
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Element, NewHistory};

use super::{flag, history, pile};

pub const TOPIC: &str = "pile/order";
pub const FIELD: &str = "order";

pub fn key(collection: &str) -> String {
    format!("order:{}", pathkey::canon(collection))
}

/// What the history stores for one reorder: every top-level position before
/// and after (positions are relative, so a move can shift many).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OrderEdit {
    pub collection: String,
    pub before: Vec<(Element, Option<i64>)>,
    pub after: Vec<(Element, Option<i64>)>,
    pub prev_msg: Option<String>,
}

pub fn handle(
    cat: &Catalog,
    msg: &Message,
    read_piles: &dyn Fn(&Catalog, &str) -> Result<Value, String>,
) -> Result<Value, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?;
    let order: Vec<Element> = serde_json::from_value(msg.payload.get("order").cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("order: {e}"))?;
    let actor = flag::actor_of(&msg.payload);
    if set(cat, &msg.id, path, &order, actor).map_err(|e| e.to_string())? {
        pile::publish_changed(path, &msg.id, "order");
    }
    read_piles(cat, path)
}

/// Place `order` and record it. Returns whether any position changed.
pub fn set(cat: &Catalog, msg_id: &str, path: &str, order: &[Element], actor: Actor) -> anyhow::Result<bool> {
    let collection = pathkey::canon_keep_case(path);
    cat.transaction(|tx| {
        let coll = tx.collection_row(&collection)?;
        let before = tx.positions(coll)?;
        tx.set_order(coll, order)?;
        let after = tx.positions(coll)?;
        if before == after {
            return Ok(false);
        }
        let prev_msg = tx.last_change(&key(&collection), FIELD)?;
        tx.set_last_change(&key(&collection), FIELD, msg_id)?;
        let edit = OrderEdit { collection: collection.clone(), before, after, prev_msg };
        tx.history_push(&NewHistory {
            scope: history::LIBRARY.into(),
            msg_id: msg_id.into(),
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label: "Reorder".into(),
            changes: serde_json::to_string(&edit)?,
        })?;
        Ok(true)
    })
}

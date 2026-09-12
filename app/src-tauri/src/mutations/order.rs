//! `pile.order.set` — the user reorders a collection's piles and loose photos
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
use storylight_catalog::{pathkey, Actor, Catalog, Element, Op};

use super::{flag, history, pile};

pub const TOPIC: &str = "pile.order.set";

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
        let forward = Op::SetOrder { collection: collection.clone(), positions: after };
        let inverse = Op::SetOrder { collection: collection.clone(), positions: before };
        history::record(
            tx,
            &history::Entry { scope: history::LIBRARY, msg_id, topic: TOPIC, actor, label: "Reorder".into() },
            &forward,
            &inverse,
        )?;
        Ok(true)
    })
}

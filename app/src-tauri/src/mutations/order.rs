//! `stack.order.set` — the user reorders a collection's stacks and loose photos
//! (TODO #131/#140; JW, 2026-08-29: the order persists per collection and
//! overrides capture order).
//!
//! Request payload: `{ "path": <collection>, "order": [{"stack": uuid} |
//! {"photo": filename}, …], "actor"?: "user" }`: the collection's top-level
//! elements in their new order, as the grid shows them after the drop. Each
//! listed element is placed; one grouping hasn't handled yet has no entry and
//! is left out (JW: the UI holds such a move until grouping is done). Replies
//! with the collection's groupings in their new order, and publishes
//! [`super::stack::CHANGED`].

use serde_json::Value;
use storylight_bus::Message;
use storylight_catalog::{order_positions, pathkey, Actor, Catalog, Element, Op, SeqId};

use super::history;
use crate::commands::{apply_change, Change, Done, Run};

pub const TOPIC: &str = "stack.order.set";

type Reply = Box<dyn FnOnce(&Catalog, &Done) -> Result<Value, String>>;

/// Parse the request into the change it asks for; the reply is the collection's
/// groupings in their new order.
pub fn run(msg: &Message) -> Result<Run, String> {
    let path = msg.payload.get("path").and_then(Value::as_str).ok_or("path is required")?.to_string();
    let order: Vec<Element> = serde_json::from_value(msg.payload.get("order").cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("order: {e}"))?;
    let actor = super::actor_of(&msg.payload);
    let p = path.clone();
    Ok(Run::Ops(change(&path, order, actor, Box::new(move |cat, _| super::read_stacks(cat, &p)))))
}

/// The change: place `order`. The positions are worked out inside the
/// transaction from the positions that are there then, so a stack edit that
/// lands between the request and the write cannot be overwritten with stale
/// ones.
fn change(path: &str, order: Vec<Element>, actor: Actor, reply: Reply) -> Change {
    let collection = pathkey::canon_keep_case(path);
    Change {
        build: Box::new(move |tx| {
            let coll = tx.collection_row(&collection)?;
            let current = tx.positions(coll)?;
            // The Op is the collection's whole position table as it will stand:
            // the placed elements take their new positions, every other element
            // (one grouping has not handled yet has no entry, so is simply not
            // here) keeps what it has. That is what is written, so the undo's
            // state check compares like with like.
            let placed = order_positions(&current, &order);
            let positions: Vec<_> = current
                .iter()
                .map(|(el, old)| {
                    let new = placed.iter().find(|(p, _)| p == el).map(|(_, pos)| *pos).unwrap_or(*old);
                    (el.clone(), new)
                })
                .collect();
            Ok(vec![Op::SetOrder { collection, positions }])
        }),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "order",
        label: Box::new(|_| "Reorder".into()),
        reply,
    }
}

/// Place `order` and record it. Returns whether any position changed.
pub fn set(cat: &Catalog, msg_id: &str, path: &str, order: &[Element], actor: Actor) -> anyhow::Result<bool> {
    let change = change(path, order.to_vec(), actor, Box::new(|_, _| Ok(Value::Null)));
    apply_change(cat, TOPIC, msg_id, change).map(|d| !d.facts.is_empty()).map_err(anyhow::Error::msg)
}

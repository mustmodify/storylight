//! `stack.name.set` — name (or clear the name of) a grouping: a stack or a single.
//!
//! Request payload: `{ "key": "<collection dir>|<anchor filename>", "name":
//! "…" (empty clears), "actor"?: "user" }`. The name lives in two places — the
//! `names` table keyed by grouping key, and, when the anchor is in a stack, that
//! stack's own `name` (the home screen reads it). Both old values are recorded,
//! so an undo puts both back. Publishes `stack.changed` for the collection.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::StackName, Actor, Catalog, Op, SeqId};

use super::history;
use crate::commands::{apply_change, Change, Run};

pub const TOPIC: &str = "stack.name.set";
/// The `names` table scope groupings are named in (library_cmds' SCOPE).
pub const SCOPE: &str = "grouping";

/// Parse the request into the change it asks for.
pub fn run(msg: &Message) -> Result<Run, String> {
    let k = msg.payload.get("key").and_then(Value::as_str).ok_or("key is required")?;
    // Whatever spelling the sender has (an older window, a held UI cache): the
    // canonical key is the one the name is stored and undone under.
    let k = storylight_catalog::pathkey::canon_grouping_key(k);
    let name = msg.payload.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let name = (!name.is_empty()).then(|| name.to_string());
    Ok(Run::Ops(change(k, name, super::actor_of(&msg.payload))))
}

/// The change: the grouping's stored name, and the name of the stack its anchor
/// sits in (found inside the transaction, so it is the stack as it is now).
fn change(key: String, name: Option<String>, actor: Actor) -> Change {
    let (k, n, shown) = (key.clone(), name.clone(), name.clone());
    Change {
        build: Box::new(move |tx| {
            let stack = match k.rsplit_once('|') {
                Some((dir, anchor)) => tx.stack_by_member(dir, anchor)?,
                None => None,
            };
            Ok(vec![Op::SetName {
                scope: SCOPE.into(),
                key: k,
                name: n.clone(),
                stack: stack.map(|(uuid, _)| StackName { uuid, name: n }),
            }])
        }),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| match &shown {
            Some(n) => format!("Rename to \"{n}\""),
            None => "Clear name".into(),
        }),
        reply: Box::new(move |_, d| Ok(json!({ "key": key, "name": name, "changed": !d.facts.is_empty() }))),
    }
}

/// Apply a rename and record it. Returns whether anything changed.
pub fn rename(cat: &Catalog, msg_id: &str, k: &str, name: Option<&str>, actor: Actor) -> anyhow::Result<bool> {
    let change = change(k.to_string(), name.map(str::to_string), actor);
    apply_change(cat, TOPIC, msg_id, change).map(|d| !d.facts.is_empty()).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rename sent with an old spelling of the key is stored under the
    /// canonical one (#509), so there is one name per grouping.
    #[test]
    fn a_rename_is_stored_under_the_canonical_key_whatever_the_senders_spelling() {
        let dir = std::env::temp_dir().join(format!("sl-name-canon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("c.slcat"), None, None).unwrap();
        let msg = Message::backend(
            TOPIC,
            json!({"key": r"E:\Photography\Shoot\|a.cr3", "name": "Sunset"}),
        );
        crate::commands::execute(crate::commands::find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &msg).unwrap();
        assert_eq!(cat.names(SCOPE).unwrap().into_iter().collect::<Vec<_>>(), vec![("e:/photography/shoot|a.cr3".to_string(), "Sunset".to_string())]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

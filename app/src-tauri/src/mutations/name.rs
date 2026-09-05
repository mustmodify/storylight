//! `pile/name` — name (or clear the name of) a grouping: a pile or a single.
//!
//! Request payload: `{ "key": "<collection dir>|<anchor filename>", "name":
//! "…" (empty clears), "actor"?: "user" }`. The name lives in two places — the
//! `names` table keyed by grouping key, and, when the anchor is in a pile, that
//! pile's own `name` (the home screen reads it). Both old values are recorded,
//! so an undo puts both back. Publishes `pile/changed` for the collection.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Catalog, NewHistory};

use super::{flag, history, pile};

pub const TOPIC: &str = "pile/name";
/// The `last_change` field names are checked under; the "path" is `name:<key>`.
pub const FIELD: &str = "name";
/// The `names` table scope groupings are named in (library_cmds' SCOPE).
pub const SCOPE: &str = "grouping";

pub fn key(k: &str) -> String {
    format!("name:{k}")
}

/// What the history stores for one rename.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Rename {
    pub key: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// The pile the anchor was in, with its own name before the rename.
    pub pile: Option<(String, Option<String>)>,
    pub prev_msg: Option<String>,
}

impl Rename {
    pub fn collection(&self) -> &str {
        self.key.rsplit_once('|').map(|(d, _)| d).unwrap_or("")
    }
}

pub fn handle(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let k = msg.payload.get("key").and_then(Value::as_str).ok_or("key is required")?;
    // Whatever spelling the sender has (an older window, a held UI cache): the
    // canonical key is the one the name is stored and undone under.
    let k = &storylight_catalog::pathkey::canon_grouping_key(k);
    let name = msg.payload.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let name = (!name.is_empty()).then_some(name);
    let actor = flag::actor_of(&msg.payload);
    let changed = rename(cat, &msg.id, k, name, actor).map_err(|e| e.to_string())?;
    if changed {
        let dir = k.rsplit_once('|').map(|(d, _)| d).unwrap_or("");
        pile::publish_changed(dir, &msg.id, "update");
    }
    Ok(json!({ "key": k, "name": name, "changed": changed }))
}

/// Apply a rename and record it. Returns whether anything changed.
pub fn rename(cat: &Catalog, msg_id: &str, k: &str, name: Option<&str>, actor: Actor) -> anyhow::Result<bool> {
    cat.transaction(|tx| {
        let before = tx.name_of(SCOPE, k)?;
        let pile = match k.rsplit_once('|') {
            Some((dir, anchor)) => tx.pile_by_member(dir, anchor)?,
            None => None,
        };
        let pile_same = pile.as_ref().map_or(true, |(_, n)| n.as_deref() == name);
        if before.as_deref() == name && pile_same {
            return Ok(false);
        }
        tx.set_name(SCOPE, k, name)?;
        if let Some((uuid, _)) = &pile {
            tx.pile_set_name(uuid, name)?;
        }
        let prev_msg = tx.last_change(&key(k), FIELD)?;
        tx.set_last_change(&key(k), FIELD, msg_id)?;
        let label = match name {
            Some(n) => format!("Rename to \"{n}\""),
            None => "Clear name".into(),
        };
        let r = Rename { key: k.into(), before, after: name.map(str::to_string), pile, prev_msg };
        tx.history_push(&NewHistory {
            scope: history::LIBRARY.into(),
            msg_id: msg_id.into(),
            topic: TOPIC.into(),
            actor: flag::actor_name(actor),
            label,
            changes: serde_json::to_string(&r)?,
        })?;
        Ok(true)
    })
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
        handle(&cat, &msg).unwrap();
        assert_eq!(cat.names(SCOPE).unwrap().into_iter().collect::<Vec<_>>(), vec![("e:/photography/shoot|a.cr3".to_string(), "Sunset".to_string())]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

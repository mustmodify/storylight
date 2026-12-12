//! `collection.status.set` — a collection's status (#922).
//!
//! Request payload: `{ "path": <collection>, "status": <id> | "<name>" | null, "actor"?: "user" }`. The status is one of the user's own
//! (Settings > Organize > Collection statuses), by id (the page) or by name (Claude, whatever the case); `null` clears it. One undo step,
//! "Set <collection> to <status>". Editing the list itself is a setting row (`collection.statuses.set`, no history step), read with `collection.statuses.list`.
//! Every change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "collection.status.set";
/// The fact `{ "path", "status" }`: the status id now (null: none).
pub const CHANGED: &str = "collection.status.changed";
/// The fact `{}`: the LIST of statuses was edited in Settings; a listener re-reads it.
pub const LIST_CHANGED: &str = "collection.statuses.changed";

pub fn run(c: &Ctx) -> Result<Run, String> {
    let msg = c.msg;
    let path = msg.payload.get("path").and_then(Value::as_str).filter(|p| !p.trim().is_empty()).ok_or("path is required (the collection's folder)")?;
    let Some(shown) = c.cat.collections().map_err(|e| e.to_string())?.into_iter().find(|x| pathkey::canon(&x.0) == pathkey::canon(path)) else {
        return Err(format!("no collection at {path}"));
    };
    let list = c.cat.collection_statuses().map_err(|e| e.to_string())?;
    let status = match msg.payload.get("status") {
        None => return Err("status is required: one of the user's statuses (by name), or null for none".into()),
        Some(Value::Null) => None,
        Some(Value::Number(n)) => {
            let id = n.as_i64().ok_or("status is an id or a name")?;
            Some(list.iter().find(|s| s.id == id).ok_or_else(|| format!("there is no status {id}"))?.clone())
        }
        Some(Value::String(w)) => {
            let w = w.trim();
            if w.is_empty() {
                None
            } else {
                Some(list.iter().find(|s| s.name.eq_ignore_ascii_case(w)).ok_or_else(|| format!("there is no status called {w}; the statuses are {}", list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))?.clone())
            }
        }
        _ => return Err("status is an id, a name or null".into()),
    };
    Ok(Run::Ops(change(path, &shown.1, status.as_ref().map(|s| (s.id, s.name.clone())), super::actor_of(&msg.payload))))
}

/// The status set as one history step: `to` is the status (id, name), `None` for none.
pub fn change(path: &str, collection_name: &str, to: Option<(i64, String)>, actor: Actor) -> Change {
    let op = Op::SetCollectionStatus { path: pathkey::canon_keep_case(path), status: to.as_ref().map(|t| t.0) };
    let what = match &to {
        Some((_, name)) => format!("Set {collection_name} to {name}"),
        None => format!("Clear the status of {collection_name}"),
    };
    let path = path.to_string();
    let id = to.as_ref().map(|t| t.0);
    Change {
        build: Box::new(move |_| Ok(vec![op])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| match actor {
            Actor::Assistant => format!("Claude: {what}"),
            _ => what.clone(),
        }),
        reply: Box::new(move |_, d| {
            let changed = d.facts.iter().any(|f| matches!(f, Fact::Status { .. }));
            Ok(json!({ "path": path, "status": id, "changed": changed }))
        }),
    }
}

pub fn publish_changed(path: &str, status: Option<i64>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "status": status }));
}

/// The statuses as the page draws them (#922): the list in the user's order, which status each collection has (canonical path to status id; a
/// collection with none is absent), how many collections have each (for the "what do these become" question when one is removed) and the palette
/// the colours come from.
#[derive(serde::Serialize)]
pub struct StatusState {
    pub statuses: Vec<storylight_catalog::CollectionStatus>,
    pub assigned: std::collections::HashMap<String, i64>,
    pub counts: std::collections::HashMap<i64, usize>,
    pub colors: Vec<&'static str>,
}

/// `collection.statuses.list`: the list and who has what. A read row, off the lane (it reads the catalog).
pub const LIST: &str = "collection.statuses.list";
pub fn list(c: &Ctx) -> Result<Run, String> {
    let state = StatusState {
        statuses: c.cat.collection_statuses().map_err(|e| e.to_string())?,
        assigned: c.cat.collection_status_map().map_err(|e| e.to_string())?,
        counts: c.cat.collection_status_counts().map_err(|e| e.to_string())?,
        colors: storylight_catalog::STATUS_COLORS.to_vec(),
    };
    serde_json::to_value(state).map(Run::Done).map_err(|e| e.to_string())
}

/// `collection.statuses.set { edits, on_removed }`: replace the list (Settings > Organize > Collection statuses): rename, recolour, add, remove and
/// reorder in one edit. The collections that had a removed status become `on_removed` (a status that stays) or have none, in the same transaction.
/// A setting: no history step. Answered by the fact [`LIST_CHANGED`].
pub const SET_LIST: &str = "collection.statuses.set";
pub fn set_list(c: &Ctx) -> Result<Run, String> {
    let edits: Vec<storylight_catalog::StatusEdit> = serde_json::from_value(c.msg.payload.get("edits").cloned().unwrap_or(Value::Null)).map_err(|e| format!("edits: {e}"))?;
    let on_removed = c.msg.payload.get("on_removed").and_then(Value::as_i64);
    c.cat.collection_statuses_replace(&edits, on_removed).map_err(|e| format!("{e:#}"))?;
    publish_list_changed();
    Ok(Run::Done(Value::Null))
}

/// The list of statuses was edited (Settings).
pub fn publish_list_changed() {
    crate::bus_bridge::publish(LIST_CHANGED, json!({}));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{execute, find};
    use storylight_bus::Message;
    use storylight_catalog::Catalog;

    fn fresh(tag: &str) -> (std::path::PathBuf, Catalog) {
        let d = std::env::temp_dir().join(format!("sl-cstatus-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        (d, cat)
    }

    fn status_of(cat: &Catalog, path: &str) -> Option<String> {
        let id = cat.collection_status_map().unwrap().get(&pathkey::canon(path)).copied()?;
        cat.collection_statuses().unwrap().into_iter().find(|s| s.id == id).map(|s| s.name)
    }

    /// Set, change and clear are each one undo step with the words JW asked for; undo and redo put them back; a repeat records nothing;
    /// by name (Claude), by id (the page); a status that does not exist, or a collection that does not, is refused.
    #[test]
    fn a_status_is_set_changed_and_cleared_each_one_undo_step() {
        let (d, cat) = fresh("flow");
        let folder = d.join("Trip");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.to_string_lossy().replace('\\', "/");
        cat.collection_add(&path, "Trip", "registered").unwrap();
        let send = |payload: Value| execute(find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &Message::backend(TOPIC, payload));
        let steps = || cat.history_list("library", 50).unwrap();
        let before = steps().len();

        assert_eq!(status_of(&cat, &path), None, "a collection registered by the walk starts with none");
        assert_eq!(send(json!({ "path": path, "status": "to post" })).unwrap()["changed"], true, "by name, whatever the case");
        assert_eq!(status_of(&cat, &path).as_deref(), Some("To post"));
        assert_eq!(steps().len(), before + 1, "one undo step");
        assert!(steps().iter().any(|e| e.label.contains("Set Trip to To post")), "{:?}", steps().iter().map(|e| e.label.clone()).collect::<Vec<_>>());
        assert_eq!(send(json!({ "path": path, "status": "To post" })).unwrap()["changed"], false, "the same again records nothing");
        assert_eq!(steps().len(), before + 1);
        let first = cat.collection_statuses().unwrap()[0].id;
        send(json!({ "path": path, "status": first })).unwrap();
        assert_eq!(status_of(&cat, &path).as_deref(), Some("Unprocessed"), "by id");
        send(json!({ "path": path, "status": null })).unwrap();
        assert_eq!(status_of(&cat, &path), None, "cleared");
        assert_eq!(steps().len(), before + 3);
        assert!(send(json!({ "path": path, "status": "Nope" })).is_err(), "no such status");
        assert!(send(json!({ "path": path, "status": 999 })).is_err());
        assert!(send(json!({ "path": "e:/nowhere", "status": "To post" })).is_err(), "no such collection");
        assert!(send(json!({ "path": path })).is_err(), "names no status");

        let undo = Message::backend("history.undo", json!({ "scope": "library" }));
        let redo = Message::backend("history.redo", json!({ "scope": "library" }));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!(status_of(&cat, &path).as_deref(), Some("Unprocessed"), "undo of the clear");
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!(status_of(&cat, &path).as_deref(), Some("To post"));
        execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        assert_eq!(status_of(&cat, &path).as_deref(), Some("Unprocessed"), "redo");
        let _ = std::fs::remove_dir_all(&d);
    }
    /// #922 (rows, not handlers; Code Reviewer 12-14): the page reads the list with `collection.statuses.list` (off the lane, no agent door) and edits
    /// it with `collection.statuses.set` (a setting: no history step, on the lane); a removed status moves its collections in the same call, a
    /// bad list is refused and nothing changes, and the change is answered by the list fact.
    #[test]
    fn the_statuses_are_read_and_edited_through_two_rows_without_a_history_step() {
        let (d, cat) = fresh("rows");
        let folder = d.join("Trip");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.to_string_lossy().replace('\\', "/");
        cat.collection_add(&path, "Trip", "registered").unwrap();
        let run = |topic: &str, payload: Value| execute(find(topic).unwrap(), &cat, storylight_bus::bus(), &Message::backend(topic, payload));
        let (list_row, set_row) = (find(LIST).unwrap(), find(SET_LIST).unwrap());
        assert!(list_row.mcp.is_none() && set_row.mcp.is_none(), "the page's rows, not the agent's");
        assert!(crate::commands::list::OFF_LANE.contains(&LIST), "a read of the catalog runs off the lane (#1048)");
        assert!(!crate::commands::list::OFF_LANE.contains(&SET_LIST), "the write is a row on the lane, in order with the other writes");
        assert_eq!(set_row.effects.undo, crate::commands::Undo::Not, "a setting, no history step");

        let state = run(LIST, json!({})).unwrap();
        let names: Vec<&str> = state["statuses"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Unprocessed", "To post", "Done and posted"]);
        assert_eq!(state["colors"].as_array().unwrap().len(), storylight_catalog::STATUS_COLORS.len());
        assert!(state["assigned"].as_object().unwrap().is_empty());

        // a collection has "To post"; remove it, its collections go to "Done and posted"
        run(TOPIC, json!({ "path": path, "status": "To post" })).unwrap();
        let before = cat.history_list("library", 50).unwrap().len();
        let state = run(LIST, json!({})).unwrap();
        let ids: Vec<i64> = state["statuses"].as_array().unwrap().iter().map(|s| s["id"].as_i64().unwrap()).collect();
        assert_eq!(state["counts"][ids[1].to_string()], 1, "one collection has To post");
        let edits = json!([{ "id": ids[0], "name": "Not started", "color": "red" }, { "id": ids[2], "name": "Done and posted", "color": "green" }]);
        run(SET_LIST, json!({ "edits": edits, "on_removed": ids[2] })).unwrap();
        assert_eq!(status_of(&cat, &path).as_deref(), Some("Done and posted"), "its collection moved with the removal");
        assert_eq!(cat.collection_statuses().unwrap()[0].name, "Not started", "renamed, recoloured");
        assert_eq!(cat.history_list("library", 50).unwrap().len(), before, "editing the list is no history step");
        // a bad list: nothing changes, with a reason
        let bad = run(SET_LIST, json!({ "edits": [{ "id": null, "name": "  ", "color": "red" }] }));
        assert!(bad.is_err(), "a blank name is refused");
        assert_eq!(cat.collection_statuses().unwrap().len(), 2, "nothing changed");
        assert!(run(SET_LIST, json!({})).is_err(), "no edits: refused");
        let _ = std::fs::remove_dir_all(&d);
    }

}

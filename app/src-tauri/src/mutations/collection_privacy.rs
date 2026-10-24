//! `collection.privacy.set` — a collection's own Archived and Sensitive flags (#707).
//!
//! Request payload: `{ "path": <collection>, "archived"?: bool, "sensitive"?: bool, "actor"?: "user" }`; a flag left out stays as it is.
//! They exclude each other (both true is refused) and a collection inside a Sensitive folder cannot also be Archived (the catalog says
//! why). One undo step, like a flag. A NEW flag is refused while its feature is switched off in Settings > Organize > Privacy; clearing
//! one, or keeping what is set, never is. Not offered over MCP: Claude does not choose what the user keeps out of view. The password-bearing
//! half of #707 (Locked) is not a bus request at all, so no password reaches the bus log or the history (see `privacy.rs`).
//! Every change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`] with the collection's own flags.

use serde_json::{json, Value};
use storylight_catalog::{Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "collection.privacy.set";
/// The fact `{ "path", "archived", "sensitive" }` (the collection's own flags). Lock changes use the same topic from `privacy.rs`
/// with `{ "path", "locked", "unlocked_secs" }`; a listener re-reads the collection's privacy either way.
pub const CHANGED: &str = "collection.privacy.changed";

pub fn run(c: &Ctx) -> Result<Run, String> {
    let msg = c.msg;
    let path = msg.payload.get("path").and_then(Value::as_str).filter(|p| !p.trim().is_empty()).ok_or("path is required (the collection's folder)")?;
    let flag = |k: &str| -> Result<Option<bool>, String> {
        match msg.payload.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            _ => Err(format!("{k} is true or false")),
        }
    };
    let (want_archived, want_sensitive) = (flag("archived")?, flag("sensitive")?);
    if want_archived.is_none() && want_sensitive.is_none() {
        return Err("name at least one of archived, sensitive".into());
    }
    let own = c.cat.collection_privacy(path).map_err(|e| e.to_string())?;
    let (archived, sensitive) = (want_archived.unwrap_or(own.own_archived), want_sensitive.unwrap_or(own.own_sensitive));
    let settings = c.cat.settings();
    if archived && !own.own_archived && !settings.allow_archiving {
        return Err("Archiving is switched off in Settings > Organize > Privacy.".into());
    }
    if sensitive && !own.own_sensitive && !settings.allow_sensitive {
        return Err("Sensitive collections are switched off in Settings > Organize > Privacy.".into());
    }
    Ok(Run::Ops(change(path, archived, sensitive, super::actor_of(&msg.payload))))
}

/// The flags set as one history step.
pub fn change(path: &str, archived: bool, sensitive: bool, actor: Actor) -> Change {
    let op = Op::SetCollectionPrivacy { path: path.to_string(), archived, sensitive };
    let label = match (archived, sensitive) {
        (true, _) => "Archive collection",
        (_, true) => "Mark collection Sensitive",
        _ => "Clear collection's Archived and Sensitive",
    };
    let path = path.to_string();
    Change {
        build: Box::new(move |_| Ok(vec![op])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| label.into()),
        reply: Box::new(move |_, d| {
            let now = d.facts.iter().find_map(|f| match f {
                Fact::Privacy { archived, sensitive, .. } => Some((*archived, *sensitive)),
                _ => None,
            });
            Ok(json!({ "path": path, "archived": now.map_or(archived, |n| n.0), "sensitive": now.map_or(sensitive, |n| n.1), "changed": now.is_some() }))
        }),
    }
}

pub fn publish_changed(path: &str, archived: bool, sensitive: bool) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "archived": archived, "sensitive": sensitive }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{execute, find};
    use storylight_bus::Message;

    fn catalog(tag: &str) -> (std::path::PathBuf, storylight_catalog::Catalog) {
        let d = std::env::temp_dir().join(format!("sl-cpriv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        (d, cat)
    }

    /// Archive, mark Sensitive, clear: each is a history step that undoes and redoes; both at once, a missing collection, a flag that is
    /// not true/false and a feature switched off are refused with their own words; clearing is allowed with the feature off.
    #[test]
    fn archived_and_sensitive_are_bus_requests_with_undo_and_the_rules() {
        let (d, cat) = catalog("flow");
        let folder = d.join("Trip");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.to_string_lossy().replace('\\', "/");
        cat.collection_add(&path, "Trip", "import").unwrap();
        let send = |payload: Value| execute(find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &Message::backend(TOPIC, payload));
        let flags = || {
            let p = cat.collection_privacy(&path).unwrap();
            (p.own_archived, p.own_sensitive)
        };
        let steps = || cat.history_list("library", 50).unwrap().len();

        let before = steps();
        assert_eq!(send(json!({ "path": path, "archived": true })).unwrap()["archived"], true);
        assert_eq!(flags(), (true, false));
        assert_eq!(steps(), before + 1, "one undo step");
        assert_eq!(send(json!({ "path": path, "archived": true })).unwrap()["changed"], false, "the same again records nothing");
        assert_eq!(steps(), before + 1);
        send(json!({ "path": path, "archived": false, "sensitive": true })).unwrap();
        assert_eq!(flags(), (false, true));
        assert!(send(json!({ "path": path, "archived": true, "sensitive": true })).is_err(), "both is refused");
        assert!(send(json!({ "path": path })).is_err(), "names nothing");
        assert!(send(json!({ "path": path, "archived": "yes" })).is_err(), "not a boolean");
        assert!(send(json!({ "path": "e:/nowhere", "archived": true })).is_err(), "no such collection");

        let undo = Message::backend("history.undo", json!({ "scope": "library" }));
        let redo = Message::backend("history.redo", json!({ "scope": "library" }));
        let undo_it = || execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        let redo_it = || execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        undo_it();
        assert_eq!(flags(), (true, false), "undo of Sensitive puts Archived back");
        undo_it();
        assert_eq!(flags(), (false, false), "undo of Archived");
        redo_it();
        redo_it();
        assert_eq!(flags(), (false, true), "redo");

        // a feature switched off: a NEW flag is refused, clearing is not
        let off = storylight_ingest::Settings { allow_archiving: false, allow_sensitive: false, ..cat.settings() };
        cat.save_settings(&off).unwrap();
        let e = send(json!({ "path": path, "archived": true, "sensitive": false })).unwrap_err();
        assert!(e.contains("Archiving is switched off"), "{e}");
        send(json!({ "path": path, "sensitive": false })).unwrap();
        assert_eq!(flags(), (false, false), "clearing works with the feature off");
        let _ = std::fs::remove_dir_all(&d);
    }
}

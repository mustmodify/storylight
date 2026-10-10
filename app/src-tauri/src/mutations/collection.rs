//! `collection.add`, `collection.name.set`, `collection.remove` — the library's own list of collections (#55).
//!
//! `collection.add { path, name?, actor? }` registers an existing folder as a collection (or brings a removed one back);
//! `collection.name.set { path, name, actor? }`; `collection.remove { path, actor? }`. Each is one step in the library history,
//! so undo and redo work, and Claude has them as tools. **Remove only forgets the collection in the catalog**: its photos,
//! stacks, flags and edits stay stored (the row is hidden from every listing), and no file or folder is touched; adding the
//! folder again, or an undo, brings it back whole. Every change, whatever caused it, publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const ADD: &str = "collection.add";
pub const RENAME: &str = "collection.name.set";
pub const REMOVE: &str = "collection.remove";
/// The fact: `{ "path", "name", "removed" }`, what the collection is now.
pub const CHANGED: &str = "collection.changed";

fn path_of(msg: &Message) -> Result<String, String> {
    msg.payload.get("path").and_then(Value::as_str).filter(|p| !p.trim().is_empty()).map(str::to_string).ok_or_else(|| "path is required (the collection's folder)".to_string())
}

fn name_of(msg: &Message) -> Result<String, String> {
    let n = msg.payload.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if n.is_empty() { Err("name is required".into()) } else { Ok(n.to_string()) }
}

/// `collection.add`: the folder must exist; the name defaults to the folder's own.
pub fn add(c: &Ctx) -> Result<Run, String> {
    let path = path_of(c.msg)?;
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    let name = c.msg.payload.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| storylight_ingest::pathkey::display_name(&path).to_string());
    let actor = super::actor_of(&c.msg.payload);
    Ok(Run::Ops(change(Op::AddCollection { path: pathkey::canon_keep_case(&path), name: name.clone(), source: "registered".into() }, format!("Add collection {name}"), actor)))
}

/// `collection.rename`.
pub fn rename(c: &Ctx) -> Result<Run, String> {
    let (path, name) = (path_of(c.msg)?, name_of(c.msg)?);
    if c.cat.collections().map_err(|e| e.to_string())?.iter().all(|x| pathkey::canon(&x.0) != pathkey::canon(&path)) {
        return Err(format!("no collection at {path}"));
    }
    let actor = super::actor_of(&c.msg.payload);
    Ok(Run::Ops(change(Op::RenameCollection { path: pathkey::canon_keep_case(&path), name: name.clone() }, format!("Rename collection to {name}"), actor)))
}

/// `collection.remove`: forget it in the catalog; nothing on disk is touched.
pub fn remove(c: &Ctx) -> Result<Run, String> {
    let path = path_of(c.msg)?;
    let Some(shown) = c.cat.collections().map_err(|e| e.to_string())?.into_iter().find(|x| pathkey::canon(&x.0) == pathkey::canon(&path)) else {
        return Err(format!("no collection at {path}"));
    };
    let actor = super::actor_of(&c.msg.payload);
    Ok(Run::Ops(change(Op::SetCollectionRemoved { path: pathkey::canon_keep_case(&path), removed: true }, format!("Remove collection {}", shown.1), actor)))
}

fn collection_facts(facts: &[Fact]) -> Vec<(String, String, bool)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Collection { path, name, removed } => Some((path.clone(), name.clone(), *removed)),
            _ => None,
        })
        .collect()
}

fn change(op: Op, label: String, actor: Actor) -> Change {
    Change {
        build: Box::new(move |_| Ok(vec![op])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| match actor {
            Actor::Assistant => format!("Claude: {label}"),
            _ => label.clone(),
        }),
        reply: Box::new(move |cat, d| {
            let changed = collection_facts(&d.facts);
            let described = changed
                .first()
                .filter(|(_, _, removed)| !removed)
                .and_then(|(p, _, _)| super::describe(cat, p, None).ok());
            Ok(json!({
                "count": changed.len(),
                "changed": changed.iter().map(|(p, n, r)| json!({ "path": p, "name": n, "removed": r })).collect::<Vec<_>>(),
                "collection": described,
                "actor": actor,
            }))
        }),
    }
}

/// Publish a collection change, what the Library's list repaints from.
pub fn publish_changed(path: &str, name: &str, removed: bool) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "name": name, "removed": removed }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{execute, find};

    fn catalog(tag: &str) -> (std::path::PathBuf, storylight_catalog::Catalog) {
        let d = std::env::temp_dir().join(format!("sl-coll-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
        (d, cat)
    }

    /// Add a folder, rename it, remove it, undo each, redo: the list, the names and the files are exactly as they were; a
    /// removed collection keeps its photos (they come back whole) and no file is touched.
    #[test]
    fn a_collection_is_added_renamed_removed_and_every_step_undoes() {
        let (d, cat) = catalog("round");
        let folder = d.join("Elk Falls");
        std::fs::create_dir_all(&folder).unwrap();
        let photo = folder.join("a.cr3");
        std::fs::write(&photo, b"raw bytes").unwrap();
        let path = folder.to_string_lossy().replace('\\', "/");
        let send = |topic: &str, payload: Value| execute(find(topic).unwrap(), &cat, storylight_bus::bus(), &Message::backend(topic, payload));
        let names = || cat.collections().unwrap().into_iter().map(|c| c.1).collect::<Vec<_>>();
        let steps = || cat.history_list("library", 50).unwrap().len();

        let before = steps();
        let r = send(ADD, json!({ "path": path })).unwrap();
        assert_eq!(r["count"], 1);
        assert_eq!(names(), vec!["Elk Falls"], "named for its folder");
        assert_eq!(steps(), before + 1);
        assert_eq!(send(ADD, json!({ "path": path })).unwrap()["count"], 0, "adding it again changes nothing");
        assert!(send(ADD, json!({ "path": d.join("nowhere").to_string_lossy() })).is_err(), "not a folder");

        // a flag on a photo of the collection survives a remove
        cat.set_flag(&format!("{path}/a.cr3"), 1, Actor::User, SeqId::next()).unwrap();
        send(RENAME, json!({ "path": path, "name": "Elk Falls 2026" })).unwrap();
        assert_eq!(names(), vec!["Elk Falls 2026"]);
        assert!(send(RENAME, json!({ "path": path, "name": "  " })).is_err());
        assert!(send(RENAME, json!({ "path": "e:/nowhere", "name": "x" })).is_err());
        let r = send(REMOVE, json!({ "path": path, "actor": "assistant" })).unwrap();
        assert_eq!(r["actor"], "assistant");
        assert!(names().is_empty(), "removed: not listed");
        assert!(photo.exists() && folder.is_dir(), "no file or folder is touched");
        assert!(send(REMOVE, json!({ "path": path })).is_err(), "it is not there to remove");
        assert_eq!(cat.flags_under(&path).unwrap().len(), 1, "its photos' flags are still stored");

        // the history, oldest first: add, the flag the test set, rename, remove
        let undo = Message::backend("history.undo", json!({ "scope": "library" }));
        let redo = Message::backend("history.redo", json!({ "scope": "library" }));
        let undo1 = || {
            let r = execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
            assert_ne!(r["status"], "conflict", "an undo of ours is never a conflict: {r}");
            r
        };
        undo1();
        assert_eq!(names(), vec!["Elk Falls 2026"], "undo of the remove brings it back, named as it was");
        undo1();
        assert_eq!(names(), vec!["Elk Falls"], "undo of the rename");
        undo1(); // the flag
        undo1();
        assert!(names().is_empty(), "undo of the add: the collection is gone again");
        assert!(photo.exists() && folder.is_dir(), "and still no file touched");
        let expected: [Vec<&str>; 4] = [vec!["Elk Falls"], vec!["Elk Falls"], vec!["Elk Falls 2026"], vec![]];
        for expect in expected {
            execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
            assert_eq!(names(), expect.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "redo");
        }
        assert_eq!(cat.flags_under(&path).unwrap().len(), 1, "the photo's flag came back with its redo, and was never lost with the collection");
        let _ = std::fs::remove_dir_all(&d);
    }
}

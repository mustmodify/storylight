//! `photo.remove.run` — remove photos from Storylight, their files untouched (#859).
//!
//! Request payload: `{ "collection": "<folder>", "files": ["a.cr3", ...], "actor"?: "user" }`, `files` bare filenames. The photos leave the
//! catalog (rows, edits, flags, hand corrections, their place in a stack) and go on the collection's excluded list, so the background
//! folder walk does not add them again; an explicit import of the files, or the undo, brings them back. One undo step. Nothing on disk
//! changes. There is no MCP tool for this: removing a person's photos stays something a person asks for.

use serde_json::{json, Value};
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const RUN: &str = "photo.remove.run";
/// The fact: `{ "collection", "files", "back" }` (`back` true: an undo put them back).
pub const CHANGED: &str = "photo.remove.changed";

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key).and_then(|x| serde_json::from_value(x.clone()).ok()).unwrap_or_default()
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let collection = c.msg.payload.get("collection").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("collection is required (the folder the photos are in)")?;
    let files = strings(&c.msg.payload, "files");
    if files.is_empty() {
        return Err("files is required: the photos to remove".into());
    }
    if files.iter().any(|f| f.contains('/') || f.contains('\\')) {
        return Err("files are bare filenames, as the collection holds them".into());
    }
    let live = c.cat.collections().map_err(|e| e.to_string())?.iter().any(|x| pathkey::canon(&x.0) == pathkey::canon(collection));
    if !live {
        return Err(format!("{collection} is not a collection"));
    }
    Ok(Run::Ops(change(collection, &files, super::actor_of(&c.msg.payload))))
}

/// The removal as one change and one undo step.
pub fn change(collection: &str, files: &[String], actor: Actor) -> Change {
    let (coll, fs) = (collection.to_string(), files.to_vec());
    Change {
        build: Box::new(move |_| Ok(vec![Op::RemoveFiles { collection: coll, files: fs, exclude: true }])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let n: usize = d.facts.iter().map(|f| if let Fact::Removed { files, .. } = f { files.len() } else { 0 }).sum();
            let photos = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
            format!("Remove {photos} from Storylight")
        }),
        reply: Box::new(move |_, d| {
            let removed: Vec<&String> = d.facts.iter().filter_map(|f| if let Fact::Removed { files, .. } = f { Some(files) } else { None }).flatten().collect();
            Ok(json!({ "count": removed.len(), "files": removed, "actor": actor }))
        }),
    }
}

pub const LIST: &str = "photo.removed.list";
pub const BACK: &str = "photo.restore.run";

/// `photo.removed.list`: the photos removed from Storylight, for the Settings list. Each says whether its file is still in the folder
/// (a removed photo whose file was since deleted outside Storylight cannot come back).
pub fn list(c: &Ctx) -> Result<Run, String> {
    let rows = c.cat.removed_list().map_err(|e| e.to_string())?;
    let removed: Vec<Value> = rows
        .iter()
        .map(|r| {
            let on_disk = std::path::Path::new(&r.collection).join(&r.filename).is_file();
            json!({ "collection": r.collection, "collection_name": r.collection_name, "filename": r.filename, "removed_at": r.removed_at, "on_disk": on_disk })
        })
        .collect();
    Ok(Run::Done(json!({ "count": removed.len(), "removed": removed })))
}

/// `photo.restore.run { collection, files }`: put removed photos back in Storylight (a person's act: no agent tool). Their sidecars are read
/// again, so the pick and edit the `.xmp` carries come back. Not an undo step (remove them again to undo it).
pub fn bring_back(c: &Ctx) -> Result<Run, String> {
    let collection = c.msg.payload.get("collection").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("collection is required (the folder the photos were in)")?;
    let files = strings(&c.msg.payload, "files");
    if files.is_empty() {
        return Err("files is required: the photos to bring back".into());
    }
    if files.iter().any(|f| f.contains('/') || f.contains('\\')) {
        return Err("files are bare filenames, as the collection holds them".into());
    }
    if super::actor_of(&c.msg.payload) == Actor::Assistant {
        return Err("Bringing removed photos back is a person's to do, in Settings.".into());
    }
    let live = c.cat.collections().map_err(|e| e.to_string())?.iter().any(|x| pathkey::canon(&x.0) == pathkey::canon(collection));
    if !live {
        return Err(format!("{collection} is not a collection"));
    }
    let back = c.cat.bring_back(collection, &files).map_err(|e| e.to_string())?;
    let skipped: Vec<&String> = files.iter().filter(|f| !back.iter().any(|b| b.eq_ignore_ascii_case(f))).collect();
    if !back.is_empty() {
        publish_changed(collection, &back, true);
    }
    Ok(Run::Done(json!({ "count": back.len(), "files": back, "skipped": skipped })))
}

/// Publish a removal (or its undo): what the Library and the Settings list repaint from.
pub fn publish_changed(collection: &str, files: &[String], back: bool) {
    crate::bus_bridge::publish(CHANGED, json!({ "collection": collection, "files": files, "back": back }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_bus::Message;
    use storylight_catalog::Catalog;

    fn cat(name: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("sl-remove-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("c.slcat"), None).unwrap().0
    }

    fn send(cat: &Catalog, topic: &str, payload: Value) -> Result<Value, String> {
        let m = Message::backend(topic, payload);
        crate::commands::execute(crate::commands::find(topic).unwrap(), cat, storylight_bus::bus(), &m)
    }

    /// Removing two photos is one undo step; the files are not touched; undo puts the rows back; a collection that is not one, no files,
    /// or a path in the name are refused; and the command has no MCP tool.
    #[test]
    fn removing_photos_is_one_undo_step_and_has_no_agent_tool() {
        let cat = cat("one-step");
        cat.collection_add("C:/photo-remove-test", "Shoot", "registered").unwrap();
        for p in ["c:/photo-remove-test/a.cr3", "c:/photo-remove-test/b.cr3", "c:/photo-remove-test/c.cr3"] {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let r = send(&cat, RUN, json!({ "collection": "C:/photo-remove-test", "files": ["a.cr3", "b.cr3"] })).unwrap();
        assert_eq!(r["count"], 2);
        assert_eq!(cat.history_list("library", 20).unwrap().len(), 1, "one undo step for both");
        assert!(!cat.flags_under("c:/photo-remove-test").unwrap().contains_key("c:/photo-remove-test/a.cr3"), "the row is gone");
        assert_eq!(cat.flags_under("c:/photo-remove-test").unwrap().get("c:/photo-remove-test/c.cr3"), Some(&1), "the other photo is untouched");
        send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(cat.flags_under("c:/photo-remove-test").unwrap().get("c:/photo-remove-test/a.cr3"), Some(&1), "undo puts the photo back as it was");
        assert!(send(&cat, RUN, json!({ "collection": "C:/nowhere", "files": ["a.cr3"] })).is_err(), "not a collection");
        assert!(send(&cat, RUN, json!({ "collection": "C:/photo-remove-test", "files": [] })).is_err(), "no files");
        assert!(send(&cat, RUN, json!({ "collection": "C:/photo-remove-test", "files": ["sub/a.cr3"] })).is_err(), "a bare filename");
        assert!(crate::commands::find(RUN).unwrap().mcp.is_none(), "no agent tool: removing a person's photos stays a person's action");
    }

    /// The Settings list names what was removed; Bring back puts a listed photo that is still on disk back (its sidecar's pick with it), skips
    /// the rest and names them; an agent may not, and neither command has an agent tool.
    #[test]
    fn the_removed_list_and_bring_back_work_and_have_no_agent_tool() {
        let d = std::env::temp_dir().join(format!("sl-bringback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let shoot = d.join("shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let coll = storylight_catalog::pathkey::canon_keep_case(&shoot.to_string_lossy());
        cat.collection_add(&coll, "Shoot", "registered").unwrap();
        for n in ["a.cr3", "b.cr3"] {
            std::fs::write(shoot.join(n), b"raw").unwrap();
            storylight_catalog::xmp::write_sidecar(&shoot.join(n), &storylight_catalog::xmp::SidecarState { flag: 1, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None }).unwrap();
        }
        cat.seed_dir_from_sidecars(&shoot).unwrap();
        send(&cat, RUN, json!({ "collection": coll, "files": ["a.cr3", "b.cr3"] })).unwrap();
        std::fs::remove_file(shoot.join("b.cr3")).unwrap();
        let l = send(&cat, LIST, json!({})).unwrap();
        assert_eq!(l["count"], 2);
        let on: Vec<(String, bool)> = l["removed"].as_array().unwrap().iter().map(|r| (r["filename"].as_str().unwrap().to_string(), r["on_disk"].as_bool().unwrap())).collect();
        assert!(on.contains(&("a.cr3".to_string(), true)) && on.contains(&("b.cr3".to_string(), false)), "{on:?}");
        let e = send(&cat, BACK, json!({ "collection": coll, "files": ["a.cr3"], "actor": "assistant" })).unwrap_err();
        assert!(e.contains("person"), "{e}");
        let r = send(&cat, BACK, json!({ "collection": coll, "files": ["a.cr3", "b.cr3"] })).unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert_eq!(r["skipped"], json!(["b.cr3"]), "the one whose file is gone is named");
        assert_eq!(cat.flags_under(&coll).unwrap().len(), 1, "a.cr3 is a photo again, its pick from the sidecar");
        assert!(crate::commands::find(LIST).unwrap().mcp.is_none() && crate::commands::find(BACK).unwrap().mcp.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}

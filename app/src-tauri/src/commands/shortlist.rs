//! `photo.shortlist.set` — put photos on a collection's shortlist, or take them off (#839).
//!
//! Request payload: `{ "paths": [..], "on": true | false, "actor"?: "user" | "assistant" }`. The shortlist is the photos to publish:
//! catalog only (`shortlist`, one row per photo, never written to a sidecar), independent of stacks and flags (adding or removing
//! changes no stack, no flag, no cover), and a collection's shortlist is the photos under its folder. One undo step for the whole
//! request; photos already in the state asked for are left out of the step, so doing the same thing twice records nothing. Every
//! change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "photo.shortlist.set";
/// The fact: `{ "path", "on" }`.
pub const CHANGED: &str = "photo.shortlist.changed";

/// Parse the request into the change it asks for.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let msg: &Message = c.msg;
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    if paths.is_empty() {
        return Err("paths is empty: name at least one photo".into());
    }
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot be on the shortlist: {p}"));
    }
    let on = msg.payload.get("on").and_then(Value::as_bool).ok_or("on is required: true (add) or false (remove)")?;
    let actor = super::actor_of(&msg.payload);
    let mut keys: Vec<String> = Vec::new();
    for p in &paths {
        let k = pathkey::canon(p);
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    Ok(Run::Ops(change(&keys, on, actor)))
}

/// The shortlist changes among some facts, as `(path, on)`.
fn changed_in(facts: &[Fact]) -> Vec<(String, bool)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Shortlist { path, on } => Some((path.clone(), *on)),
            _ => None,
        })
        .collect()
}

/// `on` for every path, one transaction and one undo step.
pub fn change(paths: &[String], on: bool, actor: Actor) -> Change {
    let ops: Vec<Op> = paths.iter().map(|p| Op::SetShortlist { path: p.clone(), on }).collect();
    Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let n = changed_in(&d.facts).len();
            let photos = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
            let what = if on { format!("Add {photos} to the shortlist") } else { format!("Remove {photos} from the shortlist") };
            match actor {
                Actor::Assistant => format!("Claude: {what}"),
                _ => what,
            }
        }),
        reply: Box::new(move |_, d| {
            let changed = changed_in(&d.facts);
            Ok(json!({
                "count": changed.len(),
                "on": on,
                "paths": changed.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "actor": actor,
            }))
        }),
    }
}

/// Publish a shortlist change, what the mark, the count and the Shortlist view repaint from.
pub fn publish_changed(path: &str, on: bool) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "on": on }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(name: &str) -> (std::path::PathBuf, storylight_catalog::Catalog) {
        let d = std::env::temp_dir().join(format!("sl-shortlist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let c = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        (d, c)
    }

    fn send(cat: &storylight_catalog::Catalog, topic: &str, payload: Value) -> Result<Value, String> {
        let m = Message::backend(topic, payload);
        crate::commands::execute(crate::commands::find(topic).unwrap(), cat, storylight_bus::bus(), &m)
    }

    fn steps(c: &storylight_catalog::Catalog) -> usize {
        c.history_list("library", 20).unwrap().len()
    }

    /// Three photos are one undo step; the same request again records nothing; undo and redo move all three; a photo that is
    /// not a photo, or a missing `on`, is refused and changes nothing.
    #[test]
    fn shortlisting_three_photos_is_one_undo_step_and_the_same_again_is_nothing() {
        let (d, cat) = cat("undo");
        let paths = ["c:/shoot/a.cr3", "c:/shoot/b.cr3", "c:/shoot/c.cr3"];
        for p in paths {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let before = steps(&cat);
        let r = send(&cat, TOPIC, json!({ "paths": paths, "on": true })).unwrap();
        assert_eq!(r["count"], 3);
        assert_eq!(cat.shortlist_under("").unwrap().len(), 3);
        assert_eq!(steps(&cat), before + 1, "three photos, one step");
        assert_eq!(send(&cat, TOPIC, json!({ "paths": paths, "on": true })).unwrap()["count"], 0, "again: nothing");
        send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert!(cat.shortlist_under("").unwrap().is_empty(), "one undo takes all three off");
        send(&cat, "history.redo", json!({ "scope": "library" })).unwrap();
        assert_eq!(cat.shortlist_under("").unwrap().len(), 3, "redo puts them back");
        assert_eq!(send(&cat, TOPIC, json!({ "paths": [paths[0]], "on": false })).unwrap()["count"], 1);
        assert_eq!(cat.shortlist_under("").unwrap().len(), 2);
        let n = steps(&cat);
        assert!(send(&cat, TOPIC, json!({ "paths": ["c:/shoot/notes.txt"], "on": true })).is_err(), "not a photo");
        assert!(send(&cat, TOPIC, json!({ "paths": paths })).is_err(), "a missing on must not guess");
        assert!(send(&cat, TOPIC, json!({ "paths": [], "on": true })).is_err());
        assert_eq!(steps(&cat), n, "a refused request records nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A collection's shortlist is the photos under its folder: a sibling collection's are untouched, and the shortlist changes
    /// no flag (independent of flags) and leaves the sidecar queue alone.
    #[test]
    fn a_shortlist_is_per_folder_and_changes_no_flag() {
        let (d, cat) = cat("scope");
        cat.set_flag(&storylight_ingest::location::File::parse("c:/one/a.cr3").unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse("c:/two/b.cr3").unwrap(), -1, Actor::User, SeqId::next()).unwrap();
        send(&cat, TOPIC, json!({ "paths": ["c:/one/a.cr3", "c:/two/b.cr3"], "on": true })).unwrap();
        assert_eq!(cat.shortlist_under("c:/one").unwrap().into_iter().collect::<Vec<_>>(), ["c:/one/a.cr3"]);
        assert_eq!(cat.shortlist_under("c:/two").unwrap().into_iter().collect::<Vec<_>>(), ["c:/two/b.cr3"]);
        assert_eq!(cat.shortlist_under("c:/o").unwrap().len(), 0, "a folder's prefix is not enough");
        assert_eq!(cat.flags_under("c:/one").unwrap().get("c:/one/a.cr3"), Some(&1), "the flag is as it was");
        assert_eq!(cat.flags_under("c:/two").unwrap().get("c:/two/b.cr3"), Some(&-1), "a reject can be on the shortlist");
        let _ = std::fs::remove_dir_all(&d);
    }
}

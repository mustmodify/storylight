//! `photo.tag.set` — correct the tags of photos by hand (#691).
//!
//! Request payload: `{ "paths": [..], "add"?: [..], "remove"?: [..], "clear"?: [..], "dry_run"?: bool, "actor"?: "user" | "assistant" }`.
//! Tags themselves are never stored: they are derived from the analysis on read ([`FrameTags`]). A correction is the small
//! stored list this request edits, applied on top by `FrameTags::corrected`, so search, the listings and the Tags card
//! all follow it, and re-measuring never loses it. `add` gives a photo a tag the analysis did not, `remove` takes away one
//! it did (or undoes a hand-added one), `clear` puts a tag back to the analysis's own word. Every photo and tag in one
//! request is one undo step; `dry_run` answers with what would change and writes nothing. Corrections live in the
//! catalog only; nothing goes to the sidecar.
//! Every change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId, TagEdit};
use storylight_library::tags::{normalise_tag, FrameTags};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "photo.tag.set";
/// The fact: `{ "path", "tag", "edit" }`, `edit` `"add"`, `"remove"` or null once the correction is gone.
pub const CHANGED: &str = "photo.tag.changed";

/// The tags a request names under `key`, normalised ([`normalise_tag`]); a missing key names none. A value that is not a
/// list of text is an error, never a silent skip.
fn tags_of(payload: &Value, key: &str) -> Result<Vec<String>, String> {
    let Some(v) = payload.get(key).filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let list = v.as_array().ok_or_else(|| format!("{key} must be a list of tags"))?;
    let mut out: Vec<String> = Vec::new();
    for item in list {
        let word = item.as_str().ok_or_else(|| format!("{key} must be a list of tags (text)"))?;
        let tag = normalise_tag(word)?;
        if !out.contains(&tag) {
            out.push(tag);
        }
    }
    Ok(out)
}

/// What the request asks, for each tag: the edit it should end up with (`None`: no correction).
#[derive(Debug, PartialEq)]
pub struct Wanted {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub clear: Vec<String>,
}

/// Parse the request's tags. A tag named twice (in `add` and `remove`, say) is an error, and so is a request that names
/// none.
pub fn wanted(payload: &Value) -> Result<Wanted, String> {
    let w = Wanted { add: tags_of(payload, "add")?, remove: tags_of(payload, "remove")?, clear: tags_of(payload, "clear")? };
    if w.add.is_empty() && w.remove.is_empty() && w.clear.is_empty() {
        return Err("name at least one tag in add, remove or clear".into());
    }
    let all: Vec<&String> = w.add.iter().chain(&w.remove).chain(&w.clear).collect();
    if let Some(t) = all.iter().find(|t| all.iter().filter(|u| u == t).count() > 1) {
        return Err(format!("{t} is named more than once: add, remove and clear each take their own tags"));
    }
    Ok(w)
}

/// The correction `edit` a photo's `tag` should end up with, given whether the analysis itself gives the tag: adding what
/// the analysis gives clears a removal and stores nothing; removing what the analysis does not give just drops a hand
/// addition (a removal of a tag the photo has not is not stored).
pub fn target(derived_has: bool, add: bool, remove: bool) -> Option<TagEdit> {
    match (add, remove) {
        (true, _) => (!derived_has).then_some(TagEdit::Add),
        (_, true) => derived_has.then_some(TagEdit::Remove),
        _ => None,
    }
}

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
        return Err(format!("not a photo, so it cannot have tags: {p}"));
    }
    let w = wanted(&msg.payload)?;
    let actor = super::actor_of(&msg.payload);
    let mut ops: Vec<Op> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in &paths {
        let key = pathkey::canon(p);
        if !seen.insert(key.clone()) {
            continue;
        }
        let (exif, stats) = storylight_ingest::location::File::parse(&key).ok().and_then(|f| c.cat.photo_record(&f).ok().flatten()).map(|r| (r.exif_json, r.stats_json)).unwrap_or_default();
        let derived = FrameTags::stored(&key, exif.as_deref(), stats.as_deref(), &Default::default()).all();
        for (tags, add, remove) in [(&w.add, true, false), (&w.remove, false, true), (&w.clear, false, false)] {
            for tag in tags {
                let edit = target(derived.contains(tag), add, remove);
                ops.push(Op::SetTag { path: key.clone(), tag: tag.clone(), edit });
            }
        }
    }
    if msg.payload.get("dry_run").and_then(Value::as_bool).unwrap_or(false) {
        let planned: Vec<Value> = ops
            .iter()
            .filter_map(|op| match op {
                Op::SetTag { path, tag, edit } => {
                    let now = storylight_ingest::location::File::parse(path).ok().and_then(|f| c.cat.tag_edits_of(&f).ok()).and_then(|m| m.get(tag).copied());
                    (now != *edit).then(|| json!({ "path": path, "tag": tag, "edit": edit.map(TagEdit::as_str) }))
                }
                _ => None,
            })
            .collect();
        return Ok(Run::Done(json!({ "dry_run": true, "count": planned.iter().filter_map(|p| p["path"].as_str()).collect::<std::collections::HashSet<_>>().len(), "changes": planned })));
    }
    let said = [("", &w.add), ("-", &w.remove)]
        .iter()
        .flat_map(|(sign, tags)| tags.iter().map(move |t| format!("{sign}{t}")))
        .chain(w.clear.iter().map(|t| format!("reset {t}")))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Run::Ops(change(ops, said, actor)))
}

/// The tag corrections among some facts, as `(path, tag, edit)`.
fn changed_in(facts: &[Fact]) -> Vec<(String, String, Option<TagEdit>)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Tag { path, tag, edit } => Some((path.clone(), tag.clone(), *edit)),
            _ => None,
        })
        .collect()
}

/// `ops` as one transaction and one undo step. A correction already in place is left out of the step, so asking for
/// the same one twice records nothing.
pub fn change(ops: Vec<Op>, said: String, actor: Actor) -> Change {
    Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let mut paths: Vec<String> = changed_in(&d.facts).into_iter().map(|c| c.0).collect();
            paths.sort();
            paths.dedup();
            let n = paths.len();
            if n > 1 { format!("Tag {n} photos: {said}") } else { format!("Tag: {said}") }
        }),
        reply: Box::new(move |_, d| {
            let changed = changed_in(&d.facts);
            let mut paths: Vec<&String> = changed.iter().map(|c| &c.0).collect();
            paths.sort();
            paths.dedup();
            Ok(json!({
                "count": paths.len(),
                "changes": changed.iter().map(|(p, t, e)| json!({ "path": p, "tag": t, "edit": e.map(TagEdit::as_str) })).collect::<Vec<_>>(),
                "actor": actor,
            }))
        }),
    }
}

/// Publish a tag correction, what the Tags card and anything else showing a photo's tags repaints from.
pub fn publish_changed(path: &str, tag: &str, edit: Option<TagEdit>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "tag": tag, "edit": edit.map(TagEdit::as_str) }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_normalised_tags_each_once_and_at_least_one() {
        let w = wanted(&json!({ "add": ["Sports Ball", "sports-ball"], "remove": ["dark-corners"] })).unwrap();
        assert_eq!((w.add, w.remove, w.clear), (vec!["sports-ball".to_string()], vec!["dark-corners".to_string()], vec![]));
        assert!(wanted(&json!({})).is_err(), "nothing named");
        assert!(wanted(&json!({ "add": [] })).is_err());
        assert!(wanted(&json!({ "add": ["  "] })).is_err(), "an empty tag is an error, not a skipped one");
        assert!(wanted(&json!({ "add": ["bird"], "remove": ["Bird"] })).is_err(), "the same tag in two lists");
        assert!(wanted(&json!({ "add": "bird" })).is_err() && wanted(&json!({ "add": [5] })).is_err());
    }

    /// What a dry run would write, and that it writes nothing.
    #[test]
    fn a_dry_run_reports_the_changes_and_writes_nothing() {
        let d = std::env::temp_dir().join(format!("sl-tag-dry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let a = "c:/shoot/a.cr3";
        cat.set_flag(&storylight_ingest::location::File::parse(a).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        let steps = |c: &storylight_catalog::Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        let m = Message::backend(TOPIC, json!({ "paths": [a], "add": ["bird"], "dry_run": true }));
        let spec = crate::commands::find(TOPIC).unwrap();
        let r = crate::commands::execute(spec, &cat, storylight_bus::bus(), &m).unwrap();
        assert_eq!((r["dry_run"].clone(), r["count"].clone()), (json!(true), json!(1)));
        assert_eq!(r["changes"][0]["tag"], "bird");
        assert!(cat.tag_edits_of(&storylight_ingest::location::File::parse(a).unwrap()).unwrap().is_empty() && steps(&cat) == before, "a dry run writes nothing and records no step");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_target_edit_stores_only_what_differs_from_the_analysis() {
        assert_eq!(target(false, true, false), Some(TagEdit::Add), "a tag the analysis lacks");
        assert_eq!(target(true, true, false), None, "adding what the analysis gives only lifts a removal");
        assert_eq!(target(true, false, true), Some(TagEdit::Remove));
        assert_eq!(target(false, false, true), None, "removing what the photo lacks (or a hand addition) stores nothing");
        assert_eq!(target(true, false, false), None, "clear");
    }
}

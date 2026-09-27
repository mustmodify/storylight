//! `photo.caption.set` — set or clear the caption of photos (#529).
//!
//! Request payload: `{ "paths": [..], "caption": "text" | null, "actor"?: "user" | "assistant" }`.
//! An empty or blank caption clears it. A caption is text the user wrote about a photo; it is in
//! the catalog (`photos.caption`), searchable, and travels to the sidecar as `dc:description`.
//! Every caption change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Run};

pub const TOPIC: &str = "photo.caption.set";
/// The fact: `{ "path", "caption" }`, `caption` null when cleared.
pub const CHANGED: &str = "photo.caption.changed";

/// The longest caption kept, in characters: a caption is a line or a short paragraph, and the sidecar
/// carries it whole.
pub const MAX_CAPTION_CHARS: usize = 2000;

/// The request's `caption`: text (trimmed; blank clears) or `null`. Anything else is an error, never a
/// silent clear.
pub fn caption_of(v: Option<&Value>) -> Result<Option<String>, String> {
    match v {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.chars().count() > MAX_CAPTION_CHARS {
                return Err(format!("the caption is {} characters; at most {MAX_CAPTION_CHARS}", t.chars().count()));
            }
            Ok((!t.is_empty()).then(|| t.to_string()))
        }
        _ => Err("caption is required: the text, or null (or \"\") to clear it".into()),
    }
}

/// Parse the request into the change it asks for.
pub fn run(msg: &Message) -> Result<Run, String> {
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    if paths.is_empty() {
        return Err("paths is empty: name at least one photo".into());
    }
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot have a caption: {p}"));
    }
    let caption = caption_of(msg.payload.get("caption"))?;
    let actor = super::actor_of(&msg.payload);
    Ok(Run::Ops(change(&paths, caption, actor)))
}

/// The captions among some facts, as `(path, caption)`.
fn changed_in(facts: &[Fact]) -> Vec<(String, Option<String>)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Caption { path, caption } => Some((path.clone(), caption.clone())),
            _ => None,
        })
        .collect()
}

/// `caption` on every path, one transaction and one undo step. Photos already carrying it are left
/// alone, so setting the same caption twice records nothing.
pub fn change(paths: &[String], caption: Option<String>, actor: Actor) -> Change {
    let mut ops: Vec<Op> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let key = pathkey::canon(p);
        if seen.insert(key.clone()) {
            ops.push(Op::SetCaption { path: key, caption: caption.clone() });
        }
    }
    let (for_label, for_reply) = (caption.clone(), caption);
    Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let n = changed_in(&d.facts).len();
            let what = if for_label.is_some() { "Caption" } else { "Clear caption" };
            if n > 1 { format!("{what} on {n} photos") } else { what.to_string() }
        }),
        reply: Box::new(move |_, d| {
            let changed = changed_in(&d.facts);
            Ok(json!({
                "count": changed.len(),
                "caption": for_reply,
                "paths": changed.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "actor": actor,
            }))
        }),
    }
}

/// Publish a caption change, what the Info card and anything else showing the caption repaints from.
pub fn publish_changed(path: &str, caption: Option<&str>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "caption": caption }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caption_is_text_or_null_and_blank_clears() {
        assert_eq!(caption_of(Some(&json!("  misty morning "))).unwrap().as_deref(), Some("misty morning"));
        assert_eq!(caption_of(Some(&json!("   "))).unwrap(), None);
        assert_eq!(caption_of(Some(&Value::Null)).unwrap(), None);
        assert!(caption_of(None).is_err(), "a missing caption is not a clear");
        assert!(caption_of(Some(&json!(5))).is_err());
        assert!(caption_of(Some(&json!("x".repeat(MAX_CAPTION_CHARS + 1)))).is_err());
    }
}

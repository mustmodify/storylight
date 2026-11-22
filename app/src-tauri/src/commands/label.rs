//! `photo.label.set` — set or clear the colour label of photos (#111).
//!
//! Request payload: `{ "paths": [..], "label": "red" | "yellow" | "green" | "blue" | "purple" | null,
//! "actor"?: "user" | "assistant" }`. A colour label is one of the catalog's five slots; it is in the catalog
//! (`photos.label_slot`) and travels to the sidecar as `xmp:Label` under the slot's name, which Lightroom shows
//! as that colour when its own label set uses the same word. One undo step for the whole request. Every label
//! change, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{color_word_slot, pathkey, Actor, Fact, Op, SeqId};

use super::history;
use crate::commands::{Change, Run};

pub const TOPIC: &str = "photo.label.set";
/// The fact: `{ "path", "label" }`, `label` the colour word, null when cleared.
pub const CHANGED: &str = "photo.label.changed";

/// The colour words, in slot order (slot 1 is `COLORS[0]`).
pub const COLORS: [&str; 5] = ["red", "yellow", "green", "blue", "purple"];

/// The request's `label`: a colour word, or `null` to clear. Nothing else: a missing or misspelt label is an
/// error, never a silent clear.
pub fn slot_of_word(v: Option<&Value>) -> Result<Option<u8>, String> {
    match v {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if COLORS.contains(&s.as_str()) => Ok(color_word_slot(s)),
        _ => Err(format!("label is required: one of {} or null (clear)", COLORS.join(", "))),
    }
}

/// The colour word of a slot, as a request and a fact carry it.
pub fn word_of_slot(slot: Option<u8>) -> Value {
    slot.and_then(|s| COLORS.get(usize::from(s).wrapping_sub(1))).map_or(Value::Null, |w| json!(w))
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
    // The sidecar drain writes an .xmp beside whatever path a label names, so only photos are labelled.
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot have a color label: {p}"));
    }
    let slot = slot_of_word(msg.payload.get("label"))?;
    let actor = super::actor_of(&msg.payload);
    Ok(Run::Ops(change(&paths, slot, actor)))
}

/// The labels among some facts, as `(path, slot)`.
fn changed_in(facts: &[Fact]) -> Vec<(String, Option<u8>)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Label { path, slot } => Some((path.clone(), *slot)),
            _ => None,
        })
        .collect()
}

/// `slot` on every path, one transaction and one undo step. Photos already carrying it are left alone, so
/// setting the same label twice records nothing.
pub fn change(paths: &[String], slot: Option<u8>, actor: Actor) -> Change {
    let mut ops: Vec<Op> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let key = pathkey::canon(p);
        if seen.insert(key.clone()) {
            ops.push(Op::SetLabel { path: key, slot });
        }
    }
    Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let n = changed_in(&d.facts).len();
            let what = match word_of_slot(slot).as_str() {
                Some(w) => format!("Label {w}"),
                None => "Clear color label".to_string(),
            };
            let what = if n > 1 { format!("{what} on {n} photos") } else { what };
            match actor {
                Actor::Assistant => format!("Claude: {what}"),
                _ => what,
            }
        }),
        reply: Box::new(move |_, d| {
            let changed = changed_in(&d.facts);
            Ok(json!({
                "count": changed.len(),
                "label": word_of_slot(slot),
                "paths": changed.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "actor": actor,
            }))
        }),
    }
}

/// Publish a label change, what the tiles and the Info card repaint from.
pub fn publish_changed(path: &str, slot: Option<u8>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "label": word_of_slot(slot) }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_a_colour_word_or_null_and_nothing_else() {
        for (i, w) in COLORS.iter().enumerate() {
            assert_eq!(slot_of_word(Some(&json!(w))), Ok(Some(i as u8 + 1)));
            assert_eq!(word_of_slot(Some(i as u8 + 1)), json!(w));
        }
        assert_eq!(slot_of_word(Some(&Value::Null)), Ok(None));
        assert_eq!(word_of_slot(None), Value::Null);
        for bad in [json!(1), json!("Red"), json!("pink"), json!(""), json!(true)] {
            assert!(slot_of_word(Some(&bad)).is_err(), "{bad} must be refused");
        }
        assert!(slot_of_word(None).is_err(), "a missing label must not clear");
    }

    #[test]
    fn a_path_that_is_not_a_photo_is_refused() {
        let msg = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/notes.txt"], "label": "red" }));
        assert!(run(&msg).is_err());
        assert!(run(&Message::backend(TOPIC, json!({ "paths": [], "label": "red" }))).is_err());
        assert!(run(&Message::backend(TOPIC, json!({ "paths": ["E:/Photos/a.CR3"], "label": "red" }))).is_ok());
    }
}

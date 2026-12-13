//! `photo.flag.set` — set or clear the pick/keep/reject flag on photos.
//!
//! Request payload: `{ "paths": [..], "flag": "pick" | "keep" | "reject" | null, "actor"?: "user" |
//! "assistant", "seq"?: "<guid>" }`. The reply lists what actually changed.
//! Every flag change, whatever caused it (this request, an undo, a redo),
//! publishes [`CHANGED`] so any screen showing those photos repaints.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Fact, Op, SeqId};

use super::history;
use crate::commands::{apply_change, Run};

pub const TOPIC: &str = "photo.flag.set";
/// The fact: `{ "changes": [{path, before, after}], "by": <message id>, "actor" }`.
pub const CHANGED: &str = "photo.flag.changed";
/// The `last_change` field flags are checked under.
pub const FIELD: &str = storylight_catalog::ops::FLAG;

/// One photo's flag change. `path` is canonical (the UI's flag-map key).
pub use storylight_catalog::FlagChange as Change;

/// The request's `flag`: `"pick"`, `"keep"`, `"reject"`, or `null` to clear (the photo is undecided again). Nothing else:
/// a missing or misspelt flag is an error, never a silent clear.
pub fn flag_of_word(v: Option<&Value>) -> Result<i8, String> {
    match v {
        Some(Value::String(s)) if s == "pick" => Ok(1),
        Some(Value::String(s)) if s == "keep" => Ok(2),
        Some(Value::String(s)) if s == "reject" => Ok(-1),
        Some(Value::Null) => Ok(0),
        _ => Err("flag is required: \"pick\", \"keep\", \"reject\" or null (clear)".into()),
    }
}

/// The word for a flag value, as a request carries it.
pub fn word_of_flag(f: i8) -> Value {
    match f {
        1 => json!("pick"),
        2 => json!("keep"),
        -1 => json!("reject"),
        _ => Value::Null,
    }
}

/// Parse the request into the change it asks for.
pub fn run(msg: &Message) -> Result<Run, String> {
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    // The sidecar drain writes an .xmp beside whatever path a flag names, so only photos are flagged.
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot be flagged: {p}"));
    }
    let flag = flag_of_word(msg.payload.get("flag"))?;
    let actor = super::actor_of(&msg.payload);
    let seq = SeqId::or_new(msg.payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));
    Ok(Run::Ops(change(&paths, flag, actor, seq)))
}

/// The flag changes among some facts.
pub fn changes_of(facts: &[Fact]) -> Vec<Change> {
    facts
        .iter()
        .find_map(|f| match f {
            Fact::Flags(c) => Some(c.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The change: `flag` on every path, one transaction (a rubber-band flag of 40
/// frames is one commit, all-or-nothing). Photos already at `flag` are left
/// alone, so pressing P on a pick records nothing to undo.
pub fn change(paths: &[String], flag: i8, actor: Actor, seq: SeqId) -> crate::commands::Change {
    let mut ops: Vec<Op> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let key = pathkey::canon(p);
        if seen.insert(key.clone()) {
            ops.push(Op::SetFlag { path: key, flag });
        }
    }
    crate::commands::Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq,
        cause: "update",
        label: Box::new(move |d| label(flag, changes_of(&d.facts).len(), actor)),
        reply: Box::new(move |_, d| {
            let changes = changes_of(&d.facts);
            storylight_bus::timing::size(changes.len() as u64);
            Ok(json!({
                "changes": changes, "count": changes.len(), "flag": word_of_flag(flag),
                "actor": actor, "seq": seq.to_string()
            }))
        }),
    }
}

/// Make the change on its own (no request): the flag changes it made.
pub fn set(
    cat: &Catalog,
    msg_id: &str,
    paths: &[String],
    flag: i8,
    actor: Actor,
    seq: SeqId,
) -> anyhow::Result<Vec<Change>> {
    apply_change(cat, TOPIC, msg_id, change(paths, flag, actor, seq))
        .map(|d| changes_of(&d.facts))
        .map_err(anyhow::Error::msg)
}

pub fn publish_changed(changes: &[Change], by: &str, actor: Actor) {
    if !changes.is_empty() {
        crate::bus_bridge::publish(CHANGED, json!({ "changes": changes, "by": by, "actor": actor }));
    }
}

/// "Pick 3 frames", "Claude: Reject 1 frame", "Unflag 2 frames".
fn label(flag: i8, n: usize, actor: Actor) -> String {
    let frames = if n == 1 { "1 frame".to_string() } else { format!("{n} frames") };
    let what = match flag {
        1 => format!("Pick {frames}"),
        -1 => format!("Reject {frames}"),
        _ => format!("Unflag {frames}"),
    };
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// XMP-21: a flag on a path that is not a photo is refused, so the sidecar drain never
    /// writes an .xmp beside a text file or a document.
    #[test]
    fn a_path_that_is_not_a_photo_is_refused() {
        let msg = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/notes.txt"], "flag": "pick" }));
        match run(&msg) {
            Err(e) => assert!(e.contains("notes.txt"), "{e}"),
            Ok(_) => panic!("a flag on a text file must be refused"),
        }
        let mixed = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/a.CR3", "E:/Photos/readme.md"], "flag": "pick" }));
        assert!(run(&mixed).is_err(), "one bad path refuses the whole request");
        let photos = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/a.CR3", "E:/Photos/b.jpg", "E:/Photos/c.dng"], "flag": "pick" }));
        assert!(run(&photos).is_ok());
    }

    /// The request names the flag in words, with null for none; a number or a
    /// missing flag is refused rather than read as a clear.
    #[test]
    fn the_flag_is_pick_reject_or_null_and_nothing_else() {
        assert_eq!(flag_of_word(Some(&json!("pick"))), Ok(1));
        assert_eq!(flag_of_word(Some(&json!("keep"))), Ok(2), "JW's middle flag, in his word");
        assert_eq!(word_of_flag(2), json!("keep"));
        assert_eq!(word_of_flag(0), Value::Null, "undecided is no flag");
        assert_eq!(flag_of_word(Some(&json!("reject"))), Ok(-1));
        assert_eq!(flag_of_word(Some(&Value::Null)), Ok(0));
        for bad in [json!(1), json!(-1), json!(0), json!("clear"), json!("Pick"), json!("")] {
            assert!(flag_of_word(Some(&bad)).is_err(), "{bad} must be refused");
        }
        assert!(flag_of_word(None).is_err(), "a missing flag must not clear");
        for f in [1, -1, 0] {
            assert_eq!(flag_of_word(Some(&word_of_flag(f))), Ok(f));
        }
    }
}

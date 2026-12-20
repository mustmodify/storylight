//! `label.name.set` — name a colour label (#665).
//!
//! Request payload: `{ "color": "red" | "yellow" | "green" | "blue" | "purple", "name": "…", "actor"?: "user" }`. The five
//! slots keep their colours (which are Lightroom's words); only the NAME is the user's. The name is what the sidecar of every
//! photo carrying the slot says as `xmp:Label`, so Lightroom shows the colour only if its own label set uses the same name
//! (the help line in Settings says so). One undo step. An empty name, another slot's name (whatever the case), a name over
//! [`storylight_catalog::LABEL_NAME_MAX`] characters or with a control character is refused with a plain reason. Every
//! rename, whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Fact, Op, SeqId};

use super::history;
use super::label::{slot_of_word, word_of_slot};
use crate::commands::{Change, Run};

pub const TOPIC: &str = "label.name.set";
/// The fact: `{ "color", "name" }`.
pub const CHANGED: &str = "label.name.changed";

/// Parse the request into the change it asks for.
pub fn run(msg: &Message) -> Result<Run, String> {
    // `null` would mean "no label" for photo.label.set; here a colour is always needed.
    let slot = match msg.payload.get("color") {
        Some(Value::String(_)) => slot_of_word(msg.payload.get("color"))?,
        _ => None,
    }
    .ok_or("color is required: one of red, yellow, green, blue, purple")?;
    let name = msg.payload.get("name").and_then(Value::as_str).ok_or("name is required (the label's new name)")?;
    Ok(Run::Ops(change(slot, name, super::actor_of(&msg.payload))))
}

/// The change: slot `slot` is called `name`.
pub fn change(slot: u8, name: &str, actor: Actor) -> Change {
    let name = name.trim().to_string();
    let (shown, reply_name) = (name.clone(), name.clone());
    Change {
        build: Box::new(move |_| Ok(vec![Op::SetLabelName { slot, name: name.clone() }])),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| {
            let color = word_of_slot(Some(slot)).as_str().unwrap_or("color").to_string();
            let what = format!("Name the {color} label \"{shown}\"");
            match actor {
                Actor::Assistant => format!("Claude: {what}"),
                _ => what,
            }
        }),
        reply: Box::new(move |_, d| {
            Ok(json!({ "color": word_of_slot(Some(slot)), "name": reply_name, "changed": d.facts.iter().any(|f| matches!(f, Fact::LabelName { .. })) }))
        }),
    }
}

/// Publish a rename, what Settings and the tooltips repaint from.
pub fn publish_changed(slot: u8, name: &str) {
    crate::bus_bridge::publish(CHANGED, json!({ "color": word_of_slot(Some(slot)), "name": name }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{execute, find};
    use storylight_catalog::Catalog;

    fn fresh(tag: &str) -> (Catalog, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("sl-label-name-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        (Catalog::open_at(&d.join("c.slcat"), None).unwrap().0, d)
    }

    fn names(cat: &Catalog) -> Vec<String> {
        cat.labels().unwrap().into_iter().map(|l| l.name).collect()
    }

    /// A rename is one undo step, undo and redo put it back, a repeat records nothing, and the next sidecar write of a
    /// photo carrying the label says the new name.
    #[test]
    fn a_rename_is_one_undo_step_and_the_next_sidecar_write_carries_the_name() {
        let (cat, d) = fresh("round-trip");
        let a = "c:/shoot/a.cr3";
        cat.set_flag(&storylight_ingest::location::File::parse(a).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        let label = Message::backend("photo.label.set", json!({"paths": [a], "label": "red"}));
        execute(find("photo.label.set").unwrap(), &cat, storylight_bus::bus(), &label).unwrap();
        let spec = find(TOPIC).expect("label.name.set is a command");
        let send = |color: &str, name: &str| execute(spec, &cat, storylight_bus::bus(), &Message::backend(TOPIC, json!({"color": color, "name": name})));
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);

        assert_eq!(send("red", "  Keepers ").unwrap()["name"], "Keepers", "the name is trimmed");
        assert_eq!(names(&cat)[0], "Keepers");
        assert_eq!(steps(&cat), before + 1, "one step");
        assert_eq!(cat.sidecar_state(a).unwrap().0.label.as_deref(), Some("Keepers"), "the sidecar says the new name");
        assert_eq!(send("red", "Keepers").unwrap()["changed"], false, "the same name changes nothing");
        assert_eq!(steps(&cat), before + 1, "...and is not a step");

        let undo = Message::backend("history.undo", json!({"scope": "library"}));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!(names(&cat)[0], "Red", "undo puts the name back");
        assert_eq!(cat.sidecar_state(a).unwrap().0.label.as_deref(), Some("Red"));
        let redo = Message::backend("history.redo", json!({"scope": "library"}));
        execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        assert_eq!(names(&cat)[0], "Keepers");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An empty name, another label's name, a word that is not one of the five colours and a missing name are refused
    /// with a reason a person can read, and nothing is recorded.
    #[test]
    fn an_empty_or_duplicate_name_is_refused_with_a_plain_reason() {
        let (cat, d) = fresh("refused");
        let spec = find(TOPIC).unwrap();
        let send = |p: Value| execute(spec, &cat, storylight_bus::bus(), &Message::backend(TOPIC, p));
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let err = send(json!({"color": "red", "name": "   "})).unwrap_err();
        assert!(err.contains("empty"), "{err}");
        let err = send(json!({"color": "red", "name": "yellow"})).unwrap_err();
        assert!(err.contains("already called Yellow"), "{err}");
        assert!(send(json!({"color": "pink", "name": "x"})).is_err(), "not one of the five colours");
        assert!(send(json!({"color": null, "name": "x"})).is_err(), "a colour is always needed, null is not a clear here");
        assert!(send(json!({"color": "red"})).is_err(), "no name");
        assert_eq!(names(&cat), ["Red", "Yellow", "Green", "Blue", "Purple"]);
        assert_eq!(steps(&cat), 0, "nothing recorded");
        let _ = std::fs::remove_dir_all(&d);
    }
}

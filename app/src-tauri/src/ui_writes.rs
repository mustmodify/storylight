//! The UI's small catalog writes, as requests on one lane (audit MSG-43, #166(d)).
//!
//! Eight Tauri commands wrote the catalog (or the log) on the window's thread
//! because their order matters: the last edit must win. Written there, one that
//! waits for the catalog's writer (a background job holds it for seconds) freezes
//! the window. Here each is a request to a receiver (CONTRIBUTING §6b, "direct
//! message and forget"): the UI sends it with `Bus.request`, the one hand-off
//! command `bus_request` queues it in the order sent, and this lane serves the
//! requests in that order on its own thread. `<topic>/done` or `/failed` is the
//! reply, as for every request.
//!
//! The ids follow the rule in docs/design/commands-and-ops.md §3.3a. They are not
//! rows of [`crate::commands::COMMANDS`]: those are things a user or an agent asks
//! for, with labels, keys and a history entry; these are the shell saving its own
//! state, with no undo and nothing to offer over MCP.

use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_bus::{bus, Bus, Message, Receiver};
use storylight_catalog::Catalog;

/// A line for the log, from the UI's `slog`: `{level, msg}`.
pub const LOG_ADD: &str = "ui.log.add";
/// A collection opened: `{path}` (the recent list keeps 20).
pub const RECENT_COLLECTION_ADD: &str = "recent.collection.add";
/// A photo opened: `{path}` (the recent list keeps 60).
pub const RECENT_PHOTO_ADD: &str = "recent.photo.add";
/// Where the UI was when it closed: `{json}`.
pub const LOCATION_SET: &str = "ui.location.set";
/// The user's key bindings: `{json}`.
pub const KEYMAP_SET: &str = "keymap.set";
/// A photo's whole Develop edit, as the sliders hold it: `{path, edit}`.
pub const DEVELOP_EDIT_SET: &str = "develop.edit.set";
/// The import settings: `{settings}`.
pub const INGEST_SETTINGS_SET: &str = "ingest.settings.set";
/// An event's name at import: `{key, name}`.
pub const INGEST_NAME_SET: &str = "ingest.name.set";

pub const TOPICS: &[&str] = &[
    LOG_ADD,
    RECENT_COLLECTION_ADD,
    RECENT_PHOTO_ADD,
    LOCATION_SET,
    KEYMAP_SET,
    DEVELOP_EDIT_SET,
    INGEST_SETTINGS_SET,
    INGEST_NAME_SET,
];

static RECEIVERS: OnceLock<Vec<Receiver>> = OnceLock::new();

/// Register the lane. Call once, after the catalog is open.
pub fn init(cat: Arc<Catalog>) {
    let _ = RECEIVERS.set(init_on(bus(), cat));
}

/// [`init`] on a given bus.
pub fn init_on(bus: &Bus, cat: Arc<Catalog>) -> Vec<Receiver> {
    bus.receive_lane(TOPICS, move |m| handle(&cat, m))
}

fn text<'a>(m: &'a Message, field: &str) -> Result<&'a str, String> {
    m.payload.get(field).and_then(Value::as_str).ok_or_else(|| format!("{}: {field} (text) is required", m.topic))
}

fn handle(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let err = |e: anyhow::Error| e.to_string();
    match m.topic.as_str() {
        LOG_ADD => {
            crate::applog::ui_line(text(m, "level")?, text(m, "msg")?);
        }
        // A recent list that could not be written is not worth telling the user.
        RECENT_COLLECTION_ADD => {
            let _ = cat.record_recent("collection", text(m, "path")?, 20);
        }
        RECENT_PHOTO_ADD => {
            let _ = cat.record_recent("photo", text(m, "path")?, 60);
        }
        LOCATION_SET => cat.meta_set("ui_location", text(m, "json")?).map_err(err)?,
        KEYMAP_SET => cat.meta_set("keymap", text(m, "json")?).map_err(err)?,
        DEVELOP_EDIT_SET => {
            let path = text(m, "path")?;
            // Through the struct, so a stored edit has every field and no unknown one.
            let edit: crate::DevelopEdit =
                serde_json::from_value(m.payload.get("edit").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
            let json = serde_json::to_string(&edit).map_err(|e| e.to_string())?;
            cat.develop_set(path, &json).map_err(err)?;
            crate::bus_bridge::publish("develop.saved", json!({ "path": path }));
        }
        INGEST_SETTINGS_SET => {
            let settings: storylight_ingest::Settings =
                serde_json::from_value(m.payload.get("settings").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
            cat.save_settings(&settings).map_err(err)?;
        }
        INGEST_NAME_SET => crate::ingest_cmds::set_event_name(cat, text(m, "key")?, text(m, "name")?)?,
        other => return Err(format!("{other} is not a UI write")),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn lane(name: &str) -> (&'static Bus, Arc<Catalog>, Vec<Receiver>) {
        let d = std::env::temp_dir().join(format!("sl-ui-writes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0);
        let bus: &'static Bus = Box::leak(Box::new(Bus::new()));
        let receivers = init_on(bus, cat.clone());
        (bus, cat, receivers)
    }

    const WAIT: Duration = Duration::from_secs(10);

    /// Writes sent one after another are applied in that order: the last one wins,
    /// whichever topic carries it, and each is answered.
    #[test]
    fn the_last_write_sent_wins() {
        let (bus, cat, _lane) = lane("order");
        for i in 0..100 {
            bus.request(Message::backend(LOCATION_SET, json!({ "json": format!("{{\"n\":{i}}}") }))).unwrap();
            bus.request(Message::backend(KEYMAP_SET, json!({ "json": format!("{{\"k\":{i}}}") }))).unwrap();
        }
        bus.call(Message::backend(LOCATION_SET, json!({ "json": "last" })), WAIT).unwrap();
        bus.call(Message::backend(KEYMAP_SET, json!({ "json": "last too" })), WAIT).unwrap();
        assert_eq!(cat.meta_get("ui_location").unwrap().as_deref(), Some("last"));
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("last too"));
    }

    /// A request missing its field fails with a reason and the lane keeps serving.
    #[test]
    fn a_bad_request_fails_and_the_lane_goes_on() {
        let (bus, cat, _lane) = lane("bad");
        let e = bus.call(Message::backend(KEYMAP_SET, json!({})), WAIT).err().expect("fails");
        assert!(e.contains("json"), "{e}");
        bus.call(Message::backend(KEYMAP_SET, json!({ "json": "ok" })), WAIT).unwrap();
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("ok"));
    }

    /// The recent lists take what the UI sends.
    #[test]
    fn the_recent_lists_take_what_was_opened() {
        let (bus, cat, _lane) = lane("recent");
        bus.call(Message::backend(RECENT_PHOTO_ADD, json!({ "path": "c:/a.cr3" })), WAIT).unwrap();
        bus.call(Message::backend(RECENT_PHOTO_ADD, json!({ "path": "c:/b.cr3" })), WAIT).unwrap();
        bus.call(Message::backend(RECENT_COLLECTION_ADD, json!({ "path": "c:/shoot" })), WAIT).unwrap();
        let mut photos = cat.recents("photo", 10).unwrap();
        photos.sort();
        assert_eq!(photos, vec!["c:/a.cr3", "c:/b.cr3"]);
        assert_eq!(cat.recents("collection", 10).unwrap(), vec!["c:/shoot"]);
    }

    /// A Develop edit goes in through the struct: fields the struct does not know
    /// are dropped and the ones it has are filled, as `develop_save` did.
    #[test]
    fn a_develop_edit_is_stored_through_the_struct() {
        let (bus, cat, _lane) = lane("develop");
        bus.call(
            Message::backend(DEVELOP_EDIT_SET, json!({ "path": "c:/shoot/a.cr3", "edit": { "exposure": 0.5, "nonsense": 1 } })),
            WAIT,
        )
        .unwrap();
        let (stored, _) = cat.develop_get("c:/shoot/a.cr3").unwrap().expect("stored");
        let v: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(v["exposure"], 0.5);
        assert!(v.get("nonsense").is_none(), "{v}");
    }

    /// A name for an event at import, the catalog's name row and nothing else.
    #[test]
    fn an_event_name_is_set_and_cleared() {
        let (bus, cat, _lane) = lane("name");
        bus.call(Message::backend(INGEST_NAME_SET, json!({ "key": "e1", "name": "  Garden  " })), WAIT).unwrap();
        assert_eq!(cat.names("event").unwrap().get("e1").map(String::as_str), Some("Garden"));
        bus.call(Message::backend(INGEST_NAME_SET, json!({ "key": "e1", "name": "" })), WAIT).unwrap();
        assert!(cat.names("event").unwrap().get("e1").is_none());
    }
}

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

/// The library root as a comparable key: canonical, without a trailing slash; empty when none is set.
fn root_key(root: &str) -> String {
    storylight_catalog::pathkey::canon(root.trim()).trim_end_matches('/').to_string()
}

fn text<'a>(m: &'a Message, field: &str) -> Result<&'a str, String> {
    m.payload.get(field).and_then(Value::as_str).ok_or_else(|| format!("{}: {field} (text) is required", m.topic))
}

/// What a settings change is refused for (#674: each setting saves when it changes, so a bad value is said at once, next
/// to its field, and the settings in force stay as they were). The message starts with the field's name, which the
/// screen uses to show it under the right field.
pub fn validate_settings(s: &storylight_ingest::Settings) -> Result<(), String> {
    let folder = |field: &str, value: &str| -> Result<(), String> {
        let v = value.trim();
        if !v.is_empty() && !std::path::Path::new(v).is_dir() {
            return Err(format!("{field}: this folder does not exist"));
        }
        Ok(())
    };
    folder("library_root", &s.library_root)?;
    storylight_catalog::validate_overflow(s)?; // an Overflow folder on a drive that is not there is saved, not refused (#870)
    folder("export_folder", &s.export_folder)?;
    folder("lensfun_folder", &s.lensfun_folder)?;
    let t = s.folder_template.trim();
    if t.is_empty() {
        return Err("folder_template: the pattern cannot be empty".into());
    }
    if let Some(c) = t.chars().find(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()) {
        return Err(format!("folder_template: {c:?} cannot be in a folder name"));
    }
    if t.split(['/', '\\']).any(|part| part == "..") {
        return Err("folder_template: \"..\" would leave the library folder".into());
    }
    if !(30..=172_800).contains(&s.gap_secs) {
        return Err("gap_secs: between 30 seconds and 2 days".into());
    }
    // The photo borders (#773): the widths are 1-4 px and the wash 0-60 percent; the range is in the message, for the field and the palette.
    for (field, v) in [("border_flagged", s.border_flagged), ("border_selected", s.border_selected), ("border_active", s.border_active)] {
        if !(1..=4).contains(&v) {
            return Err(format!("{field}: 1-4 px"));
        }
    }
    if s.select_wash > 60 {
        return Err("select_wash: 0-60 percent".into());
    }
    // How long a Locked collection stays open once its password is entered (#707): the range is in the message
    if !(1..=240).contains(&s.unlock_minutes) {
        return Err("unlock_minutes: between 1 and 240 minutes".into());
    }
    Ok(())
}

fn handle(cat: &Arc<Catalog>, m: &Message) -> Result<Value, String> {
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
            let mut settings: storylight_ingest::Settings =
                serde_json::from_value(m.payload.get("settings").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
            // a caller that does not name the Overflow places (an older screen, a tool) leaves them as they are, not empty (#870)
            if m.payload.get("settings").and_then(|s| s.get("overflow")).is_none() {
                settings.overflow = cat.settings().overflow;
            }
            validate_settings(&settings)?;
            let before = root_key(&cat.settings().library_root);
            cat.save_settings(&settings).map_err(err)?;
            crate::render::note_settings(&settings);
            // A new library root is walked at once, in the background: every folder under it that holds photos becomes a
            // collection, with no prompt (#324).
            let now = root_key(&settings.library_root);
            if !now.is_empty() && now != before {
                crate::library_cmds::start_walk(cat.clone(), settings.library_root.trim().to_string());
            }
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
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static Bus = Box::leak(Box::new(Bus::new()));
        let receivers = init_on(bus, cat.clone());
        (bus, cat, receivers)
    }

    const WAIT: Duration = Duration::from_secs(10);

    /// #674: a settings change that names a folder that is not there, an empty or impossible pattern or a gap out of
    /// range is refused with the field's name first, and the settings in force are unchanged.
    #[test]
    fn a_bad_setting_is_refused_by_field_and_the_old_ones_stay() {
        let (bus, cat, _lane) = lane("settings");
        // a folder of its own: setting a library root now walks it (#324), and the system temp folder is no tree to walk
        let here_dir = std::env::temp_dir().join(format!("sl-ui-writes-root-{}", std::process::id()));
        std::fs::create_dir_all(&here_dir).unwrap();
        let here = here_dir.to_string_lossy().into_owned();
        let good = storylight_ingest::Settings { library_root: here.clone(), folder_template: "{yyyy}/{name}".into(), gap_secs: 3600, ..cat.settings() };
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": good })), WAIT).unwrap();
        assert_eq!(cat.settings().library_root, here);
        let refused = |change: &dyn Fn(&mut storylight_ingest::Settings)| {
            let mut s = good.clone();
            change(&mut s);
            bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": s })), WAIT).err().expect("refused")
        };
        assert!(refused(&|s| s.library_root = "Z:/no/such/folder".into()).starts_with("library_root:"));
        assert!(refused(&|s| s.export_folder = "Z:/no/such/folder".into()).starts_with("export_folder:"));
        assert!(refused(&|s| s.lensfun_folder = "Z:/no/such/folder".into()).starts_with("lensfun_folder:"));
        assert!(refused(&|s| s.folder_template = "  ".into()).starts_with("folder_template:"));
        assert!(refused(&|s| s.folder_template = "{name}?".into()).starts_with("folder_template:"));
        assert!(refused(&|s| s.folder_template = "../{name}".into()).starts_with("folder_template:"));
        assert!(refused(&|s| s.gap_secs = 5).starts_with("gap_secs:"));
        // the photo borders (#773): 1-4 px and a wash of 0-60 percent, the range in the message
        for field in ["border_flagged", "border_selected", "border_active"] {
            let low = refused(&|s| match field { "border_flagged" => s.border_flagged = 0, "border_selected" => s.border_selected = 0, _ => s.border_active = 0 });
            let high = refused(&|s| match field { "border_flagged" => s.border_flagged = 5, "border_selected" => s.border_selected = 5, _ => s.border_active = 5 });
            assert!(low.starts_with(&format!("{field}:")) && low.contains("1-4"), "{low}");
            assert!(high.starts_with(&format!("{field}:")) && high.contains("1-4"), "{high}");
        }
        assert!(refused(&|s| s.select_wash = 61).contains("0-60"));
        // the privacy unlock window (#707): 1-240 minutes
        assert!(refused(&|s| s.unlock_minutes = 0).starts_with("unlock_minutes:"));
        assert!(refused(&|s| s.unlock_minutes = 241).contains("240"));
        assert_eq!(cat.settings().library_root, here, "the settings in force are as they were");
        assert_eq!(cat.settings().gap_secs, 3600);
        // empty folders are allowed (nothing chosen yet), and so is a folder pattern with subfolders
        let mut empty = good.clone();
        empty.export_folder = String::new();
        empty.lensfun_folder = String::new();
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": empty })), WAIT).unwrap();
    }

    /// #324: setting the library root registers every folder under it that holds photos, in the background and with no
    /// prompt, marked "walk"; a scratch folder (`_`/`.`) and the folders in it are left out; setting the same root
    /// again adds nothing.
    #[test]
    fn setting_the_library_root_registers_the_photo_folders_under_it() {
        let (bus, cat, _lane) = lane("walkroot");
        let root = std::env::temp_dir().join(format!("sl-walk-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, file) in [("ShootA", "a.cr3"), ("ShootB", "b.cr3"), ("ShootB/Nested", "c.cr3"), ("_scratch", "d.cr3"), ("_scratch/Inner", "e.cr3")] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join(file), b"raw").unwrap();
        }
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        let settings = storylight_ingest::Settings { library_root: root.to_string_lossy().into_owned(), folder_template: "{yyyy}/{name}".into(), gap_secs: 3600, ..cat.settings() };
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": settings })), WAIT).unwrap();
        let walked = || {
            let marked = cat.walked_collections().unwrap();
            let mut v = cat.collections().unwrap();
            v.retain(|c| marked.contains(&c.0));
            v
        };
        let start = std::time::Instant::now();
        while walked().len() < 3 && start.elapsed() < WAIT {
            std::thread::sleep(Duration::from_millis(50));
        }
        let names: Vec<String> = { let mut n: Vec<String> = walked().into_iter().map(|c| c.1).collect(); n.sort(); n };
        assert_eq!(names, vec!["Nested", "ShootA", "ShootB"], "{:?}", cat.collections().unwrap());
        // the same root again, with another setting changed: no new walk, nothing added
        let mut again = cat.settings();
        again.gap_secs = 7200;
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": again })), WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(walked().len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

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

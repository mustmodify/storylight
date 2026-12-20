//! The UI's view-state saves, as requests on their own lane (audit MSG-43, #166(d)): the closed exempt group "view state" (#1048).
//!
//! The log line (`ui.log.add`), the two recent lists (`recent.*.add`) and where the UI was (`ui.location.set`) are the shell remembering
//! where it was: no undo, nothing for an agent to press. They are written here on their own thread, in the order sent, so a wait for the
//! catalog's writer never freezes the window (CONTRIBUTING §6b, "direct message and forget"); `<topic>/done` or `/failed` is the reply.
//!
//! The other saves the page used to send here (`keymap.set`, `ingest.settings.set`, `ingest.name.set`, `develop.edit.set`) are rows of
//! [`crate::commands::COMMANDS`] since #1048: they change what the person chose, so they go through `execute` on the command lane, and an agent
//! can run them. Their functions stay here (`keymap_set`, `ingest_settings_set`, `ingest_name_set`, `develop_edit_set`) for the rows to call.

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
/// The user's key bindings: `{json}`. A command row (#1048).
pub const KEYMAP_SET: &str = "keymap.set";
/// A photo's whole Develop edit, as the sliders hold it: `{path, edit}`. Served on the COMMAND lane, not this one (#1048): the gesture's
/// `develop.set` and the next drag's save have to reach the catalog in the order the page sent them, and two lanes do not keep that.
pub const DEVELOP_EDIT_SET: &str = "develop.edit.set";
/// The import settings: `{settings}`. A command row (#1048).
pub const INGEST_SETTINGS_SET: &str = "ingest.settings.set";
/// An event's name at import: `{key, name}`. A command row (#1048).
pub const INGEST_NAME_SET: &str = "ingest.name.set";

/// The write half of `ingest.settings.set`, served on the command lane (not a command: the row's own thread sends it once the settings are checked).
pub const INGEST_SETTINGS_WRITE: &str = "ingest.settings.write";

pub const TOPICS: &[&str] = &[
    LOG_ADD,
    RECENT_COLLECTION_ADD,
    RECENT_PHOTO_ADD,
    LOCATION_SET,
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
    storylight_catalog::validate_folders(s)?; // a folder on a drive that is not there is saved, not refused (#870, #896)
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
    // After how many seconds of waiting the waiting card shows (#970)
    if !(1..=60).contains(&s.wait_card_secs) {
        return Err("wait_card_secs: between 1 and 60 seconds".into());
    }
    Ok(())
}

/// `develop.edit.set`: store the photo's whole edit as the sliders hold it, and say it was saved (`develop.saved`). Not a history step. Run by the
/// command lane (`commands::list::init_on`), one lane with `develop.set`, so a save and a gesture are stored in the order the page sent them (#1048).
pub fn develop_edit_set(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let path = text(m, "path")?;
    // Through the struct, so a stored edit has every field and no unknown one.
    let edit: crate::DevelopEdit = serde_json::from_value(m.payload.get("edit").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    let json = serde_json::to_string(&edit).map_err(|e| e.to_string())?;
    cat.develop_set(path, &json).map_err(|e| e.to_string())?;
    // `trained_denoise` rides along: the deep-denoise worker starts or stops that photo's work on it (#933, `deep_worker::watch_edits`)
    crate::bus_bridge::publish("develop.saved", json!({ "path": path, "trained_denoise": edit.trained_denoise }));
    Ok(Value::Null)
}

/// `keymap.set`: store the user's key bindings. A command row, no history step.
pub fn keymap_set(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let json = text(m, "json")?;
    // a key another action holds is refused here, in the one place every keymap goes through (#1092): the keymap stays as it was
    crate::commands::keys::check(cat.meta_get("keymap").ok().flatten().as_deref(), json)?;
    cat.meta_set("keymap", json).map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

/// `ingest.name.set`: name an event at import, or clear its name. A command row, no history step.
pub fn ingest_name_set(cat: &Catalog, m: &Message) -> Result<Value, String> {
    crate::ingest_cmds::set_event_name(cat, text(m, "key")?, text(m, "name")?)?;
    Ok(Value::Null)
}

/// The settings as they will be: what the caller sent laid over what is stored. `ingest.settings.set` is a MERGE (#1062): a caller names the fields it owns or changed and
/// every other field stays as the catalog has it (the recent export folders, the border-defaults version, ...), so no caller needs a whole copy of the settings, and a
/// copy that lags the backend cannot write old values back. A caller that sends every field (a tool, a test, an older screen) changes every field, as before.
fn settings_as_sent(cat: &Catalog, m: &Message) -> Result<storylight_ingest::Settings, String> {
    let sent = m.payload.get("settings").and_then(Value::as_object).ok_or("settings (an object) is required")?;
    let mut merged = serde_json::to_value(cat.settings()).map_err(|e| e.to_string())?;
    if let Some(obj) = merged.as_object_mut() {
        for (k, v) in sent {
            obj.insert(k.clone(), v.clone());
        }
    }
    let mut settings: storylight_ingest::Settings = serde_json::from_value(merged).map_err(|e| e.to_string())?;
    // The Settings screen sends the folder list and NOT the library root or the Overflow places (#896); a caller that names the library root (a tool, a
    // test, an older screen: the Settings it read, edited) is editing those two as ever, and its copy of the list is ignored. Such a caller that does not
    // name the Overflow places leaves them as they are, not empty (#870).
    let named = |k: &str| m.payload.get("settings").and_then(|s| s.get(k)).is_some();
    if named("library_root") || !named("folders") {
        settings.folders = None; // the other fields are the stored ones unless named: the merge above
    }
    Ok(settings)
}

/// `ingest.settings.set`, the part that reads the disk: refuse what cannot be saved (a folder that is not there, a pattern that cannot be a folder name, a number out
/// of range) by field name. It runs on the row's own thread and not on the command lane (#1048): a folder on an offline network drive can take the OS's timeout to
/// answer, and nothing queued behind it should wait for that.
pub fn ingest_settings_check(cat: &Catalog, m: &Message) -> Result<(), String> {
    let settings = settings_as_sent(cat, m)?;
    #[cfg(test)]
    if settings.folder_template == "SLOW-CHECK" {
        let _held = SLOW_CHECK.lock().unwrap_or_else(|e| e.into_inner());
    }
    // the screen's folder list (with the import destination) becomes the library root and the read-in-place places before anything is checked or saved (#896)
    storylight_catalog::validate_folders(&settings)?; // on the list as the screen sent it: the import folder has to be inside a listed folder
    validate_settings(&settings.from_folder_list())
}

/// A test holds this to make a settings check slow (a settings whose folder template is `SLOW-CHECK`).
#[cfg(test)]
pub static SLOW_CHECK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `ingest.settings.write` (a step on the command lane, not a command): the transaction alone. The settings were checked by [`ingest_settings_check`]; save them, tell the
/// renderer, and walk a new library root in the background.
pub fn ingest_settings_write(cat: &Catalog, m: &Message) -> Result<Value, String> {
    let err = |e: anyhow::Error| e.to_string();
    let settings = settings_as_sent(cat, m)?.from_folder_list();
    let before = root_key(&cat.settings().library_root);
    cat.save_settings(&settings).map_err(err)?;
    crate::render::note_settings(&settings);
    // "Auto-tag images" (#1064): off, no describe tag is made; a change writes the tags again in the background, so the ones that were made go or come back
    let tags_were_on = storylight_library::describe_words::auto_tag();
    storylight_library::describe_words::set_auto_tag(settings.auto_tag_images);
    if tags_were_on != settings.auto_tag_images {
        if let Some(arc) = crate::commands::arc_of(cat) {
            crate::tag_index::refresh_all_later(arc);
        }
    }
    // A new library root is walked at once, in the background: every folder under it that holds photos becomes a
    // collection, with no prompt (#324).
    let now = root_key(&settings.library_root);
    if !now.is_empty() && now != before {
        if let Some(arc) = crate::commands::arc_of(cat) {
            crate::library_cmds::start_walk(arc, settings.library_root.trim().to_string());
        }
    }
    // The settings as the catalog now holds them: the page takes its copy from this, not from what it sent (#1062).
    serde_json::to_value(cat.settings()).map_err(|e| e.to_string())
}

/// `ingest.settings.set`: check the settings off the lane, then send the lane the write. A command row that runs on its own thread, like `stack.reset`; no history step.
/// A refused setting sends nothing.
pub fn ingest_settings_set(cat: &Catalog, bus: &storylight_bus::Bus, m: &Message) -> Result<Value, String> {
    ingest_settings_check(cat, m)?;
    bus.call(Message::backend(INGEST_SETTINGS_WRITE, m.payload.clone()), std::time::Duration::from_secs(300))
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
        let mut receivers = init_on(bus, cat.clone());
        // the saves of what the person chose are rows of the command lane (#1048): served here by the same `execute`, in a lane of their own for the test
        crate::commands::remember_arc(&cat);
        let c = cat.clone();
        receivers.extend(bus.receive_lane(&[KEYMAP_SET, INGEST_NAME_SET, INGEST_SETTINGS_WRITE], move |m| match m.topic.as_str() {
            INGEST_SETTINGS_WRITE => ingest_settings_write(&c, m),
            topic => crate::commands::execute(crate::commands::find(topic).expect("a row"), &c, bus, m),
        }));
        let c = cat.clone();
        receivers.push(bus.receive(INGEST_SETTINGS_SET, move |m| crate::commands::execute(crate::commands::find(INGEST_SETTINGS_SET).expect("a row"), &c, bus, m)));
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
        // the waiting card (#970): after 1-60 seconds
        assert!(refused(&|s| s.wait_card_secs = 0).starts_with("wait_card_secs:"));
        assert!(refused(&|s| s.wait_card_secs = 61).contains("60"));
        assert_eq!(cat.settings().library_root, here, "the settings in force are as they were");
        assert_eq!(cat.settings().gap_secs, 3600);
        // empty folders are allowed (nothing chosen yet), and so is a folder pattern with subfolders
        let mut empty = good.clone();
        empty.export_folder = String::new();
        empty.lensfun_folder = String::new();
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": empty })), WAIT).unwrap();
    }

    /// #1062: `ingest.settings.set` merges. A caller that names one field changes that field only: the recent export folders, the border-defaults version, the
    /// border widths and the export folder all survive an unrelated save, and the reply is the settings as stored.
    #[test]
    fn a_partial_settings_save_changes_only_its_own_field_and_answers_the_stored_settings() {
        let (bus, cat, _lane) = lane("settings-merge");
        let dir = std::env::temp_dir().join(format!("sl-ui-writes-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mine = cat.settings();
        mine.export_folder = dir.to_string_lossy().into_owned();
        mine.export_recent = vec!["E:/one".into(), "E:/two".into()];
        mine.border_flagged = 1;
        mine.border_selected = 2;
        mine.border_active = 2;
        mine.border_defaults_v = storylight_ingest::BORDER_DEFAULTS_V;
        cat.save_settings(&mine).unwrap();
        let before = serde_json::to_value(cat.settings()).unwrap();
        // what the Settings form sends: some fields, not export_recent and not border_defaults_v
        let reply = bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": { "unlock_minutes": 20, "gap_secs": 7200 } })), WAIT).unwrap();
        let after = serde_json::to_value(cat.settings()).unwrap();
        assert_eq!(after["unlock_minutes"], 20);
        assert_eq!(after["gap_secs"], 7200);
        assert_eq!(after["export_recent"], json!(["E:/one", "E:/two"]), "the recent export folders survive an unrelated save");
        assert_eq!((after["border_flagged"].clone(), after["border_selected"].clone(), after["border_active"].clone()), (json!(1), json!(2), json!(2)), "so do the border widths");
        assert_eq!(after["border_defaults_v"], before["border_defaults_v"], "and the version of the border defaults, so the migration does not run again");
        let (b, a) = (before.as_object().unwrap(), after.as_object().unwrap());
        let changed: Vec<&String> = a.keys().filter(|k| a[*k] != b[*k]).collect();
        assert_eq!(changed.len(), 2, "only the two named fields changed: {changed:?}");
        assert_eq!(reply, after, "the reply is the settings as stored, for the page to take its copy from");
        assert!(bus.call(Message::backend(INGEST_SETTINGS_SET, json!({})), WAIT).is_err(), "settings are required");
        let _ = std::fs::remove_dir_all(&dir);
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
    /// #1048 3a: what the person chose is saved through a command row, on the command lane, with no history step; this lane keeps only the view state
    /// (the log line, the two recent lists, where the UI was).
    #[test]
    fn the_saves_of_what_the_person_chose_are_command_rows_and_this_lane_keeps_only_view_state() {
        assert_eq!(TOPICS, &[LOG_ADD, RECENT_COLLECTION_ADD, RECENT_PHOTO_ADD, LOCATION_SET], "the closed group \"view state\"");
        for id in [KEYMAP_SET, INGEST_SETTINGS_SET, INGEST_NAME_SET, DEVELOP_EDIT_SET] {
            let spec = crate::commands::find(id).unwrap_or_else(|| panic!("{id} is a command row"));
            assert!(spec.effects.writes.contains(&crate::commands::Store::Catalog), "{id} writes the catalog");
            assert_eq!(spec.effects.undo, crate::commands::Undo::Not, "{id} is no history step");
            assert!(spec.mcp.is_none(), "{id} is the page\x27s save, not an agent tool of its own");
        }
    }

    /// A row save writes the catalog and records no history step.
    #[test]
    fn a_keymap_save_through_its_row_writes_and_records_no_step() {
        let (_bus, cat, _lane) = lane("row-keymap");
        let spec = crate::commands::find(KEYMAP_SET).expect("a row");
        crate::commands::execute(spec, &cat, _bus, &Message::backend(KEYMAP_SET, json!({ "json": "{\"pick\":[\"F3\"]}" }))).unwrap();
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("{\"pick\":[\"F3\"]}"));
        assert!(cat.history_list("library", 10).unwrap().is_empty(), "no history step");
    }

    /// #1048: a settings save checks its folders off the command lane. While one check is slow (an offline network drive), a row on the lane is served at once, and the
    /// slow save is written when its check ends; the lane's step for the write is the transaction alone (its time is printed).
    #[test]
    fn a_slow_folder_check_does_not_hold_the_command_lane() {
        let d = std::env::temp_dir().join(format!("sl-ui-writes-slow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static Bus = Box::leak(Box::new(Bus::new()));
        let _lanes = crate::commands::init_on(bus, cat.clone());
        let mut slow = cat.settings();
        slow.folder_template = "SLOW-CHECK".into();
        let held = SLOW_CHECK.lock().unwrap();
        bus.request(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": slow }))).unwrap();
        // the check is blocked now; the lane serves another row at once
        let t = std::time::Instant::now();
        bus.call(Message::backend(KEYMAP_SET, json!({ "json": "{\"x\":[\"F7\"]}" })), WAIT).unwrap();
        let waited = t.elapsed();
        assert!(waited < Duration::from_millis(500), "the lane waited for the folder check: {waited:?}");
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("{\"x\":[\"F7\"]}"));
        assert_ne!(cat.settings().folder_template, "SLOW-CHECK", "not written while the check runs");
        drop(held);
        // the check ends and the write follows
        let until = std::time::Instant::now() + WAIT;
        while cat.settings().folder_template != "SLOW-CHECK" && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cat.settings().folder_template, "SLOW-CHECK");
        // the lane step alone: the write of already-checked settings
        let write = Message::backend(INGEST_SETTINGS_WRITE, json!({ "settings": cat.settings() }));
        let held_for = crate::commands::hold_time_min_of(5, || bus.call(write.clone(), WAIT).unwrap()); // the fastest of 5 (FPA 4259)
        eprintln!("ingest.settings.write holds the command lane for {held_for:?} (fastest of 5; a keymap row while the check waited: {waited:?})");
        assert!(held_for < Duration::from_millis(50), "the write step holds the lane too long: {held_for:?}");
    }

    #[test]
    fn the_last_write_sent_wins() {
        let (bus, cat, _lane) = lane("order");
        for i in 0..100 {
            bus.request(Message::backend(LOCATION_SET, json!({ "json": format!("{{\"n\":{i}}}") }))).unwrap();
            bus.request(Message::backend(KEYMAP_SET, json!({ "json": format!("{{\"k\":{i}}}") }))).unwrap();
        }
        bus.call(Message::backend(LOCATION_SET, json!({ "json": "last" })), WAIT).unwrap();
        bus.call(Message::backend(KEYMAP_SET, json!({ "json": "{\"last\":[\"F9\"]}" })), WAIT).unwrap();
        assert_eq!(cat.meta_get("ui_location").unwrap().as_deref(), Some("last"));
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("{\"last\":[\"F9\"]}"));
    }

    /// A request missing its field fails with a reason and the lane keeps serving.
    #[test]
    fn a_bad_request_fails_and_the_lane_goes_on() {
        let (bus, cat, _lane) = lane("bad");
        let e = bus.call(Message::backend(KEYMAP_SET, json!({})), WAIT).err().expect("fails");
        assert!(e.contains("json"), "{e}");
        bus.call(Message::backend(KEYMAP_SET, json!({ "json": "{\"ok\":[\"F8\"]}" })), WAIT).unwrap();
        assert_eq!(cat.meta_get("keymap").unwrap().as_deref(), Some("{\"ok\":[\"F8\"]}"));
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
        let (_bus, cat, _lane) = lane("develop");
        develop_edit_set(&cat, &Message::backend(DEVELOP_EDIT_SET, json!({ "path": "c:/shoot/a.cr3", "edit": { "exposure": 0.5, "nonsense": 1 } }))).unwrap();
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

    /// #896: the Settings screen sends the folder list (each folder with its Read-only flag) and the import destination, and neither the library root nor the
    /// Overflow places: the writable folder that holds the import folder becomes the library root, the other writable ones `library_more`, the Read-only ones
    /// `overflow`; a destination outside every listed folder or inside a Read-only one, overlapping folders and a relative path are refused with the field's
    /// name and change nothing; a caller that still sends the library root edits the program's fields as ever.
    #[test]
    fn the_screens_folder_list_becomes_the_library_root_the_other_writable_folders_and_the_read_only_ones() {
        let (bus, cat, _lane) = lane("folderlist");
        let base = std::env::temp_dir().join(format!("sl-folder-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("E").join("Photography"), base.join("M").join("media"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let (pa, pb) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        let send = |folders: serde_json::Value, dest: &str| {
            let payload = json!({ "settings": { "folders": folders, "import_destination": dest, "folder_template": "{yyyy}/{name}", "gap_secs": 3600 } });
            bus.call(Message::backend(INGEST_SETTINGS_SET, payload), WAIT)
        };
        let rules = (vec![format!("{pb}/2026")], vec![format!("{pb}/Private")]);
        // two writable folders, the destination inside the second: it is where imports go, the first is writable too, the list keeps its order
        let dest = format!("{pb}/Imports");
        send(json!([{ "path": pa }, { "path": pb, "exclude": rules.0, "sensitive": rules.1 }]), &dest).unwrap();
        let s = cat.settings();
        assert_eq!((s.library_root.as_str(), s.library_more.len(), s.library_more[0].path.as_str(), s.overflow.len(), s.import_destination.as_str()), (pb.as_str(), 1, pa.as_str(), 0, dest.as_str()), "{s:?}");
        let list = s.folders.clone().unwrap();
        assert_eq!(list.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), [pa.as_str(), pb.as_str()], "the list keeps the screen's order");
        assert_eq!((list[1].name.as_str(), list[1].exclude.clone(), list[1].sensitive.clone()), ("media", rules.0.clone(), rules.1.clone()), "named by its folder, its rules kept");
        assert_eq!((s.library_exclude.clone(), s.library_sensitive.clone()), (rules.0.clone(), rules.1.clone()), "and kept with it as the folder imports go into");
        assert!(storylight_catalog::root_of_in(&s, &pa).is_some_and(|r| r.kind == storylight_catalog::RootKind::Library), "the other writable folder is written to like the library");
        // Read-only: the folder is read in place, and imports go to the first writable one
        send(json!([{ "path": pa }, { "path": pb, "exclude": rules.0, "sensitive": rules.1, "read_only": true }]), &pa).unwrap();
        let s = cat.settings();
        assert_eq!((s.library_root.as_str(), s.library_more.len(), s.overflow.len(), s.overflow[0].path.as_str(), s.overflow[0].exclude.clone()), (pa.as_str(), 0, 1, pb.as_str(), rules.0.clone()), "{s:?}");
        assert!(storylight_catalog::root_of_in(&s, &pb).is_some_and(|r| r.kind == storylight_catalog::RootKind::Overflow), "a Read-only folder is read in place");
        // an import folder inside a Read-only folder, or outside every listed folder, is refused by field, and the settings stay
        let e = send(json!([{ "path": pa }, { "path": pb, "read_only": true }]), &format!("{pb}/x")).err().expect("refused");
        assert!(e.starts_with("import_destination:") && e.contains("Read-only") && cat.settings().import_destination == pa, "{e}");
        let outside = base.join("D").join("x").to_string_lossy().into_owned();
        let e = send(json!([{ "path": pa }, { "path": pb }]), &outside).err().expect("refused");
        assert!(e.starts_with("import_destination:") && cat.settings().import_destination == pa, "{e}");
        // folders that overlap are refused, whatever the spelling
        let e = send(json!([{ "path": pa }, { "path": format!("{pa}/sub") }]), &pa).err().expect("refused");
        assert!(e.starts_with("folders:") && e.contains("overlap") && cat.settings().import_destination == pa, "{e}");
        // not a full path
        assert!(send(json!([{ "path": "media" }]), "").err().expect("refused").contains("full path"));
        // a folder on a drive that is not there is saved (it reads as offline)
        let gone = base.join("N").join("old").to_string_lossy().into_owned();
        send(json!([{ "path": pa }, { "path": gone.clone() }]), &pa).unwrap();
        let s = cat.settings();
        assert_eq!((s.library_root.as_str(), s.library_more[0].path.as_str()), (pa.as_str(), gone.as_str()));
        // a caller that names the library root edits the program's fields as ever, and its copy of the list does not undo that
        let mut tool = cat.settings();
        tool.library_root = pb.clone();
        bus.call(Message::backend(INGEST_SETTINGS_SET, json!({ "settings": tool })), WAIT).unwrap();
        let s = cat.settings();
        assert_eq!((s.library_root.as_str(), s.import_destination.as_str()), (pb.as_str(), pb.as_str()), "the library root a tool set stands: {s:?}");
        // the screen emptying the list empties the library root and the places
        send(json!([]), "").unwrap();
        let s = cat.settings();
        assert!(s.library_root.is_empty() && s.overflow.is_empty() && s.library_more.is_empty() && s.folders.is_none() && s.import_destination.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}

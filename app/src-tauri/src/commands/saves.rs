//! The saves of what the person chose that were page `invoke()` calls, as command rows (#1048 3a part 2): dismiss the damaged-catalog note, dismiss a photo's
//! failed-copy badge, save the dev settings, save the tag-word list. No history step, no tool of their own over MCP; `command_run` reaches them.
//!
//! Where each runs: the two dismissals are one catalog write each, on the command lane. `dev.settings.set` and `describe.words.set` read the disk (a git
//! lookup, the model's files), so they run on their own threads like `stack.reset`, and the catalog write of the first goes to the lane as one step
//! ([`DEV_SETTINGS_WRITE`], not a command): reads off the lane, writes on it.

use serde_json::Value;
use storylight_bus::Message;
use storylight_catalog::Catalog;

use super::Ctx;

/// Dismiss the damage note for good. The damaged copy is never touched.
pub const CATALOG_DAMAGE_DISMISS: &str = "catalog.damage.close";
/// Dismiss a photo's failed-copy badge: `{path}`. The file is as it was; only the note goes.
pub const LIBRARY_VERIFY_DISMISS: &str = "library.verify.remove";
/// Save dev mode's settings and answer with the new view: `{settings}`. Off the lane.
pub const DEV_SETTINGS_SAVE: &str = "dev.settings.set";
/// The catalog half of [`DEV_SETTINGS_SAVE`], served on the command lane.
pub const DEV_SETTINGS_WRITE: &str = "dev.settings.write";
/// Keep the person's tag-word list and answer with the list as kept: `{words}`. Off the lane.
pub const DESCRIBE_WORDS_SET: &str = "describe.words.set";

const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

pub fn damage_dismiss(c: &Ctx) -> Result<Value, String> {
    c.cat.dismiss_damage_note().map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

pub fn verify_dismiss(c: &Ctx) -> Result<Value, String> {
    let path = c.msg.payload.get("path").and_then(Value::as_str).ok_or("path (text) is required")?;
    c.cat.clear_verify_failed(path).map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

fn dev_settings_of(m: &Message) -> Result<crate::devtools::DevSettings, String> {
    serde_json::from_value(m.payload.get("settings").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())
}

/// `dev.settings.write` (a step on the command lane): the catalog write alone.
pub fn dev_settings_write(cat: &Catalog, m: &Message) -> Result<Value, String> {
    crate::devtools::save_catalog_half(cat, &dev_settings_of(m)?)?;
    Ok(Value::Null)
}

/// `dev.settings.set`: the catalog write goes to the lane; then the store's file is saved and the view read (a git lookup), off it.
pub fn dev_settings_save(c: &Ctx) -> Result<Value, String> {
    let settings = dev_settings_of(c.msg)?;
    c.bus.call(Message::backend(DEV_SETTINGS_WRITE, c.msg.payload.clone()), LANE_TURN)?;
    crate::devtools::save_store_half(&settings)?;
    serde_json::to_value(crate::devtools::view(c.cat)?).map_err(|e| e.to_string())
}

/// `describe.words.set`: keep the person's tag-word list (checked first: the error says what is wrong). Tags are derived from it, so the tags lines of the catalog are
/// written again in the background.
pub fn describe_words_set(c: &Ctx) -> Result<Value, String> {
    let words: Vec<storylight_library::describe_words::TagWord> =
        serde_json::from_value(c.msg.payload.get("words").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    use storylight_library::describe_words as dw;
    if !dw::words_available() {
        return Err("the image-text model's text side is not installed".into());
    }
    let before = dw::load_words();
    let saved = dw::save_words(&words)?;
    if saved != before {
        if let Some(arc) = super::arc_of(c.cat) {
            crate::tag_index::refresh_all_later(arc);
        }
    }
    serde_json::to_value(saved).map_err(|e| e.to_string())
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{find, Store, Undo};
    use serde_json::json;
    use std::sync::Arc;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(20);

    fn lanes(name: &str) -> (&'static storylight_bus::Bus, Arc<Catalog>, Vec<storylight_bus::Receiver>) {
        let d = std::env::temp_dir().join(format!("sl-saves-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let rx = crate::commands::init_on(bus, cat.clone());
        (bus, cat, rx)
    }

    /// #1048 3a part 2: the four page saves are command rows, no history step, no tool of their own; the two that read the disk run off the lane.
    #[test]
    fn the_four_page_saves_are_command_rows_and_the_two_that_read_the_disk_run_off_the_lane() {
        for id in [CATALOG_DAMAGE_DISMISS, LIBRARY_VERIFY_DISMISS, DEV_SETTINGS_SAVE, DESCRIBE_WORDS_SET] {
            let spec = find(id).unwrap_or_else(|| panic!("{id} is a row"));
            assert_eq!(spec.effects.undo, Undo::Not, "{id}: no history step");
            assert!(spec.effects.writes.contains(&Store::Catalog) || spec.effects.writes.contains(&Store::Logs), "{id} writes something");
            assert!(spec.mcp.is_none(), "{id}: the page's save, not a tool of its own");
        }
        assert!(crate::commands::list::OFF_LANE.contains(&DEV_SETTINGS_SAVE) && crate::commands::list::OFF_LANE.contains(&DESCRIBE_WORDS_SET));
        assert!(!crate::commands::list::OFF_LANE.contains(&CATALOG_DAMAGE_DISMISS) && !crate::commands::list::OFF_LANE.contains(&LIBRARY_VERIFY_DISMISS));
    }

    #[test]
    fn dismissing_a_failed_copy_badge_clears_it_and_records_no_step() {
        let (bus, cat, _rx) = lanes("verify");
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        cat.set_verify_failed(&[("c:/shoot/a.cr3".to_string(), "the copy differs".to_string())]).unwrap();
        assert!(cat.verify_failed_all().unwrap().contains_key("c:/shoot/a.cr3"));
        bus.call(Message::backend(LIBRARY_VERIFY_DISMISS, json!({ "path": "c:/shoot/a.cr3" })), WAIT).unwrap();
        assert!(cat.verify_failed_all().unwrap().is_empty(), "the badge is gone");
        assert!(bus.call(Message::backend(LIBRARY_VERIFY_DISMISS, json!({})), WAIT).is_err(), "a path is required");
        assert!(cat.history_list("library", 10).unwrap().is_empty(), "no history step");
    }

    #[test]
    fn the_damage_note_row_runs_and_a_word_list_is_refused_without_the_text_model() {
        // This test is about the text model being ABSENT, so it says so (FPA 4175: it used to take whichever branch the machine's models folder gave, and
        // reported "ok" for the other); the same switch, and the same way, as the photo_search words test in mcp.rs.
        storylight_library::describe::hide_models_for_tests(true);
        let (bus, _cat, _rx) = lanes("damage");
        // the word list is a file in the app's local data: a test never writes the real one
        let root = std::env::temp_dir().join(format!("sl-saves-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _cache = storylight_ingest::localdata::redirect_local_data(&root);
        bus.call(Message::backend(CATALOG_DAMAGE_DISMISS, json!({})), WAIT).unwrap();
        let one = json!({ "words": [{ "word": "fog", "cut": 4.0, "phrases": [] }] });
        let refused = bus.call(Message::backend(DESCRIBE_WORDS_SET, one), WAIT).err().expect("refused: the text model is hidden");
        assert!(refused.contains("text side is not installed"), "{refused}");
        let e = bus.call(Message::backend(DESCRIBE_WORDS_SET, json!({ "words": "nope" })), WAIT).err().expect("refused");
        assert!(!e.is_empty());
    }

    /// The dev settings are saved through the lane's step and answered with the view as kept (builds capped at 3).
    #[test]
    fn saving_the_dev_settings_answers_with_the_view_and_caps_builds() {
        let (bus, cat, _rx) = lanes("dev");
        let reply = bus.call(Message::backend(DEV_SETTINGS_SAVE, json!({ "settings": { "dev_mode": false, "max_builds": 7 } })), WAIT).unwrap();
        assert!(reply["settings"]["max_builds"].as_u64().unwrap() <= 3, "{reply}");
        assert!(cat.meta_get("dev_settings").unwrap().is_some(), "the catalog half was written");
    }
}

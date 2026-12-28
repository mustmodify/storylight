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
/// The catalog half of [`DESCRIBE_WORDS_SET`], served on the command lane (a step, not a command): `{words}`, already checked.
pub const DESCRIBE_WORDS_WRITE: &str = "describe.words.write";
/// Open a web page in the person's browser: `{url}`. Off the lane. Only the pages in [`LINKS`] open, and only exactly as listed.
pub const LINK_OPEN: &str = "app.link.open";
/// The pages a link in the app may open: https only, each an exact string, so nothing appended, no other scheme and no other host opens (#1064; Tech Lead, board 4315).
/// The model card of the image-text model is the only one for now; a page that needs another adds it here.
pub const LINKS: &[&str] = &["https://huggingface.co/Xenova/clip-vit-base-patch32"];
/// The catalog's meta row that holds the tag-word list (#1064).
pub const DESCRIBE_WORDS_KEY: &str = "describe_words";

const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

pub fn damage_dismiss(c: &Ctx) -> Result<Value, String> {
    c.cat.dismiss_damage_note().map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

pub fn verify_dismiss(c: &Ctx) -> Result<Value, String> {
    let path = c.msg.payload.get("path").and_then(Value::as_str).ok_or("path (text) is required")?;
    let file = storylight_ingest::location::File::parse(path).map_err(|e| e.to_string())?;
    c.cat.clear_verify_failed(&file).map_err(|e| e.to_string())?;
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

/// `app.link.open`: open a listed page in the browser, the way `ingest_reveal` opens a folder (`explorer <address>`; Windows hands an https address to the default
/// browser). Nothing else: no new crate, no handler of its own. A test never spawns (the seam is [`spawn_opener`]).
pub fn link_open(c: &Ctx) -> Result<Value, String> {
    let url = c.msg.payload.get("url").and_then(Value::as_str).ok_or("url (text) is required")?;
    open_link(url)?;
    Ok(Value::Null)
}

pub fn open_link(url: &str) -> Result<(), String> {
    // besides the listed pages: the repository's new-issue page (#1089) and the release the update check found
    let issues = crate::repo::issues_new_url();
    if !LINKS.contains(&url) && issues.as_deref() != Some(url) && !super::update_check::is_notice_url(url) {
        return Err(format!("this address is not one the app opens: {url}"));
    }
    spawn_opener(url)
}

#[cfg(not(test))]
fn spawn_opener(url: &str) -> Result<(), String> {
    std::process::Command::new("explorer").arg(url).spawn().map(|_| ()).map_err(|e| format!("could not open the browser: {e}"))
}

/// `app.background.set` (#1185): check the colour, keep it, tell the page. A refused one changes nothing.
pub fn background_set(cat: &Catalog, payload: &Value) -> Result<Value, String> {
    let color = match payload.get("color") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        _ => return Err("color (text, or null for the app's own colours) is required".into()),
    };
    let out = crate::background::reply(color)?;
    cat.meta_set(crate::background::KEY, out["color"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
    crate::bus_bridge::publish(crate::background::CHANGED, out.clone());
    Ok(out)
}

/// Under test nothing spawns: the address that would have opened is recorded.
#[cfg(test)]
pub static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn spawn_opener(url: &str) -> Result<(), String> {
    OPENED.lock().unwrap_or_else(|e| e.into_inner()).push(url.to_string());
    Ok(())
}

/// `describe.words.write` (a step on the command lane, not a command): the catalog write alone, the list's meta row, and the list in force in memory. Undo::Not:
/// a library undo must never revert the words (FPA 4316); Reset to the defaults is the way back.
pub fn describe_words_write(cat: &Catalog, m: &Message) -> Result<Value, String> {
    use storylight_library::describe_words as dw;
    let words: Vec<dw::TagWord> = serde_json::from_value(m.payload.get("words").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    let words = dw::check_words(&words)?;
    cat.meta_set(DESCRIBE_WORDS_KEY, &serde_json::to_string(&words).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    dw::set_current(Some(words.clone()));
    serde_json::to_value(words).map_err(|e| e.to_string())
}

/// `describe.words.set`: keep the person's tag-word list (checked first: the error says what is wrong). The model's files are looked at off the lane; the catalog write
/// goes to the lane as one step. Tags are derived from the list, so the tags lines of the catalog are written again in the background.
pub fn describe_words_set(c: &Ctx) -> Result<Value, String> {
    use storylight_library::describe_words as dw;
    let words: Vec<dw::TagWord> = serde_json::from_value(c.msg.payload.get("words").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())?;
    if !dw::words_available() {
        return Err("the image-text model's text side is not installed".into());
    }
    let words = dw::check_words(&words)?;
    let before = dw::load_words();
    let saved = c.bus.call(Message::backend(DESCRIBE_WORDS_WRITE, serde_json::json!({ "words": words })), LANE_TURN)?;
    if words != before {
        if let Some(arc) = super::arc_of(c.cat) {
            crate::tag_index::refresh_all_later(arc);
        }
    }
    Ok(saved)
}

/// At start, with the catalog open: put the catalog's tag-word list in force. A catalog with no list yet takes the old file's list ONCE (read through the data-dir
/// resolver, never written or deleted) and keeps it as its row, so the file is not read again; with no good file the default list stays in force and nothing is written.
/// Returns how it came: "row", "migrated" or "default".
pub fn describe_words_load(cat: &Catalog) -> &'static str {
    use storylight_library::describe_words as dw;
    let row = cat.meta_get(DESCRIBE_WORDS_KEY).ok().flatten();
    if let Some(list) = row.and_then(|j| serde_json::from_str::<Vec<dw::TagWord>>(&j).ok()).and_then(|l| dw::check_words(&l).ok()) {
        dw::set_current(Some(list));
        return "row";
    }
    match dw::legacy_file_list() {
        Some(list) => {
            if let Ok(j) = serde_json::to_string(&list) {
                let _ = cat.meta_set(DESCRIBE_WORDS_KEY, &j);
            }
            dw::set_current(Some(list));
            "migrated"
        }
        None => {
            dw::set_current(None);
            "default"
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{find, Store, Undo};
    use serde_json::json;
    use std::sync::Arc;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(20);
    /// The tag-word list in force and the old file's folder are process-wide: a test that sets either holds this.
    static WORDS: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        let _one = WORDS.lock().unwrap_or_else(|e| e.into_inner());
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
        storylight_library::describe_words::set_current(None);
    }

    /// #1064: the list is the catalog's row. The lane's step writes it and puts it in force; a restart (a load) reads it back; and the old file is read once.
    #[test]
    fn the_word_list_is_a_catalog_row_it_survives_a_restart_and_the_old_file_migrates_once_untouched() {
        use storylight_library::describe_words as dw;
        let _one = WORDS.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("sl-saves-words-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _cache = storylight_ingest::localdata::redirect_local_data(&root); // the old file's folder is this one, never JW's own
        let (bus, cat, _rx) = lanes("words-row");
        let file = storylight_ingest::localdata::local_data_dir().join(dw::WORDS_FILE); // where the app's resolver says (redirected here), not a guess
        assert!(file.starts_with(&root) || file.starts_with(std::env::temp_dir()), "redirected: {}", file.display());
        let mine = vec![dw::TagWord { word: "beach".into(), cut: Some(3.0), phrases: vec!["sand and surf".into()] }, dw::TagWord { word: "fog".into(), cut: None, phrases: vec![] }];

        // no row, no file: the defaults stay in force and nothing is written
        dw::set_current(Some(mine.clone()));
        assert_eq!(describe_words_load(&cat), "default");
        assert_eq!(dw::load_words(), dw::default_words());
        assert_eq!(cat.meta_get(DESCRIBE_WORDS_KEY).unwrap(), None, "nothing to keep: no row");

        // an old file: its list moves into the row ONCE, and the file is left exactly as it was
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let json = serde_json::to_string_pretty(&mine).unwrap();
        std::fs::write(&file, &json).unwrap();
        assert_eq!(describe_words_load(&cat), "migrated");
        assert_eq!(dw::load_words(), mine);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), json, "the file is untouched");
        std::fs::write(&file, "[]").unwrap(); // a changed file is not read again: the row is the home
        dw::set_current(None);
        assert_eq!(describe_words_load(&cat), "row", "the second start reads the row, not the file");
        assert_eq!(dw::load_words(), mine, "the list survives a restart from the catalog");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[]", "and the file was not written again");

        // a save: the lane's step writes the row (checked and tidied) and puts it in force; a bad list is refused and changes nothing
        let saved = bus.call(Message::backend(DESCRIBE_WORDS_WRITE, json!({ "words": [{ "word": " Golden Hour ", "cut": 2.5, "phrases": [] }] })), WAIT).unwrap();
        assert_eq!(saved[0]["word"], "golden-hour");
        assert!(bus.call(Message::backend(DESCRIBE_WORDS_WRITE, json!({ "words": [] })), WAIT).is_err());
        dw::set_current(None);
        assert_eq!(describe_words_load(&cat), "row");
        assert_eq!(dw::load_words()[0].word, "golden-hour", "the saved list is what a restart finds");
        assert!(cat.history_list("library", 10).unwrap().is_empty(), "no history step: a library undo never reverts the words");
        dw::set_current(None);
    }

    /// #1064 (Tech Lead, board 4315): the link row opens only the listed https page, exactly; nothing spawns under test.
    #[test]
    fn the_link_row_opens_only_the_listed_page_exactly_and_nothing_spawns_under_test() {
        let spec = find(LINK_OPEN).expect("a row");
        assert!(spec.effects.reads.is_empty() && spec.effects.writes.is_empty() && spec.effects.undo == Undo::Not && spec.mcp.is_none());
        assert!(crate::commands::list::OFF_LANE.contains(&LINK_OPEN), "it starts a process: off the lane");
        let listed = LINKS[0];
        assert!(LINKS.iter().all(|u| u.starts_with("https://")), "https only");
        let before = OPENED.lock().unwrap().len();
        assert!(open_link(listed).is_ok(), "the listed page opens");
        for bad in [
            "https://example.com/".to_string(),
            listed.replace("https://", "http://"),
            "file:///C:/Windows/System32/calc.exe".to_string(),
            format!("{listed}/"),
            format!("{listed}?x=1"),
            format!("{listed} --evil"),
            format!("{listed}.evil.com"),
            String::new(),
        ] {
            assert!(open_link(&bad).is_err(), "refused: {bad}");
        }
        let opened = OPENED.lock().unwrap();
        assert_eq!(opened.len(), before + 1, "only the listed one was handed to the opener (which is a recorder under test)");
        assert_eq!(opened.last().unwrap(), listed);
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

//! `photo.export.run` — Claude exports photos as full-size JPEGs, as a task (#55).
//!
//! `photo.export.run { paths, out_dir?, actor? }`: `paths` are full photo paths, `out_dir` an absolute folder (else the Export
//! folder setting). The reply is `{ "task": <id> }` at once; the export runs as the user's Export does (`export::start_export`).
//! It writes new files only: a name already taken gets the next free one (`name-2.jpg`), so nothing is ever overwritten, and
//! a folder inside the photo library is refused.
//!
//! What Claude exported is ONE step in the library history, recorded when the task has written its files (a cancelled export
//! records the files it did write). Undo sends those files to the Recycle Bin, and only while each is still what was written
//! (size and time); a file the user has changed or replaced is left where it is and the undo is refused. A file that is
//! already gone is nothing to undo. Redo cannot bring a recycled file back: it is refused ("export them again") unless the
//! files are still there. The user's own exports are not history.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_catalog::{ops::FileGuard, Actor, Catalog, HistoryEntry, Op};

use super::history;
use crate::commands::{Ctx, Run};

pub const TOPIC: &str = "photo.export.run";

/// The catalog the task needs after the request has been answered (it records the step), handed over once at startup.
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

fn guard_of(path: &Path) -> Option<FileGuard> {
    let m = std::fs::metadata(path).ok()?;
    let mtime_ms = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
    Some(FileGuard { name: path.to_string_lossy().into_owned(), size: m.len(), mtime_ms })
}

/// The settings write of a person's export (#1048 4c), served on the command lane: the folder they chose becomes the export folder and the newest of the recent ones.
pub const REMEMBER: &str = "photo.export.folder.remember";

const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

/// `REMEMBER`: `{ dir?, high_quality? }`: the folder, and the High quality choice when the Export screen sent one (it does only while the choice applies).
pub fn remember(cat: &Catalog, m: &storylight_bus::Message) -> Result<Value, String> {
    let dir = m.payload.get("dir").and_then(Value::as_str);
    let hq = m.payload.get("high_quality").and_then(Value::as_bool);
    if dir.is_none() && hq.is_none() {
        return Err("dir or high_quality is required".into());
    }
    let mut s = cat.settings();
    if let Some(dir) = dir {
        s.remember_export_folder(dir);
    }
    if let Some(hq) = hq {
        s.export_high_quality = hq;
    }
    cat.save_settings(&s).map_err(|e| format!("Could not remember the export choices: {e}"))?;
    Ok(Value::Null)
}

/// `photo.export.run`: start the export; the task's id is the reply. Runs OFF the command lane: the folder and the room on the volume are disk reads
/// (`start_export`), and a person's chosen folder is remembered by one lane step ([`REMEMBER`]) once it has passed the same checks.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let paths: Vec<String> = c.msg.payload.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if paths.is_empty() {
        return Err("paths is required: the photos to export".into());
    }
    let out_dir = c.msg.payload.get("out_dir").and_then(Value::as_str);
    let long_edge = c.msg.payload.get("long_edge").and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32);
    // off unless asked for: an export that does not say is today's export
    let high_quality = c.msg.payload.get("high_quality").and_then(Value::as_bool).unwrap_or(false);
    let actor = super::actor_of(&c.msg.payload);
    // The Export screen names the folder: it must pass the same checks (refused: a library folder, a relative one) before anything is remembered.
    if actor == Actor::User {
        let dir = out_dir.map(str::trim).filter(|d| !d.is_empty());
        if let Some(dir) = dir {
            crate::export::export_dest(c.cat, Some(dir))?;
        }
        // the screen sends high_quality only while the choice applies, so a run where it did not leaves the remembered choice as it was
        let mut remember = serde_json::Map::new();
        if let Some(dir) = dir {
            remember.insert("dir".into(), json!(dir));
        }
        if c.msg.payload.get("high_quality").is_some() {
            remember.insert("high_quality".into(), json!(high_quality));
        }
        if !remember.is_empty() {
            c.bus.call(storylight_bus::Message::backend(REMEMBER, Value::Object(remember)), LANE_TURN)?;
        }
    }
    let cat = CATALOG.get().cloned().ok_or("the catalog is not ready")?;
    let task = crate::export::start_export_with(cat, paths, out_dir, long_edge, high_quality, actor)?;
    Ok(Run::Done(json!({ "task": task })))
}

/// `photo.export.estimate`: `{ paths, long_edge?, high_quality? }` -> whether High quality applies to this export, its help line, and the expected time
/// (#1066). A read: the page asks it as the size, the choice or the photos change, and Claude asks it before offering the choice.
pub fn estimate(c: &Ctx) -> Result<Value, String> {
    let paths: Vec<String> = c.msg.payload.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let long_edge = c.msg.payload.get("long_edge").and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32);
    let on = c.msg.payload.get("high_quality").and_then(Value::as_bool).unwrap_or_else(|| c.cat.settings().export_high_quality);
    let photos: Vec<crate::export_quality::Facts> = paths.iter().map(|p| crate::export_quality::facts_of(c.cat, p)).collect();
    let past = c.cat.export_receipts_recent(50).map_err(|e| e.to_string())?.iter().filter_map(crate::export_quality::Past::of).collect();
    let mut v = crate::export_quality::estimate(crate::export_quality::STEPS, &photos, long_edge, on, &crate::export_quality::Learned(past));
    v["remembered"] = json!(c.cat.settings().export_high_quality);
    Ok(v)
}

/// Record the export that task `task` made of `files` as one library history step.
pub fn record(cat: &Catalog, task: u64, files: &[PathBuf]) -> Result<(), String> {
    record_with(cat, task, files, Vec::new())
}

/// [`record`], with the export's receipts (#1071): they are written in the same transaction and ride in the step, so one undo takes the files and the
/// receipts away and a redo puts the receipts back.
pub fn record_with(cat: &Catalog, task: u64, files: &[PathBuf], receipts: Vec<storylight_catalog::receipts::ExportReceipt>) -> Result<(), String> {
    let guards: Vec<FileGuard> = files.iter().filter_map(|f| guard_of(f)).collect();
    if guards.is_empty() {
        return Err("no exported file is there to record".into());
    }
    let msg_id = format!("export-{task}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let label = format!("Claude: Export {} photo(s)", guards.len());
    let (forward, inverse) = (
        Op::SetExported { files: guards.clone(), present: true, receipts: receipts.clone() },
        Op::SetExported { files: guards, present: false, receipts: receipts.clone() },
    );
    super::record_change(cat, TOPIC, &msg_id, history::LIBRARY, Actor::Assistant, |tx| {
        tx.export_receipts_add(&receipts)?;
        Ok(((), Some(super::Recorded { forward, inverse, label })))
    })
    .map_err(|e| {
        crate::applog::warn("export", &format!("could not record the export for undo: {e}"));
        e.to_string()
    })
}

/// A person's export leaves receipts and no history step (their exports are not history): the receipts only, through `change.rs`.
pub fn record_receipts(cat: &Catalog, task: u64, receipts: &[storylight_catalog::receipts::ExportReceipt]) -> Result<(), String> {
    if receipts.is_empty() {
        return Ok(());
    }
    let msg_id = format!("export-receipts-{task}");
    super::record_change(cat, TOPIC, &msg_id, history::LIBRARY, Actor::User, |tx| {
        tx.export_receipts_add(receipts)?;
        Ok(((), None))
    })
    .map_err(|e| e.to_string())
}

/// The disk half of undoing (or redoing) an export entry, before the history steps: on undo, the files that are there and
/// still as written (to be recycled after the step); on redo, nothing, but only when the files are all still there. `Err` is
/// why the step must not happen; nothing has been touched.
pub fn check(e: &HistoryEntry, redo: bool) -> Result<Vec<PathBuf>, String> {
    let Op::SetExported { files, .. } = (if redo { &e.op } else { &e.inverse }) else {
        return Err("that history step is not an export".into());
    };
    let mut present = Vec::new();
    for g in files {
        match guard_of(Path::new(&g.name)) {
            Some(now) if now.size == g.size && now.mtime_ms == g.mtime_ms => present.push(PathBuf::from(&g.name)),
            Some(_) => return Err(format!("{} has changed since it was exported, so the export is left as it is", g.name)),
            None if redo => return Err(format!("{} is gone (the undo sent it to the Recycle Bin), so it cannot be brought back: export the photos again", g.name)),
            None => {}
        }
    }
    Ok(if redo { Vec::new() } else { present })
}

/// The Recycle Bin the history sends files to: the shell's, and in a test a folder of its own (a test must not fill the
/// user's bin).
pub fn bin(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    {
        let dir = std::env::temp_dir().join("sl-test-bin");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = format!("{}-{}", std::process::id(), path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        std::fs::rename(path, dir.join(name)).map_err(|e| e.to_string())
    }
    #[cfg(not(test))]
    crate::library_cmds::recycle(path)
}

/// Send `files` to the Recycle Bin (never delete for good); the ones that could not go (a drive with no bin, a file in use)
/// stay where they are and are returned.
pub fn recycle_all(files: &[PathBuf], recycler: &dyn Fn(&Path) -> Result<(), String>) -> Vec<String> {
    files.iter().filter(|f| recycler(f).is_err()).map(|f| f.to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-pexp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn entry(cat: &Catalog) -> HistoryEntry {
        cat.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().expect("an entry to undo")
    }

    /// Claude's export is one history step; undo recycles exactly the files it wrote and redo is refused once they are gone.
    /// #1048 4c: the page's Export is the row; it runs off the lane; the remember-folder is a lane step, not a command, and it keeps the person's folder as the
    /// newest recent one; a folder the checks refuse is not remembered;
    #[test]
    fn the_export_row_runs_off_the_lane_and_remembers_the_folder_in_one_lane_step() {
        assert!(crate::commands::list::OFF_LANE.contains(&TOPIC), "the export row runs off the lane");
        assert!(crate::commands::find(REMEMBER).is_none() && !crate::commands::list::OFF_LANE.contains(&REMEMBER), "the remember step is a lane step, not a command");
        let d = std::env::temp_dir().join(format!("sl-export4c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _rx = crate::commands::init_on(bus, cat.clone());
        let wait = std::time::Duration::from_secs(20);
        let out = d.join("out");
        bus.call(storylight_bus::Message::backend(REMEMBER, json!({ "dir": out.to_string_lossy() })), wait).unwrap();
        assert_eq!(cat.settings().export_folder, out.to_string_lossy().trim(), "the folder is the export folder now");
        let before = cat.settings().export_folder;
        let e = bus.call(storylight_bus::Message::backend(TOPIC, json!({ "paths": ["c:/x/a.cr3"], "out_dir": "relative/folder" })), wait).unwrap_err();
        assert!(!e.is_empty() && cat.settings().export_folder == before, "a folder the checks refuse is refused and not remembered: {e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #1071: the receipts of Claude's export ride in its step: written with it, gone with an undo, back with a redo.
    #[test]
    fn an_export_steps_receipts_go_with_an_undo_and_come_back_with_a_redo() {
        let d = temp("receipts");
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let a = d.join("a.jpg");
        std::fs::write(&a, b"one").unwrap();
        let rec = storylight_catalog::receipts::ExportReceipt { photo: "e:/p/a.cr3".into(), destination: "local".into(), location: "d:/out/a.jpg".into(), bytes: 3, fingerprint: "00000000deadbeef".into(), at_ms: 5, task: 11, ..Default::default() };
        record_with(&cat, 11, &[a], vec![rec.clone()]).unwrap();
        assert_eq!(cat.export_receipts_of("e:/p/a.cr3").unwrap(), vec![rec.clone()], "written with the step");
        let undo = crate::commands::history::step(&cat, history::LIBRARY, false, Actor::Assistant).unwrap();
        assert!(matches!(undo, history::Outcome::Applied { .. }), "{undo:?}");
        assert!(cat.export_receipts_of("e:/p/a.cr3").unwrap().is_empty(), "an undo takes the receipts away");
        let redo = crate::commands::history::step(&cat, history::LIBRARY, true, Actor::Assistant).unwrap();
        assert!(matches!(redo, history::Outcome::Applied { .. }), "{redo:?}");
        assert_eq!(cat.export_receipts_of("e:/p/a.cr3").unwrap(), vec![rec.clone()], "a redo puts them back");
        let undo2 = crate::commands::history::step(&cat, history::LIBRARY, false, Actor::Assistant).unwrap();
        assert!(matches!(undo2, history::Outcome::Applied { .. }), "{undo2:?}");
        assert!(cat.export_receipts_of("e:/p/a.cr3").unwrap().is_empty(), "and a second undo takes them away again (undo, redo, undo)");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_export_is_one_step_and_undo_recycles_what_it_wrote() {
        let d = temp("round");
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let (a, b) = (d.join("a.jpg"), d.join("b.jpg"));
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&b, b"two").unwrap();
        record(&cat, 7, &[a.clone(), b.clone()]).unwrap();
        let e = entry(&cat);
        assert_eq!((e.topic.as_str(), e.actor.as_str(), e.label.as_str()), (TOPIC, "assistant", "Claude: Export 2 photo(s)"));
        let todo = check(&e, false).unwrap();
        assert_eq!(todo.len(), 2);
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let to_bin = |p: &Path| std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string());
        assert!(recycle_all(&todo, &to_bin).is_empty());
        assert!(!a.exists() && !b.exists() && bin.join("a.jpg").exists());
        let step = crate::commands::history::step(&cat, history::LIBRARY, false, Actor::Assistant).unwrap();
        assert!(matches!(step, history::Outcome::Applied { .. }), "the catalog step applies: {step:?}");
        let redo = cat.transaction(|tx| tx.history_redo_next(history::LIBRARY)).unwrap().expect("a redo");
        assert!(check(&redo, true).unwrap_err().contains("export the photos again"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file changed since the export is not Claude's to recycle: the undo is refused and nothing moves; a file already gone
    /// is nothing to undo.
    #[test]
    fn undo_refuses_a_changed_file_and_skips_a_missing_one() {
        let d = temp("guard");
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let (a, b) = (d.join("a.jpg"), d.join("b.jpg"));
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&b, b"two").unwrap();
        record(&cat, 8, &[a.clone(), b.clone()]).unwrap();
        let e = entry(&cat);
        std::fs::remove_file(&b).unwrap();
        assert_eq!(check(&e, false).unwrap(), vec![a.clone()], "the missing one is skipped");
        std::fs::write(&a, b"edited by hand, longer").unwrap();
        assert!(check(&e, false).unwrap_err().contains("has changed since it was exported"));
        assert!(a.exists(), "nothing was touched");
        assert!(record(&cat, 9, &[d.join("nope.jpg")]).is_err(), "no file, no step");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A bin that refuses leaves the file in place and says which.
    #[test]
    fn a_file_the_bin_refuses_stays_and_is_reported() {
        let d = temp("nobin");
        let a = d.join("a.jpg");
        std::fs::write(&a, b"one").unwrap();
        let left = recycle_all(&[a.clone()], &|_: &Path| Err("no bin".to_string()));
        assert_eq!(left, vec![a.to_string_lossy().into_owned()]);
        assert!(a.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

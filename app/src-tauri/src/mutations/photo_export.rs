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

/// `photo.export.run`: start the export; the task's id is the reply.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let paths: Vec<String> = c.msg.payload.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if paths.is_empty() {
        return Err("paths is required: the photos to export".into());
    }
    let out_dir = c.msg.payload.get("out_dir").and_then(Value::as_str);
    let cat = CATALOG.get().cloned().ok_or("the catalog is not ready")?;
    let task = crate::export::start_export(cat, paths, out_dir, super::actor_of(&c.msg.payload))?;
    Ok(Run::Done(json!({ "task": task })))
}

/// Record the export that task `task` made of `files` as one library history step.
pub fn record(cat: &Catalog, task: u64, files: &[PathBuf]) -> Result<(), String> {
    let guards: Vec<FileGuard> = files.iter().filter_map(|f| guard_of(f)).collect();
    if guards.is_empty() {
        return Err("no exported file is there to record".into());
    }
    let msg_id = format!("export-{task}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let label = format!("Claude: Export {} photo(s)", guards.len());
    let (forward, inverse) = (Op::SetExported { files: guards.clone(), present: true }, Op::SetExported { files: guards, present: false });
    cat.transaction(|tx| {
        history::record(tx, &history::Entry { scope: history::LIBRARY, msg_id: &msg_id, topic: TOPIC, actor: Actor::Assistant, label }, &forward, &inverse)
    })
    .map_err(|e| {
        crate::applog::warn("export", &format!("could not record the export for undo: {e}"));
        e.to_string()
    })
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
    #[test]
    fn an_export_is_one_step_and_undo_recycles_what_it_wrote() {
        let d = temp("round");
        let cat = Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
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
        let step = crate::mutations::history::step(&cat, history::LIBRARY, false, Actor::Assistant).unwrap();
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
        let cat = Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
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

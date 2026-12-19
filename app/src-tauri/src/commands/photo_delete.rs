//! `photo.delete.run` — delete photos from disk, with an undo, and never for good (#859).
//!
//! Request payload: `{ "collection": "<folder>", "files": ["a.cr3", ...], "expect"?: [{ "file", "size" }], "actor"?: "user" }`. The files, and the
//! `.xmp` sidecars they own, are MOVED at once into a hidden holding folder inside the library root (`<root>\.storylight-deleted\<time>\<the
//! collection's place under the root>`), a rename on one drive, and the photos leave the catalog (the same rows [`super::photo_remove`] takes, but
//! not put on the excluded list: the files are gone from the folder, and a copy put back later is simply new). One undo step: undo moves the files
//! back where they were and the rows come back. Thirty minutes after the delete, or when Storylight closes, whichever is first, the held files are
//! SENT TO THE RECYCLE BIN (the call every other recycle in the app uses), and anything left in the holding folder from before (a crash, a kill) goes
//! to the bin at the next start. After that, getting them back is Windows' Recycle Bin, not Storylight. Storylight never deletes a file for good.
//!
//! Safety: only a person asks (an agent may suggest it, not do it); only files inside the library root, only the exact files named; a file that is not
//! there or no longer the size the dialog showed is skipped and named, the rest go; a name taken again when undoing refuses the undo and says so; the
//! holding folder is a dot folder, so the folder walk never shows or imports it; every move, restore and bin is logged with the path.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use storylight_catalog::{ops::By, ops::FileGuard, pathkey, Actor, Catalog, HistoryEntry, Op, SeqId};

use super::history;
use super::photo_collection::{move_disk, Disk, Moved};
use crate::commands::{Ctx, Run};

pub const TOPIC: &str = "photo.delete.run";
/// The holding folder's name, directly under the library root. A dot folder: the folder walk and the import skip it.
pub const HOLD_DIR: &str = ".storylight-deleted";
/// How long the held files stay undoable before they go to the Recycle Bin.
pub const HOLD_MINUTES: i64 = 30;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Rename-only moves: the holding folder is on the collection's own drive.
pub fn disk() -> Disk<'static> {
    Disk { recycler: &crate::library_cmds::recycle, same_volume: Some(true) }
}

/// Where the files of the collection at `coll_dir` are held for a deletion made at `at_ms`.
fn holding_dir(root: &Path, coll_dir: &Path, at_ms: i64) -> Result<PathBuf, String> {
    let rel = pathkey::canon(&coll_dir.to_string_lossy());
    let root_key = pathkey::canon(&root.to_string_lossy());
    let rest = rel.strip_prefix(&root_key).map(|r| r.trim_start_matches('/')).ok_or_else(|| "the collection is not inside the library folder".to_string())?;
    let mut d = root.join(HOLD_DIR).join(at_ms.to_string());
    for part in rest.split('/').filter(|p| !p.is_empty()) {
        d = d.join(part);
    }
    Ok(d)
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// What a deletion did: the files held, the ones skipped (and why), and where they are held.
pub struct Deleted {
    pub held: Vec<String>,
    pub skipped: Vec<(String, String)>,
    pub dir: PathBuf,
}

/// Delete `files` of `coll_dir` (a collection under `root`): the files move, then the catalog records one step; a catalog that cannot record it puts
/// the files back. `expect` is each file's size as the dialog showed it (a file that differs is skipped).
pub fn perform(cat: &Catalog, root: &Path, coll_dir: &Path, files: &[String], expect: &[(String, u64)], msg_id: &str, actor: Actor, at_ms: i64) -> Result<Deleted, String> {
    for f in files {
        let bare = Path::new(f).file_name().map(|n| n == f.as_str()).unwrap_or(false);
        if f.is_empty() || !bare || f.contains('/') || f.contains('\\') || f.contains("..") {
            return Err(format!("Refusing suspicious filename: {f:?}"));
        }
    }
    let hold = holding_dir(root, coll_dir, at_ms)?;
    let mut ok: Vec<String> = Vec::new();
    let mut skipped: Vec<(String, String)> = Vec::new();
    for f in files {
        let p = coll_dir.join(f);
        let Ok(m) = std::fs::metadata(&p) else {
            skipped.push((f.clone(), "it is not in the folder any more".into()));
            continue;
        };
        if let Some((_, size)) = expect.iter().find(|(n, _)| n.eq_ignore_ascii_case(f)) {
            if *size != m.len() {
                skipped.push((f.clone(), "it changed since the question was asked".into()));
                continue;
            }
        }
        ok.push(f.clone());
    }
    if ok.is_empty() {
        return Err(if skipped.is_empty() { "no photos to delete".into() } else { format!("nothing was deleted: {}", skipped.iter().map(|(f, w)| format!("{f} ({w})")).collect::<Vec<_>>().join("; ")) });
    }
    let moved = move_disk(coll_dir, &hold, &ok, &disk())?;
    let guard = match moved.guards() {
        Ok(g) => g,
        Err(e) => {
            moved.rollback();
            return Err(e);
        }
    };
    let collection = pathkey::canon_keep_case(&coll_dir.to_string_lossy());
    let op = Op::Batch {
        ops: vec![
            Op::RemoveFiles { collection: collection.clone(), files: ok.clone(), exclude: false },
            Op::SetHeld { collection: collection.clone(), dir: pathkey::canon_keep_case(&hold.to_string_lossy()), files: guard.clone(), held: true },
        ],
    };
    let label = if ok.len() == 1 { "Delete 1 photo from disk".to_string() } else { format!("Delete {} photos from disk", ok.len()) };
    let made = crate::commands::record_change(cat, TOPIC, msg_id, history::LIBRARY, actor, |tx| {
        let (forward, inverse) = op.apply_recorded(tx, &By { actor, seq: SeqId::next() })?;
        if inverse.is_empty() {
            return Ok((Vec::new(), None));
        }
        let facts = forward.facts(&inverse, tx)?;
        Ok((facts, Some(crate::commands::Recorded { forward, inverse, label: label.clone() })))
    });
    match made {
        Ok(facts) => {
            crate::commands::publish_facts(&facts, msg_id, actor, "update");
            for g in &guard {
                crate::applog::proc(&format!("deleted from disk (held, undoable): {} ({} bytes)", hold.join(&g.name).display(), g.size));
            }
            moved.finish(&disk());
            Ok(Deleted { held: ok, skipped, dir: hold })
        }
        Err(e) => {
            moved.rollback();
            Err(format!("The catalog could not record the delete ({e}); the files were put back."))
        }
    }
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    if super::actor_of(p) == Actor::Assistant {
        return Err("Deleting a person's photos from disk is theirs to do: suggest it, and they can delete them from the photo's menu.".into());
    }
    // The photos are named either as a folder and its file names, or by their own paths (`paths`: the page holds a photo's key and never splits it, #1070 A3);
    // the folder and the names are then read from the paths here.
    let (collection, files): (String, Vec<String>) = match (p.get("collection").and_then(Value::as_str).filter(|s| !s.trim().is_empty()), strings(p, "paths")) {
        (Some(folder), _) => (folder.to_string(), strings(p, "files")),
        (None, paths) if !paths.is_empty() => {
            let parsed = paths.iter().map(|t| storylight_ingest::location::File::parse(t).map_err(|e| format!("{t}: {e}"))).collect::<Result<Vec<_>, _>>()?;
            let folder = parsed[0].folder().clone();
            if parsed.iter().any(|f| f.folder() != &folder) {
                return Err("paths are in more than one folder: delete one folder's photos at a time".into());
            }
            (folder.key_keep_case(), parsed.iter().map(|f| f.name().to_string()).collect())
        }
        _ => return Err("collection is required (the folder the photos are in), or paths: the photos to delete".into()),
    };
    let collection = collection.as_str();
    if files.is_empty() {
        return Err("files is required: the photos to delete".into());
    }
    let live = c.cat.collections().map_err(|e| e.to_string())?.iter().any(|x| pathkey::canon(&x.0) == pathkey::canon(collection));
    if !live {
        return Err(format!("{collection} is not a collection"));
    }
    // The photo's OWN root (#870): the library, or the Overflow place it is read in. Its holding folder is inside that root, so the move never
    // leaves the drive: an Overflow photo is held in `M:\.storylight-deleted`, the one sanctioned write to M.
    let settings = c.cat.settings();
    if settings.library_root.trim().is_empty() && settings.overflow.is_empty() && settings.library_more.is_empty() {
        return Err("Delete from disk needs a library folder (Settings): it only works inside it.".into());
    }
    let Some(root) = storylight_catalog::root_of_in(&settings, collection).map(|r| r.path) else {
        return Err(format!("Delete from disk only works inside the library folder ({}) or one of the other listed folders; {collection} is outside them.", pathkey::display(&settings.library_root)));
    };
    let expect: Vec<(String, u64)> = p
        .get("expect")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|e| Some((e.get("file")?.as_str()?.to_string(), e.get("size")?.as_u64()?))).collect())
        .unwrap_or_default();
    let d = perform(c.cat, Path::new(&root), Path::new(collection), &files, &expect, &c.msg.id, Actor::User, now_ms())?;
    Ok(Run::Done(json!({
        "count": d.held.len(),
        "files": d.held,
        "skipped": d.skipped.iter().map(|(f, w)| json!({ "file": f, "why": w })).collect::<Vec<_>>(),
        "held_in": d.dir.to_string_lossy(),
    })))
}

/// The disk half of undoing (or redoing) a delete entry, before the history steps the catalog: undo takes the files out of the holding folder and puts
/// them back where they were; redo holds them again. `Err` is the reason the step must not happen, and nothing has moved.
pub fn step_disk(e: &HistoryEntry, redo: bool, disk: &Disk) -> Result<Moved, String> {
    let op = if redo { &e.op } else { &e.inverse };
    let held = held_of(op).ok_or("that history step is not a delete")?;
    let (collection, dir, files, now_held) = held;
    let (from, to) = if now_held { (PathBuf::from(&collection), PathBuf::from(&dir)) } else { (PathBuf::from(&dir), PathBuf::from(&collection)) };
    for g in &files {
        let m = std::fs::metadata(from.join(&g.name));
        match m {
            Err(_) if !now_held => {
                return Err(format!("{} is not in the holding folder any more: held files go to the Recycle Bin after {HOLD_MINUTES} minutes or when Storylight closes. Restore it from the Recycle Bin, then Synchronize.", g.name));
            }
            Err(_) => return Err(format!("{} is not in {} any more, so the delete cannot be done again", g.name, from.display())),
            Ok(m) => {
                let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                if m.len() != g.size || mtime != g.mtime_ms {
                    return Err(format!("{} has changed since it was deleted, so the step is left as it is", g.name));
                }
            }
        }
    }
    let photos: Vec<String> = files.iter().filter(|g| !g.name.to_ascii_lowercase().ends_with(".xmp")).map(|g| g.name.clone()).collect();
    move_disk(&from, &to, &photos, disk).map_err(|why| if now_held { why } else { format!("{why} The deleted copy stays in the holding folder.") })
}

/// The `SetHeld` inside an op: where the collection is, where the files are held, the files (with their sidecars) and whether this op holds them.
fn held_of(op: &Op) -> Option<(String, String, Vec<FileGuard>, bool)> {
    match op {
        Op::SetHeld { collection, dir, files, held } => Some((collection.clone(), dir.clone(), files.clone(), *held)),
        Op::Batch { ops } => ops.iter().find_map(held_of),
        _ => None,
    }
}

// ------------------------------------------------------------------ the end of the holding

/// Send every held file older than `max_age_ms` (at `now_ms`) to the bin, and remove the holding entries that are empty. `bin` is the shell's
/// Recycle Bin call (a test stands in for it); a file it will not take stays where it is and is returned. A holding entry is a folder named for the
/// time of the delete in milliseconds.
pub fn purge(root: &Path, now: i64, max_age_ms: i64, bin: &dyn Fn(&Path) -> Result<(), String>) -> (usize, Vec<String>) {
    let hold = root.join(HOLD_DIR);
    let Ok(entries) = std::fs::read_dir(&hold) else { return (0, Vec::new()) };
    let (mut binned, mut left) = (0usize, Vec::new());
    for entry in entries.filter_map(|e| e.ok()) {
        let Some(at) = entry.file_name().to_string_lossy().parse::<i64>().ok() else { continue };
        if now - at < max_age_ms {
            continue;
        }
        let mut files = Vec::new();
        collect_files(&entry.path(), &mut files);
        let mut all = true;
        for f in &files {
            match bin(f) {
                Ok(()) => {
                    binned += 1;
                    crate::applog::proc(&format!("held file sent to the Recycle Bin: {}", f.display()));
                }
                Err(e) => {
                    all = false;
                    left.push(f.to_string_lossy().into_owned());
                    crate::applog::warn("proc", &format!("held file {} could not go to the Recycle Bin ({e}); it stays in the holding folder", f.display()));
                }
            }
        }
        if all {
            remove_empty_dirs(&entry.path());
        }
    }
    (binned, left)
}

/// The files under `dir`, found without following a link (a link, a junction, is neither listed nor entered).
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(t) = e.file_type() else { continue };
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            collect_files(&e.path(), out);
        } else if t.is_file() {
            out.push(e.path());
        }
    }
}

/// Take away `dir` and the folders under it, bottom-up, only while each is empty: `remove_dir` refuses a folder with anything left in it (a file the
/// listing missed, a link), so nothing is ever deleted for good here.
fn remove_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            if e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false) {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// The roots whose holding folders can be purged now: the library and each Overflow place, but only the ones that are THERE. A root on a drive that
/// is not plugged in (#870) keeps what it holds, and is purged when the drive comes back.
fn purgeable_roots(cat: &Catalog) -> Vec<PathBuf> {
    storylight_catalog::roots_in(&cat.settings()).into_iter().map(|r| PathBuf::from(r.path)).filter(|p| p.is_dir()).collect()
}

/// The holding folder entries that are due, in every root: at the next start and once a minute while Storylight runs (thirty minutes after the delete).
pub fn purge_due(cat: &Catalog) {
    for root in purgeable_roots(cat) {
        purge(&root, now_ms(), HOLD_MINUTES * 60_000, &crate::library_cmds::recycle);
    }
}

/// Everything still held goes to the bin: Storylight is closing. A root that is offline is left as it is.
pub fn purge_all(cat: &Catalog) {
    for root in purgeable_roots(cat) {
        purge(&root, now_ms(), 0, &crate::library_cmds::recycle);
    }
}

/// A thread that sends the due held files to the bin: once at start (leftovers) and then every minute.
pub fn spawn_purger(cat: std::sync::Arc<Catalog>) {
    let _ = crate::spawn::spawn_named("held-purge", crate::spawn::Kind::Place(storylight_metrics::place::Place::Upkeep), crate::spawn::Prio::Normal, move || {
        crate::splash::wait(); // the leftovers at start are Upkeep: not while the splash is up (#983 D2c-3)
        loop {
            purge_due(&cat);
            std::thread::sleep(std::time::Duration::from_secs(60)); // a period, not a startup guess
        }
    });
}

#[cfg(test)]
mod purger_start_tests {
    /// #983 D2c-3: the purger's first pass (the leftovers) waits for the splash to be gone; the minute between passes stays a period.
    #[test]
    fn the_first_purge_waits_for_the_splash() {
        let src = include_str!("photo_delete.rs");
        let body = src.split("pub fn spawn_purger(").nth(1).unwrap().split("\n}\n").next().unwrap();
        let wait = body.find("splash::wait()").expect("it waits for the splash");
        let first = body.find("purge_due(").expect("and purges");
        assert!(wait < first, "before the first pass, not after it");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use storylight_bus::Message;

    fn setup(name: &str) -> (PathBuf, PathBuf, Catalog) {
        let root = std::env::temp_dir().join(format!("sl-delete-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lib = root.join("library");
        let shoot = lib.join("2026").join("shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let cat = Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        let mut s = cat.settings();
        s.library_root = pathkey::canon_keep_case(&lib.to_string_lossy());
        cat.save_settings(&s).unwrap();
        cat.collection_add(&pathkey::canon_keep_case(&shoot.to_string_lossy()), "Shoot", "registered").unwrap();
        (lib, shoot, cat)
    }

    fn put(cat: &Catalog, shoot: &Path, name: &str, bytes: &[u8]) {
        std::fs::write(shoot.join(name), bytes).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&pathkey::canon(&shoot.join(name).to_string_lossy())).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    }

    fn flagged(cat: &Catalog, shoot: &Path) -> usize {
        cat.flags_under(&pathkey::canon(&shoot.to_string_lossy())).unwrap().len()
    }

    fn send(cat: &Catalog, topic: &str, payload: Value) -> Result<Value, String> {
        crate::commands::execute(crate::commands::find(topic).unwrap(), cat, storylight_bus::bus(), &Message::backend(topic, payload))
    }

    /// A delete moves exactly the listed files and their sidecars into the holding folder, takes the rows, is one undo step, undo puts the files
    /// back to their paths, and redo holds them again; a file that is not there is skipped and named.
    #[test]
    fn delete_holds_the_files_and_undo_brings_them_back() {
        let (lib, shoot, cat) = setup("hold");
        for n in ["a.CR3", "b.CR3", "c.CR3"] {
            put(&cat, &shoot, n, n.as_bytes());
        }
        std::fs::write(shoot.join("a.xmp"), b"<x/>").unwrap();
        let d = perform(&cat, &lib, &shoot, &["a.CR3".into(), "b.CR3".into(), "gone.CR3".into()], &[], "m1", Actor::User, 1_000).unwrap();
        assert_eq!(d.held, vec!["a.CR3".to_string(), "b.CR3".to_string()]);
        assert_eq!(d.skipped.len(), 1, "a file that is not there is named, the rest go");
        assert!(!shoot.join("a.CR3").exists() && !shoot.join("a.xmp").exists() && !shoot.join("b.CR3").exists(), "the files and the sidecar left the folder");
        assert!(shoot.join("c.CR3").exists(), "the file not listed stayed");
        let held = lib.join(HOLD_DIR).join("1000").join("2026").join("shoot");
        assert!(held.join("a.CR3").exists() && held.join("a.xmp").exists() && held.join("b.CR3").exists(), "they are in the holding folder, under the collection's own place");
        assert_eq!(flagged(&cat, &shoot), 1, "the rows are gone, the other photo's stays");
        assert_eq!(cat.history_list("library", 20).unwrap().len(), 1, "one undo step");
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
        assert!(shoot.join("a.CR3").exists() && shoot.join("a.xmp").exists() && shoot.join("b.CR3").exists(), "undo moves them back to their paths");
        assert_eq!(flagged(&cat, &shoot), 3, "and the rows come back");
        let r = send(&cat, "history.redo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
        assert!(!shoot.join("a.CR3").exists() && held.join("a.CR3").exists(), "redo holds them again");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// #1048 4b: an undecodable file is deleted through the row like any photo (the Recycle Bin handler it had is gone). The sidecar rules the old recycle
    /// had hold: the raw of a pair takes the sidecar it owns and not the JPEG beside it; a JPEG beside a raw owns nothing; and the bytes come back as they
    /// were on undo, the sidecar too.
    /// #1070 A3: the page names photos by their own paths and never splits one: `paths` is the folder and the names read from them, one folder at a time.
    #[test]
    fn photos_can_be_named_by_their_own_paths() {
        let (lib, shoot, cat) = setup("paths");
        for n in ["a.CR3", "b.CR3"] {
            put(&cat, &shoot, n, n.as_bytes());
        }
        let key = |n: &str| pathkey::canon(&shoot.join(n).to_string_lossy());
        let r = send(&cat, "photo.delete.run", json!({ "paths": [key("a.CR3")] })).unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert!(!shoot.join("a.CR3").exists() && shoot.join("b.CR3").exists(), "the named photo is held, the other stays");
        let other = lib.join("2026").join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("z.CR3"), b"z").unwrap();
        let both_folders = send(&cat, "photo.delete.run", json!({ "paths": [key("b.CR3"), pathkey::canon(&other.join("z.CR3").to_string_lossy())] }));
        assert!(both_folders.unwrap_err().contains("more than one folder"));
        assert!(send(&cat, "photo.delete.run", json!({})).is_err(), "neither a collection nor paths is refused");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    #[test]
    fn an_undecodable_file_is_held_with_the_sidecar_it_owns_and_undo_restores_both_exactly() {
        let (lib, shoot, cat) = setup("undecodable");
        for (n, b) in [("IMG_1.CR3", &b"\x00not a raw"[..]), ("IMG_1.JPG", b"jpg"), ("IMG_2.CR3", b"raw2"), ("IMG_2.JPG", b"jpg2")] {
            put(&cat, &shoot, n, b);
        }
        std::fs::write(shoot.join("IMG_1.xmp"), b"<x:one/>").unwrap();
        std::fs::write(shoot.join("IMG_2.xmp"), b"<x:two/>").unwrap();
        let held = |at: i64| lib.join(HOLD_DIR).join(at.to_string()).join("2026").join("shoot");
        // the raw of a pair: the raw and the sidecar it owns are held, the JPEG stays
        perform(&cat, &lib, &shoot, &["IMG_1.CR3".into()], &[], "u1", Actor::User, 10).unwrap();
        assert!(!shoot.join("IMG_1.CR3").exists() && !shoot.join("IMG_1.xmp").exists() && shoot.join("IMG_1.JPG").exists(), "raw and sidecar went, the JPEG stayed");
        assert!(held(10).join("IMG_1.CR3").exists() && held(10).join("IMG_1.xmp").exists());
        // a JPEG beside a raw owns nothing: its raw's sidecar stays
        perform(&cat, &lib, &shoot, &["IMG_2.JPG".into()], &[], "u2", Actor::User, 20).unwrap();
        assert!(!shoot.join("IMG_2.JPG").exists() && shoot.join("IMG_2.CR3").exists() && shoot.join("IMG_2.xmp").exists(), "the sidecar stayed with the raw");
        // undo both, newest first: every byte is back
        for _ in 0..2 {
            let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
            assert_eq!(r["status"], "applied", "{r}");
        }
        assert_eq!(std::fs::read(shoot.join("IMG_1.CR3")).unwrap(), b"\x00not a raw");
        assert_eq!(std::fs::read(shoot.join("IMG_1.xmp")).unwrap(), b"<x:one/>");
        assert_eq!(std::fs::read(shoot.join("IMG_2.JPG")).unwrap(), b"jpg2");
        assert_eq!(flagged(&cat, &shoot), 4, "and the rows are back");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// A file that changed since the dialog is skipped and named; a name taken again refuses the undo, nothing overwritten; once the held files
    /// are gone the undo says where they went.
    #[test]
    fn a_changed_file_is_skipped_and_a_taken_name_or_a_binned_file_refuses_the_undo() {
        let (lib, shoot, cat) = setup("taken");
        put(&cat, &shoot, "a.CR3", b"raw a");
        put(&cat, &shoot, "b.CR3", b"raw b");
        let d = perform(&cat, &lib, &shoot, &["a.CR3".into(), "b.CR3".into()], &[("b.CR3".into(), 99)], "m2", Actor::User, 2_000).unwrap();
        assert_eq!(d.held, vec!["a.CR3".to_string()]);
        assert!(d.skipped.iter().any(|(f, w)| f == "b.CR3" && w.contains("changed")), "named with its reason");
        assert!(shoot.join("b.CR3").exists(), "the changed file was not touched");
        std::fs::write(shoot.join("a.CR3"), b"a new one").unwrap();
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "refused", "{r}");
        assert!(r["why"].as_str().unwrap().contains("already exists"), "{r}");
        assert_eq!(std::fs::read(shoot.join("a.CR3")).unwrap(), b"a new one", "nothing was overwritten");
        std::fs::remove_file(shoot.join("a.CR3")).unwrap();
        let bin = |p: &Path| -> Result<(), String> { std::fs::remove_file(p).map_err(|e| e.to_string()) };
        purge(&lib, i64::MAX / 2, 0, &bin);
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "refused", "{r}");
        assert!(r["why"].as_str().unwrap().contains("Recycle Bin"), "{r}");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    #[test]
    fn an_agent_cannot_delete_and_a_collection_outside_the_library_is_refused() {
        let (lib, shoot, cat) = setup("refuse");
        put(&cat, &shoot, "a.CR3", b"raw a");
        let outside = lib.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("x.CR3"), b"x").unwrap();
        cat.collection_add(&pathkey::canon_keep_case(&outside.to_string_lossy()), "Elsewhere", "registered").unwrap();
        let e = send(&cat, TOPIC, json!({ "collection": shoot.to_string_lossy(), "files": ["a.CR3"], "actor": "assistant" })).unwrap_err();
        assert!(e.contains("theirs to do"), "{e}");
        let e = send(&cat, TOPIC, json!({ "collection": outside.to_string_lossy(), "files": ["x.CR3"] })).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        let e = send(&cat, TOPIC, json!({ "collection": shoot.to_string_lossy(), "files": ["sub/a.CR3"] })).unwrap_err();
        assert!(e.contains("suspicious"), "{e}");
        assert!(outside.join("x.CR3").exists() && shoot.join("a.CR3").exists(), "nothing moved");
        assert!(crate::commands::find(TOPIC).unwrap().mcp.is_none(), "no agent tool");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// The bus command does it, and the holding folder is a dot folder, which the folder walk skips.
    /// Clearing a holding entry removes only empty folders: a file the bin call left behind survives (nothing is deleted for good), and a link
    /// in the entry is neither followed nor listed.
    #[test]
    fn purging_removes_only_empty_folders_and_never_follows_a_link() {
        let (lib, shoot, cat) = setup("empty-only");
        put(&cat, &shoot, "a.CR3", b"raw a");
        perform(&cat, &lib, &shoot, &["a.CR3".into()], &[], "m5", Actor::User, 5_000).unwrap();
        let entry = lib.join(HOLD_DIR).join("5000");
        // a file the listing never saw, deeper in the entry
        let stray = entry.join("2026").join("shoot").join("deeper");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join("stray.bin"), b"keep").unwrap();
        // the bin call says yes but takes nothing away: the folder is then not empty
        let polite = |_: &Path| -> Result<(), String> { Ok(()) };
        let (n, _) = purge(&lib, i64::MAX / 2, 0, &polite);
        assert_eq!(n, 2, "both listed files were handed to the bin");
        assert!(stray.join("stray.bin").exists(), "a file still there is never deleted for good");
        assert!(entry.join("2026").join("shoot").join("a.CR3").exists(), "neither is one the bin did not take");
        // a link to a folder outside is not followed
        let outside = lib.parent().unwrap().join("outside-target");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious.CR3"), b"mine").unwrap();
        let link = entry.join("link");
        if std::os::windows::fs::symlink_dir(&outside, &link).is_ok() {
            let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
            let bin = |p: &Path| -> Result<(), String> {
                seen.borrow_mut().push(p.to_string_lossy().into_owned());
                Ok(())
            };
            purge(&lib, i64::MAX / 2, 0, &bin);
            assert!(!seen.borrow().iter().any(|p| p.contains("precious")), "a file behind a link is not listed");
            assert!(outside.join("precious.CR3").exists(), "and not touched");
        }
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// #870: an Overflow photo is held on ITS OWN root (a second temp dir stands in for M:), never copied across drives, and the purge of an
    /// offline root (one that is not there) leaves everything alone and the library's still purges.
    #[test]
    fn an_overflow_photo_is_held_on_its_own_root_and_an_offline_root_is_left_alone() {
        let (lib, shoot, cat) = setup("overflow");
        let m = lib.parent().unwrap().join("M").join("media");
        let year = m.join("1999").join("Trip");
        std::fs::create_dir_all(&year).unwrap();
        let mut s = cat.settings();
        s.overflow = vec![storylight_ingest::OverflowRoot { path: pathkey::canon_keep_case(&m.to_string_lossy()), name: "Overflow".into(), read_only: true, ..Default::default() }];
        cat.save_settings(&s).unwrap();
        cat.collection_add(&pathkey::canon_keep_case(&year.to_string_lossy()), "Trip", "registered").unwrap();
        put(&cat, &year, "o.CR3", b"overflow raw");
        put(&cat, &shoot, "l.CR3", b"library raw");
        let r = send(&cat, TOPIC, json!({ "collection": year.to_string_lossy(), "files": ["o.CR3"] })).unwrap();
        assert_eq!(r["count"], 1, "{r}");
        let on_m = m.join(HOLD_DIR);
        assert!(on_m.is_dir() && !lib.join(HOLD_DIR).exists(), "the holding folder is on M, not on the library's drive");
        assert!(!year.join("o.CR3").exists() && std::fs::read_dir(&on_m).unwrap().count() == 1, "the file is held there");
        let r = send(&cat, TOPIC, json!({ "collection": shoot.to_string_lossy(), "files": ["l.CR3"] })).unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert!(lib.join(HOLD_DIR).is_dir(), "a library photo is still held in the library");
        // a collection in no root is refused
        let stray = lib.parent().unwrap().join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        cat.collection_add(&pathkey::canon_keep_case(&stray.to_string_lossy()), "Stray", "registered").unwrap();
        let e = send(&cat, TOPIC, json!({ "collection": stray.to_string_lossy(), "files": ["x.CR3"] })).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        // the roots that can be purged: M goes away (unplugged), and only the library is left to purge
        assert_eq!(purgeable_roots(&cat).len(), 2);
        std::fs::remove_dir_all(lib.parent().unwrap().join("M")).unwrap();
        let roots = purgeable_roots(&cat);
        assert_eq!(roots.len(), 1, "an offline root is not purged: {roots:?}");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    #[test]
    fn the_command_holds_the_files() {
        let (lib, shoot, cat) = setup("cmd");
        put(&cat, &shoot, "a.CR3", b"raw a");
        let r = send(&cat, TOPIC, json!({ "collection": shoot.to_string_lossy(), "files": ["a.CR3"] })).unwrap();
        assert_eq!(r["count"], 1, "{r}");
        assert!(lib.join(HOLD_DIR).is_dir() && HOLD_DIR.starts_with('.'), "a dot folder: the walk skips it");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// After thirty minutes the held files go to the bin (the call is a closure here), not before; at close everything goes; a file the bin refuses
    /// stays held; the holding folder's entries disappear once empty.
    #[test]
    fn held_files_go_to_the_bin_after_thirty_minutes_or_at_close() {
        let (lib, shoot, cat) = setup("purge");
        put(&cat, &shoot, "a.CR3", b"raw a");
        put(&cat, &shoot, "b.CR3", b"raw b");
        perform(&cat, &lib, &shoot, &["a.CR3".into()], &[], "m3", Actor::User, 10_000).unwrap();
        perform(&cat, &lib, &shoot, &["b.CR3".into()], &[], "m4", Actor::User, 10_000 + 20 * 60_000).unwrap();
        let sent: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let bin = |p: &Path| -> Result<(), String> {
            sent.borrow_mut().push(p.file_name().unwrap().to_string_lossy().into_owned());
            std::fs::remove_file(p).map_err(|e| e.to_string()) // what the real bin does: the file leaves the folder
        };
        let age = HOLD_MINUTES * 60_000;
        let (n, left) = purge(&lib, 10_000 + 10 * 60_000, age, &bin);
        assert_eq!((n, left.len()), (0, 0), "ten minutes after the first: nothing yet");
        let (n, _) = purge(&lib, 10_000 + age, age, &bin);
        assert_eq!(n, 1, "thirty minutes after the first delete it goes");
        assert_eq!(*sent.borrow(), vec!["a.CR3".to_string()]);
        assert!(!lib.join(HOLD_DIR).join("10000").exists(), "and its holding entry is gone");
        assert!(lib.join(HOLD_DIR).join((10_000 + 20 * 60_000).to_string()).exists(), "the later one is still held");
        let refuse = |_: &Path| -> Result<(), String> { Err("no bin on this drive".into()) };
        let (n, left) = purge(&lib, i64::MAX / 2, 0, &refuse);
        assert_eq!((n, left.len()), (0, 1), "at close, a file the bin will not take stays held and is named");
        let (n, left) = purge(&lib, i64::MAX / 2, 0, &bin);
        assert_eq!((n, left.len()), (1, 0), "and goes when the bin takes it");
        assert!(std::fs::read_dir(lib.join(HOLD_DIR)).unwrap().next().is_none(), "the holding folder is empty");
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }
}

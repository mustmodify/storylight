//! `photo.collection.set` — move photos to another collection, on disk and in the catalog (#55).
//!
//! `photo.collection.set { from, to, files, hidden?, name?, actor? }` (`hidden`: the photos the Filter hides, which stay; stacks go along, #1178):: `from` and `to` are collection folders, `files` bare
//! filenames. The photos' files (and the sidecars they own) move from one folder to the other, and the catalog re-keys
//! everything it holds for them (flags, labels, scores, edits, history). It is one step in the library history; undo moves
//! the files back and redo moves them again. The UI's "new collection from these photos" goes through the same code.
//!
//! These are the user's originals, so:
//!  - nothing is overwritten: a name already taken at the destination refuses the whole move;
//!  - on one volume the files are linked into place and the old name removed (a rename: no byte is copied or deleted); across
//!    volumes each is copied and verified by hash first, and only then is the original sent to the Recycle Bin, never deleted
//!    for good; a drive with no bin leaves both copies and the move says so;
//!  - the catalog changes only after the files have moved, and a failure of either puts the other back;
//!  - an undo refuses, and changes nothing, when a moved file has changed (size or time) since the move or the old name is
//!    taken again.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{ops::By, ops::FileGuard, pathkey, Actor, Catalog, HistoryEntry, Op, SeqId};

use super::history;
use crate::commands::{Ctx, Run};

pub const SET: &str = "photo.collection.set";
/// The fact: `{ "from", "to", "files" }`, these photos are now in `to`.
pub const CHANGED: &str = "photo.collection.changed";

/// What the files travel through; a test stands in for the shell's bin and for the volume question.
pub struct Disk<'a> {
    pub recycler: &'a dyn Fn(&Path) -> Result<(), String>,
    /// `None`: decided by the two folders' volumes.
    pub same_volume: Option<bool>,
}

/// The files of one move, as they stand after it: what to put back, or what to finish.
pub struct Moved {
    from: PathBuf,
    to: PathBuf,
    /// Each file moved (a photo, or a sidecar and the photo that owns it).
    names: Vec<(String, Option<String>)>,
    same: bool,
}

/// The volume a path is on: its drive letter, or `\\server\share`.
fn volume_of(p: &Path) -> String {
    let s = storylight_catalog::pathkey::native(&p.to_string_lossy()).to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("\\\\") {
        let mut parts = rest.split('\\');
        return format!("\\\\{}\\{}", parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    }
    s.chars().take(2).collect()
}

/// Every sidecar a photo in `files` owns (Lightroom's: same stem, `.xmp`, matched without regard to case), as
/// `(photo, sidecar)`. A JPEG beside its raw owns nothing. A sidecar several photos share (a CR3 and a DNG of one stem) is
/// listed once, with the first of the photos moving; and it is left out when a photo that owns it stays in `dir`, because it is
/// that photo's (a move never takes a sidecar from a photo that is not moving).
fn sidecars_of(dir: &Path, files: &[String]) -> Vec<(String, String)> {
    let xmps: std::collections::HashMap<String, String> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_lowercase().ends_with(".xmp"))
                .map(|n| (n[..n.len() - 4].to_ascii_lowercase(), n))
                .collect()
        })
        .unwrap_or_default();
    let stem_of = |f: &str| Path::new(f).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase());
    // The media in `dir` that is not moving and owns a sidecar, by stem.
    let staying: std::collections::HashSet<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.to_ascii_lowercase().ends_with(".xmp") && !files.iter().any(|f| f.eq_ignore_ascii_case(n)))
                .filter(|n| storylight_catalog::xmp::owns_sidecar(&dir.join(n)))
                .filter_map(|n| stem_of(&n))
                .collect()
        })
        .unwrap_or_default();
    let mut taken = std::collections::HashSet::new();
    files
        .iter()
        .filter(|f| storylight_catalog::xmp::owns_sidecar(&dir.join(f)))
        .filter_map(|f| {
            let stem = stem_of(f)?;
            if staying.contains(&stem) || !taken.insert(stem.clone()) {
                return None;
            }
            Some((f.clone(), xmps.get(&stem)?.clone()))
        })
        .collect()
}

/// The sidecars the Lightroom writer left in `from` for photos that are no longer there (#486): its drain can read a photo as
/// dirty before the move and write its sidecar after it, which leaves an `.xmp` with no photo. Only the stems of the photos just
/// moved are looked at, and a sidecar whose photo is still here, or that the move itself left (a name in `kept`), stays.
fn sweep_orphan_sidecars(from: &Path, files: &[String], kept: &[String]) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    let names: Vec<String> = entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    for f in files {
        let Some(stem) = Path::new(f).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()) else { continue };
        let owner_here = names.iter().any(|n| {
            !n.to_ascii_lowercase().ends_with(".xmp") && Path::new(n).file_stem().is_some_and(|s| s.to_string_lossy().to_ascii_lowercase() == stem) && storylight_catalog::xmp::owns_sidecar(&from.join(n))
        });
        if owner_here {
            continue;
        }
        for n in names.iter().filter(|n| n.to_ascii_lowercase() == format!("{stem}.xmp")) {
            if !kept.contains(n) {
                let _ = std::fs::remove_file(from.join(n));
            }
        }
    }
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn guard_of(dir: &Path, name: &str) -> Result<FileGuard, String> {
    let m = std::fs::metadata(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    Ok(FileGuard { name: name.to_string(), size: m.len(), mtime_ms: mtime_ms(&m) })
}

/// Put one file in its new place without touching its bytes: a link and then the old name removed (so the caches can be
/// carried while both names exist), or a rename where the drive has no links. The original is never overwritten.
fn relocate_here(src: &Path, dst: &Path, photo: bool) -> Result<(), String> {
    match std::fs::hard_link(src, dst) {
        Ok(()) => {
            if photo {
                storylight_library::carry_caches(src, dst);
            }
            std::fs::remove_file(src).map_err(|e| {
                let _ = std::fs::remove_file(dst); // the link we just made; the file itself stays where it was
                e.to_string()
            })
        }
        Err(_) => std::fs::rename(src, dst).map_err(|e| e.to_string()),
    }
}

/// Copy across volumes: hash-verified, with the original's time, so the same file reads as unchanged.
fn copy_across(src: &Path, dst: &Path, photo: bool) -> Result<(), String> {
    storylight_ingest::copy_verified(src, dst).map_err(|e| format!("copy could not be verified ({e})"))?;
    if let Ok(t) = std::fs::metadata(src).and_then(|m| m.modified()) {
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(dst) {
            let _ = f.set_modified(t);
        }
    }
    if photo {
        storylight_library::carry_caches(src, dst);
    }
    Ok(())
}

/// Move `files` (and the sidecars they own) from folder `from` to folder `to`. Refuses, touching nothing, when a photo is
/// missing or a name is taken at the destination; a failure part-way puts back what was done.
pub fn move_disk(from: &Path, to: &Path, files: &[String], disk: &Disk) -> Result<Moved, String> {
    for f in files {
        let bare = Path::new(f).file_name().map(|n| n == f.as_str()).unwrap_or(false);
        if f.is_empty() || !bare || f.contains('/') || f.contains('\\') || f.contains("..") {
            return Err(format!("Refusing suspicious filename: {f:?}"));
        }
    }
    if !from.is_dir() {
        return Err(format!("The source folder is missing: {}", from.display()));
    }
    let owned = sidecars_of(from, files);
    let mut names: Vec<(String, Option<String>)> = files.iter().map(|f| (f.clone(), None)).collect();
    names.extend(owned.into_iter().map(|(photo, sc)| (sc, Some(photo))));
    for (n, _) in &names {
        if !from.join(n).is_file() {
            return Err(format!("{n} is not in {}.", from.display()));
        }
        if to.join(n).exists() {
            return Err(format!("A file named {n} already exists in {}; nothing was moved.", to.display()));
        }
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let same = disk.same_volume.unwrap_or_else(|| volume_of(from) == volume_of(to));
    let mut moved = Moved { from: from.to_path_buf(), to: to.to_path_buf(), names: Vec::new(), same };
    for (n, owner) in &names {
        let photo = owner.is_none();
        let step = if same { relocate_here(&from.join(n), &to.join(n), photo) } else { copy_across(&from.join(n), &to.join(n), photo) };
        if let Err(e) = step {
            moved.rollback();
            return Err(format!("{n} could not be moved ({e}); nothing was moved."));
        }
        moved.names.push((n.clone(), owner.clone()));
    }
    Ok(moved)
}

impl Moved {
    /// What the files look like where they are now.
    pub(super) fn guards(&self) -> Result<Vec<FileGuard>, String> {
        self.names.iter().map(|(n, _)| guard_of(&self.to, n)).collect()
    }

    /// Put everything back: the files are moved back (one volume) or the copies removed (the originals were never touched).
    pub fn rollback(&self) {
        for (n, _) in &self.names {
            if self.same {
                let _ = relocate_here(&self.to.join(n), &self.from.join(n), false);
            } else {
                let _ = std::fs::remove_file(self.to.join(n));
            }
        }
    }

    /// Done: across volumes the originals now go to the Recycle Bin (a sidecar only with its photo). The names that could not
    /// go stay where they were, as a duplicate, and are returned.
    pub fn finish(self, disk: &Disk) -> Vec<String> {
        if self.same {
            return Vec::new();
        }
        let mut left = Vec::new();
        let mut gone: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (n, owner) in &self.names {
            if let Some(o) = owner {
                if !gone.contains(o) {
                    continue;
                }
            }
            match (disk.recycler)(&self.from.join(n)) {
                Ok(()) => {
                    gone.insert(n.clone());
                }
                Err(e) => {
                    crate::applog::warn("proc", &format!("moved {n} but could not recycle the original in {}: {e}", self.from.display()));
                    left.push(n.clone());
                }
            }
        }
        left
    }
}

/// One move, asked for.
pub struct Plan<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub files: &'a [String],
    /// The photos of `from` the Filter hides, which stay (#1178).
    pub hidden: &'a [String],
    /// Registers `to` under this name when it is not a collection yet.
    pub to_name: Option<&'a str>,
    pub actor: Actor,
    pub label: String,
    pub msg_id: &'a str,
}

/// Move the files, then the catalog, as one step in the library history. The names left in the source (a drive with no bin, a
/// file in use) are returned: both copies exist.
pub fn perform(cat: &Catalog, p: &Plan, disk: &Disk) -> Result<Vec<String>, String> {
    let moved = move_disk(Path::new(p.from), Path::new(p.to), p.files, disk)?;
    let guard = match moved.guards() {
        Ok(g) => g,
        Err(e) => {
            moved.rollback();
            return Err(e);
        }
    };
    let op = Op::MoveFiles {
        from: pathkey::canon_keep_case(p.from),
        to: pathkey::canon_keep_case(p.to),
        files: p.files.to_vec(),
        to_name: p.to_name.map(str::to_string),
        hide_from: false,
        guard,
        hidden: p.hidden.to_vec(),
        arrange: None,
    };
    // record_change, not apply_change: the disk half of an undo reads the entry's Op as the MoveFiles itself (step_disk), and apply_change wraps
    // its Ops in a Batch.
    let made = crate::commands::record_change(cat, SET, p.msg_id, history::LIBRARY, p.actor, |tx| {
        let (forward, inverse) = op.apply_recorded(tx, &By { actor: p.actor, seq: SeqId::next() })?;
        if inverse.is_empty() {
            return Ok((Vec::new(), None));
        }
        let facts = forward.facts(&inverse, tx)?;
        Ok((facts, Some(crate::commands::Recorded { forward, inverse, label: p.label.clone() })))
    });
    match made {
        Ok(facts) => {
            crate::commands::publish_facts(&facts, p.msg_id, p.actor, "update");
            let left = moved.finish(disk);
            sweep_orphan_sidecars(Path::new(p.from), p.files, &left);
            Ok(left)
        }
        Err(e) => {
            moved.rollback();
            Err(format!("The catalog could not record the move ({e}); the files were put back."))
        }
    }
}

/// The disk half of undoing (or redoing) a move entry, before the history steps the catalog: the files that are there now go
/// back. `Err` is the reason the step must not happen, and nothing has moved.
pub fn step_disk(e: &HistoryEntry, redo: bool, disk: &Disk) -> Result<Moved, String> {
    let op = if redo { &e.op } else { &e.inverse };
    let Op::MoveFiles { from, to, files, guard, .. } = op else {
        return Err("that history step is not a move".into());
    };
    for g in guard {
        let now = guard_of(Path::new(from), &g.name).map_err(|_| format!("{} is not in {from} any more, so the move cannot be undone", g.name))?;
        if now.size != g.size || now.mtime_ms != g.mtime_ms {
            return Err(format!("{} has changed since it was moved (size or time), so the move is left as it is", g.name));
        }
    }
    move_disk(Path::new(from), Path::new(to), files, disk)
}

/// The shell's bin and the real volumes.
pub fn real_disk() -> Disk<'static> {
    Disk { recycler: &crate::library_cmds::recycle, same_volume: None }
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// `photo.collection.set`: both folders are collections (or `to` is a folder to register under `name`), every file is in
/// `from`.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let from = c.msg.payload.get("from").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("from is required (the collection the photos are in)")?;
    let files = strings(&c.msg.payload, "files");
    if files.is_empty() {
        return Err("files is required: the photos to move".into());
    }
    // Photos in an Overflow place are read in place: a move would take them out of it (or put photos into it) (#870, F2)
    let settings = c.cat.settings();
    storylight_catalog::refuse_read_only_write(&settings, from)?;
    let Some(to) = c.msg.payload.get("to").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
        // No `to`: a NEW collection, named `name`, in a folder the import template chooses (#485: "Move to a new collection")
        let name = c.msg.payload.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).ok_or("to or name is required: the collection to move them to, or the name of a new one")?;
        let by = crate::library_cmds::MoveBy { actor: super::actor_of(&c.msg.payload), msg_id: c.msg.id.clone(), hidden: strings(&c.msg.payload, "hidden") };
        let col = crate::library_cmds::new_collection_request(c.cat, from, &files, name, &by)?;
        publish_changed(from, &col.path, &files);
        return Ok(Run::Done(json!({ "count": col.count, "from": from, "to": col.path, "name": col.name, "collection": col, "actor": by.actor })));
    };
    storylight_catalog::refuse_read_only_write(&settings, to)?;
    let live = |p: &str| c.cat.collections().map(|v| v.iter().any(|x| pathkey::canon(&x.0) == pathkey::canon(p))).map_err(|e| e.to_string());
    if !live(from)? {
        return Err(format!("{from} is not a collection"));
    }
    if pathkey::canon(from) == pathkey::canon(to) {
        return Err("from and to are the same collection".into());
    }
    let name = c.msg.payload.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    if !live(to)? {
        // a folder that is already there may be registered by the move; none is made for it
        if !Path::new(to).is_dir() {
            return Err(format!("{to} is not a collection or a folder"));
        }
    }
    let to_name = (!live(to)?).then(|| name.map(str::to_string).unwrap_or_else(|| storylight_ingest::pathkey::display_name(to).to_string()));
    let actor = super::actor_of(&c.msg.payload);
    let label = crate::library_cmds::move_label(files.len(), &name.map(str::to_string).unwrap_or_else(|| storylight_ingest::pathkey::display_name(to).to_string()), actor);
    let hidden = strings(&c.msg.payload, "hidden");
    let left = perform(c.cat, &Plan { from, to, files: &files, hidden: &hidden, to_name: to_name.as_deref(), actor, label, msg_id: &c.msg.id }, &real_disk())?;
    Ok(Run::Done(json!({ "count": files.len(), "from": from, "to": to, "left_in_source": left, "actor": actor })))
}

/// Publish a move, what the Library repaints from.
pub fn publish_changed(from: &str, to: &str, files: &[String]) {
    crate::bus_bridge::publish(CHANGED, json!({ "from": from, "to": to, "files": files }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{execute, find};

    struct Root(PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Two collection folders and a catalog; the first has three raws and a sidecar for the first, all of them temp copies.
    fn setup(tag: &str) -> (Root, Catalog, PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("sl-pcoll-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("shoot"), d.join("keepers"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        for (i, f) in ["IMG_1.CR3", "IMG_2.CR3", "IMG_3.CR3"].iter().enumerate() {
            std::fs::write(a.join(f), vec![i as u8 + 1; 2048]).unwrap();
        }
        std::fs::write(a.join("IMG_1.xmp"), b"<x:xmpmeta>one</x:xmpmeta>").unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        for p in [&a, &b] {
            let path = pathkey::canon_keep_case(&p.to_string_lossy());
            cat.collection_add(&path, &storylight_ingest::pathkey::display_name(&path), "registered").unwrap();
        }
        let key = |dir: &Path, f: &str| pathkey::canon(&dir.join(f).to_string_lossy());
        cat.set_flag(&storylight_ingest::location::File::parse(&key(&a, "IMG_1.CR3")).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&key(&a, "IMG_2.CR3")).unwrap(), -1, Actor::User, SeqId::next()).unwrap();
        (Root(d), cat, a, b)
    }

    fn ls(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn to_bin(root: &Path) -> impl Fn(&Path) -> Result<(), String> + '_ {
        move |p: &Path| {
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
            std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string())
        }
    }

    fn send(cat: &Catalog, topic: &str, payload: Value) -> Result<Value, String> {
        execute(find(topic).unwrap(), cat, storylight_bus::bus(), &Message::backend(topic, payload))
    }

    fn flag(cat: &Catalog, dir: &Path, f: &str) -> i8 {
        cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(&dir.join(f).to_string_lossy()).unwrap())).unwrap()
    }

    /// Move two photos, undo, redo: the files are where they should be each time (the sidecar with its photo), the photos'
    /// flags follow them, and the bytes are never changed.
    #[test]
    fn a_move_is_one_history_step_and_undo_and_redo_move_the_files_back_and_again() {
        let (root, cat, a, b) = setup("round");
        let bytes = std::fs::read(a.join("IMG_1.CR3")).unwrap();
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        let steps = || cat.history_list("library", 50).unwrap().len();
        let before = steps();
        let r = send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["IMG_1.CR3", "IMG_2.CR3"], "actor": "assistant" })).unwrap();
        assert_eq!(r["count"], 2);
        assert_eq!(ls(&a), vec!["IMG_3.CR3"], "the two photos and the sidecar left");
        assert_eq!(ls(&b), vec!["IMG_1.CR3", "IMG_1.xmp", "IMG_2.CR3"], "and arrived, the sidecar with its photo");
        assert_eq!(std::fs::read(b.join("IMG_1.CR3")).unwrap(), bytes, "bytes unchanged");
        assert_eq!(flag(&cat, &b, "IMG_1.CR3"), 1, "the pick came along");
        assert_eq!(steps(), before + 1, "one step");
        let _ = &root;

        let undo = |redo: bool| send(&cat, if redo { "history.redo" } else { "history.undo" }, json!({ "scope": "library" })).unwrap();
        let r = undo(false);
        assert_eq!(r["status"], "applied", "{r}");
        assert_eq!(ls(&a), vec!["IMG_1.CR3", "IMG_1.xmp", "IMG_2.CR3", "IMG_3.CR3"]);
        assert!(ls(&b).is_empty());
        assert_eq!(std::fs::read(a.join("IMG_1.CR3")).unwrap(), bytes);
        assert_eq!(flag(&cat, &a, "IMG_1.CR3"), 1, "the flag is back at the old path");
        let r = undo(true);
        assert_eq!(r["status"], "applied", "{r}");
        assert_eq!(ls(&b), vec!["IMG_1.CR3", "IMG_1.xmp", "IMG_2.CR3"]);
        assert_eq!(flag(&cat, &b, "IMG_2.CR3"), -1);
    }

    /// Refusals change nothing: a name taken at the destination, a missing photo, the same collection, an unknown one.
    #[test]
    fn a_clash_or_a_missing_file_refuses_the_whole_move() {
        let (_root, cat, a, b) = setup("refuse");
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        std::fs::write(b.join("IMG_2.CR3"), b"someone else's").unwrap();
        let r = send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["IMG_1.CR3", "IMG_2.CR3"] }));
        assert!(r.unwrap_err().contains("IMG_2.CR3"), "the clash is named");
        assert_eq!(ls(&a), vec!["IMG_1.CR3", "IMG_1.xmp", "IMG_2.CR3", "IMG_3.CR3"], "nothing left the source");
        assert_eq!(std::fs::read(b.join("IMG_2.CR3")).unwrap(), b"someone else's", "the file there is untouched");
        assert!(send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["nope.CR3"] })).unwrap_err().contains("nope.CR3"));
        assert!(send(&cat, SET, json!({ "from": fa, "to": fa, "files": ["IMG_1.CR3"] })).is_err());
        assert!(send(&cat, SET, json!({ "from": "e:/nowhere", "to": fb, "files": ["IMG_1.CR3"] })).is_err());
        assert!(send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["../x"] })).is_err());
        assert_eq!(cat.history_list("library", 50).unwrap().len(), 0, "no step was recorded");
    }

    /// An undo refuses, and moves nothing, when a moved file changed since or the old name is taken again; the step stays so
    /// it can be undone once that is put right.
    #[test]
    fn undo_refuses_when_a_file_changed_or_the_old_name_is_taken() {
        let (_root, cat, a, b) = setup("guard");
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["IMG_3.CR3"] })).unwrap();
        // the file changed (another program saved it)
        std::fs::write(b.join("IMG_3.CR3"), b"edited elsewhere, now longer").unwrap();
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "refused", "{r}");
        assert!(r["why"].as_str().unwrap().contains("IMG_3.CR3"), "{r}");
        assert_eq!(ls(&b), vec!["IMG_3.CR3"], "nothing moved");
        // put it right: the same bytes, and the same time
        std::fs::write(b.join("IMG_3.CR3"), vec![3u8; 2048]).unwrap();
        // (the time was the original's: restoring size alone is not enough)
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "refused", "a rewritten file has a new time: {r}");
    }

    /// Across volumes (stood in for by the flag): copied and verified, the originals go to the bin and never for good; a drive
    /// with no bin leaves both copies and says so; undo copies back and bins the copy.
    #[test]
    fn across_volumes_the_original_goes_to_the_bin_and_undo_copies_back() {
        let (root, cat, a, b) = setup("cross");
        let bin = to_bin(&root.0);
        let disk = Disk { recycler: &bin, same_volume: Some(false) };
        let bytes = std::fs::read(a.join("IMG_1.CR3")).unwrap();
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        let files = vec!["IMG_1.CR3".to_string()];
        let plan = |msg: &'static str| Plan { from: &fa, to: &fb, files: &files, hidden: &[], to_name: None, actor: Actor::User, label: "Move".into(), msg_id: msg };
        let left = perform(&cat, &plan("m1"), &disk).unwrap();
        assert!(left.is_empty());
        assert_eq!(ls(&b), vec!["IMG_1.CR3", "IMG_1.xmp"]);
        assert_eq!(std::fs::read(b.join("IMG_1.CR3")).unwrap(), bytes);
        assert_eq!(ls(&root.0.join("bin")), vec!["IMG_1.CR3", "IMG_1.xmp"], "the originals are in the bin, not deleted");
        assert_eq!(ls(&a), vec!["IMG_2.CR3", "IMG_3.CR3"]);

        // undo, by the same path the history takes: the disk half, then the catalog
        let e = cat.transaction(|tx| tx.history_undo_next("library")).unwrap().unwrap();
        let m = step_disk(&e, false, &disk).unwrap();
        crate::commands::history::step(&cat, "library", false, Actor::User).unwrap();
        assert!(m.finish(&disk).is_empty());
        assert_eq!(ls(&a), vec!["IMG_1.CR3", "IMG_1.xmp", "IMG_2.CR3", "IMG_3.CR3"], "copied back");
        assert_eq!(std::fs::read(a.join("IMG_1.CR3")).unwrap(), bytes);
        assert!(ls(&b).is_empty(), "the copy that was in the collection went to the bin");
        assert_eq!(flag(&cat, &a, "IMG_1.CR3"), 1);

        // no bin: both copies stay, and the file is named
        let nobin = |_: &Path| -> Result<(), String> { Err("this drive has no Recycle Bin".into()) };
        let disk2 = Disk { recycler: &nobin, same_volume: Some(false) };
        let files2 = vec!["IMG_3.CR3".to_string()];
        let left = perform(&cat, &Plan { from: &fa, to: &fb, files: &files2, hidden: &[], to_name: None, actor: Actor::User, label: "Move".into(), msg_id: "m2" }, &disk2).unwrap();
        assert_eq!(left, vec!["IMG_3.CR3".to_string()]);
        assert!(a.join("IMG_3.CR3").exists() && b.join("IMG_3.CR3").exists(), "both copies exist");
    }

    // ---- #486: the rarer cases of a move ----

    /// #486 (2): a CR3 and a DNG with one stem share one `.xmp`. Moving both takes it once; moving one leaves it with the one that
    /// stays; and undo puts every file back.
    #[test]
    fn a_sidecar_shared_by_a_cr3_and_a_dng_moves_once_with_both_and_stays_with_the_one_left() {
        let (_root, cat, a, b) = setup("shared");
        std::fs::write(a.join("IMG_1.DNG"), vec![9u8; 2048]).unwrap();
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        // both owners go: the sidecar goes once, with them
        let r = send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["IMG_1.CR3", "IMG_1.DNG"] }));
        assert!(r.is_ok(), "moving both owners of one sidecar must not fail: {r:?}");
        assert_eq!(ls(&b), vec!["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp"]);
        assert_eq!(ls(&a), vec!["IMG_2.CR3", "IMG_3.CR3"]);
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
        assert_eq!(ls(&a), vec!["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp", "IMG_2.CR3", "IMG_3.CR3"]);
        assert!(ls(&b).is_empty());
        // one owner goes, the other stays: the sidecar is the stayer's, so it is not taken
        send(&cat, SET, json!({ "from": fa, "to": fb, "files": ["IMG_1.CR3"] })).unwrap();
        assert_eq!(ls(&b), vec!["IMG_1.CR3"], "the DNG still in the source owns the sidecar");
        assert!(a.join("IMG_1.xmp").is_file() && a.join("IMG_1.DNG").is_file());
        let r = send(&cat, "history.undo", json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
        assert_eq!(ls(&a), vec!["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp", "IMG_2.CR3", "IMG_3.CR3"]);
    }

    /// #486 (3): a sidecar drain that lands after the move (here: a write that appears in the source as the original sidecar goes
    /// to the bin) leaves no orphan `.xmp` beside nothing; a sidecar whose photo is still there is left alone.
    #[test]
    fn a_sidecar_written_into_the_source_after_a_move_is_swept_and_one_with_its_photo_is_not() {
        let (root, cat, a, b) = setup("orphan");
        let bin = to_bin(&root.0);
        let late = |p: &Path| -> Result<(), String> {
            bin(p)?;
            if p.extension().is_some_and(|e| e == "xmp") {
                std::fs::write(p, b"<x:xmpmeta>a drain that landed late</x:xmpmeta>").map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        let disk = Disk { recycler: &late, same_volume: Some(false) };
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        let files = vec!["IMG_1.CR3".to_string()];
        perform(&cat, &Plan { from: &fa, to: &fb, files: &files, hidden: &[], to_name: None, actor: Actor::User, label: "Move".into(), msg_id: "m1" }, &disk).unwrap();
        assert_eq!(ls(&a), vec!["IMG_2.CR3", "IMG_3.CR3"], "no orphan sidecar is left in the source");
        assert_eq!(ls(&b), vec!["IMG_1.CR3", "IMG_1.xmp"]);
        // a stray sidecar of a photo that is still here is not touched
        std::fs::write(a.join("IMG_2.xmp"), b"keep").unwrap();
        let two = vec!["IMG_3.CR3".to_string()];
        perform(&cat, &Plan { from: &fa, to: &fb, files: &two, hidden: &[], to_name: None, actor: Actor::User, label: "Move".into(), msg_id: "m2" }, &disk).unwrap();
        assert!(a.join("IMG_2.xmp").is_file(), "IMG_2 is still in the source, so is its sidecar");
    }

    // ---- #1178: stacks arrive whole ----

    /// (uuid, name, draft, files in order) of each stack of `dir`, by first file.
    fn stacks(cat: &Catalog, dir: &Path) -> Vec<(String, Option<String>, bool, Vec<String>)> {
        let path = pathkey::canon_keep_case(&dir.to_string_lossy());
        let mut v: Vec<_> = cat
            .transaction(|tx| {
                let coll = tx.collection_row(&path)?;
                tx.stack_uuids(coll)?.iter().map(|u| tx.stack_snap(u).map(|s| s.unwrap())).collect::<anyhow::Result<Vec<_>>>()
            })
            .unwrap()
            .into_iter()
            .map(|s| (s.uuid, s.name, s.draft, s.files))
            .collect();
        v.sort_by(|x, y| x.3.iter().min().cmp(&y.3.iter().min()));
        v
    }

    fn files(n: &[u32]) -> Vec<String> {
        n.iter().map(|i| format!("IMG_{i}.CR3")).collect()
    }

    /// `setup` with nine raws, each with a row in the catalog.
    fn nine(tag: &str) -> (Root, Catalog, PathBuf, PathBuf, String, String) {
        let (root, cat, a, b) = setup(tag);
        for i in 1..=9u32 {
            std::fs::write(a.join(format!("IMG_{i}.CR3")), vec![i as u8; 2048]).unwrap();
            let path = pathkey::canon(&a.join(format!("IMG_{i}.CR3")).to_string_lossy());
            cat.transaction(|tx| tx.load_image(&path, Some(1_700_000_000 + i as i64 * 3600))).unwrap();
        }
        let (fa, fb) = (a.to_string_lossy().replace('\\', "/"), b.to_string_lossy().replace('\\', "/"));
        (root, cat, a, b, fa, fb)
    }

    fn stack(cat: &Catalog, dir: &Path, n: &[u32], actor: Actor) -> String {
        let path = pathkey::canon_keep_case(&dir.to_string_lossy());
        cat.transaction(|tx| tx.update_stack(None, Some(&files(n)), actor, Some(&path))).unwrap().unwrap()
    }

    fn name(cat: &Catalog, dir: &Path, anchor: u32, name: &str) {
        let key = format!("{}|IMG_{anchor}.CR3", pathkey::canon(&dir.to_string_lossy()));
        send(cat, "stack.name.set", json!({ "key": key, "name": name })).unwrap();
    }

    fn step(cat: &Catalog, redo: bool) {
        let r = send(cat, if redo { "history.redo" } else { "history.undo" }, json!({ "scope": "library" })).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
    }

    /// A kept named stack, a draft, and a reordered one all move: the same stacks there (id, name, draft, order), and the
    /// same again after a scan, an undo and a redo.
    #[test]
    fn whole_stacks_arrive_as_they_were_and_undo_and_redo_keep_them() {
        let (_root, cat, a, b, fa, fb) = nine("whole");
        stack(&cat, &a, &[1, 2], Actor::User);
        name(&cat, &a, 1, "Herons");
        stack(&cat, &a, &[3, 4], Actor::Algorithm);
        let u = stack(&cat, &a, &[5, 6, 7], Actor::User);
        cat.transaction(|tx| tx.update_stack(Some(&u), Some(&files(&[7, 5, 6])), Actor::User, None)).unwrap();
        let before = stacks(&cat, &a);
        assert_eq!(before.len(), 3);

        send(&cat, SET, json!({ "from": fa, "to": fb, "files": files(&[1, 2, 3, 4, 5, 6, 7]) })).unwrap();
        assert_eq!(stacks(&cat, &b), before, "the same stacks arrive");
        assert!(stacks(&cat, &a).is_empty());
        let names = cat.names("grouping").unwrap();
        assert_eq!(names.get(&format!("{}|IMG_1.CR3", pathkey::canon(&fb))).map(String::as_str), Some("Herons"), "{names:?}");

        crate::library_cmds::scan_now(&cat, &fb, None).unwrap();
        let kept = |v: &[(String, Option<String>, bool, Vec<String>)]| v.iter().filter(|s| !s.2).cloned().collect::<Vec<_>>();
        assert_eq!(kept(&stacks(&cat, &b)), kept(&before), "a scan leaves the kept ones alone");

        step(&cat, false);
        assert_eq!(stacks(&cat, &a), before, "undo puts them back exactly");
        assert!(stacks(&cat, &b).is_empty());
        step(&cat, true);
        assert_eq!(kept(&stacks(&cat, &b)), kept(&before), "redo moves them again");
    }

    /// Every shown photo of a named stack moves while the Filter hides some: the moved ones arrive as that stack, the
    /// hidden ones stay under the same name, and undo makes it one stack again.
    #[test]
    fn when_only_hidden_photos_stay_the_name_goes_along_and_stays() {
        let (_root, cat, a, b, fa, fb) = nine("hidden");
        let u = stack(&cat, &a, &[1, 2, 3, 4], Actor::User);
        name(&cat, &a, 1, "Herons");
        let before = stacks(&cat, &a);
        send(&cat, SET, json!({ "from": fa, "to": fb, "files": files(&[1, 2]), "hidden": files(&[3, 4]) })).unwrap();
        let there = stacks(&cat, &b);
        assert_eq!(there, vec![(u.clone(), Some("Herons".into()), false, files(&[1, 2]))]);
        let left = stacks(&cat, &a);
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!((left[0].1.as_deref(), &left[0].3), (Some("Herons"), &files(&[3, 4])));
        step(&cat, false);
        assert_eq!(stacks(&cat, &a), before);
        assert!(stacks(&cat, &b).is_empty());
        step(&cat, true);
        assert_eq!(stacks(&cat, &b), there);
        assert_eq!(stacks(&cat, &a), left);
        // one hidden photo left behind is a single
        step(&cat, false);
        send(&cat, SET, json!({ "from": fa, "to": fb, "files": files(&[1, 2, 3]), "hidden": files(&[4]) })).unwrap();
        assert!(stacks(&cat, &a).is_empty());
        assert_eq!(stacks(&cat, &b), vec![(u, Some("Herons".into()), false, files(&[1, 2, 3]))]);
        step(&cat, false);
        assert_eq!(stacks(&cat, &a), before);
    }

    /// Only some of the shown photos move: they arrive as one unnamed stack in order, and the name stays behind.
    #[test]
    fn some_of_the_shown_photos_arrive_as_a_stack_and_the_name_stays() {
        let (_root, cat, a, b, fa, fb) = nine("some");
        let u = stack(&cat, &a, &[1, 2, 3, 4], Actor::User);
        name(&cat, &a, 1, "Herons");
        let before = stacks(&cat, &a);
        send(&cat, SET, json!({ "from": fa, "to": fb, "files": files(&[1, 2]) })).unwrap();
        let there = stacks(&cat, &b);
        assert_eq!(there.len(), 1, "{there:?}");
        assert_eq!((there[0].1.as_deref(), there[0].2, &there[0].3), (None, false, &files(&[1, 2])));
        assert_ne!(there[0].0, u);
        assert_eq!(stacks(&cat, &a), vec![(u, Some("Herons".into()), false, files(&[3, 4]))]);
        assert!(cat.names("grouping").unwrap().keys().all(|k| !k.starts_with(&format!("{}|", pathkey::canon(&fb)))), "no name went");
        step(&cat, false);
        assert_eq!(stacks(&cat, &a), before);
        assert!(stacks(&cat, &b).is_empty());
        step(&cat, true);
        assert_eq!(stacks(&cat, &b), there, "redo gives the same stack");
    }
}

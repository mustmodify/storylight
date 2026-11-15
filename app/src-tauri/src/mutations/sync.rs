//! `library.sync.run` — Synchronize (#686): bring the catalog up to every folder of photos under each listed folder (#898).
//!
//! Each writable folder of Settings > Organize > Folders (the one imports go into, then the others) is read with its own rules: the folders it
//! excludes are not entered, the year folders the import folder also has are not read again from another folder, and what is found under a
//! Sensitive folder is born Sensitive. A folder whose drive is not there is skipped and reported offline: nothing is added, nothing marked missing.
//! A Read-only folder is read too (Read-only only stops writes INTO it; Synchronize writes the catalog and nothing beside the files: no sidecar,
//! no marker). The task's report has one line per folder.
//!
//! No payload. The reply is `{ "task": <id> }` at once; the walk runs as a task (a chore on plain disk I/O, cancellable with
//! `task.cancel`), progress is "folder N of M", and `task/done` carries the report as its detail: "41 new folders, 12,804 new
//! photos", plus "3 folders not found" / "12 photos not found" when the disk lacks some, or "Nothing new". The catalog does
//! the work ([`storylight_catalog::Catalog::sync_library`]): rows are added, never changed, and nothing is deleted.
//!
//! One at a time: a second request while one runs is refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use storylight_catalog::{Catalog, SyncReport};
use storylight_ingest::{OverflowRoot, Settings};
use storylight_pipeline::CancelFlag;

use crate::commands::{Ctx, Run};
use crate::tasks;

/// A Synchronize is running.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The catalog the job needs after the request has been answered, handed over once at startup by `commands::init_on`.
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

pub fn enabled(ctx: &Ctx) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("Synchronize is already running".into());
    }
    if sync_targets(&ctx.cat.settings()).is_empty() {
        return Err("Add a folder in Settings first".into());
    }
    Ok(())
}

/// One listed folder as Synchronize reads it: its path, its name, and its rules.
pub struct Target {
    pub name: String,
    pub path: String,
    pub rules: storylight_catalog::WalkRules,
}

/// The folders Synchronize reads, in the list's order of importance: the one imports go into, then the other listed folders, Read-only ones last.
pub fn sync_targets(s: &Settings) -> Vec<Target> {
    let mut v = Vec::new();
    let root = s.library_root.trim();
    if !root.is_empty() {
        v.push(Target { name: storylight_ingest::pathkey::display_name(root), path: root.to_string(), rules: storylight_catalog::library_walk_rules(s) });
    }
    for o in s.library_more.iter().chain(s.overflow.iter()).filter(|o| !o.path.trim().is_empty()) {
        v.push(Target { name: name_of(o), path: o.path.trim().to_string(), rules: storylight_catalog::walk_rules_for(s, o) });
    }
    v
}

fn name_of(o: &OverflowRoot) -> String {
    if o.name.trim().is_empty() { storylight_ingest::pathkey::display_name(o.path.trim()) } else { o.name.trim().to_string() }
}

/// What Synchronize found in one folder: `None` when the folder is not there.
#[derive(Debug)]
pub struct FolderReport {
    pub name: String,
    pub path: String,
    pub report: Option<SyncReport>,
}

/// Synchronize every target in turn. `progress(done, total)` is for the folder being read. Stops at the cancel; what was done stays.
pub fn sync_folders(cat: &Catalog, settings: &Settings, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Vec<FolderReport>, String> {
    let mut out = Vec::new();
    for t in sync_targets(settings) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !std::path::Path::new(&t.path).is_dir() {
            out.push(FolderReport { name: t.name, path: t.path, report: None });
            continue;
        }
        let r = cat.sync_library_with(&t.path, &t.rules, cancel, progress).map_err(|e| format!("{e:#}"))?;
        out.push(FolderReport { name: t.name, path: t.path, report: Some(r) });
    }
    Ok(out)
}

/// The task's text: one folder reads as it always did; several have a line each, an offline one named.
pub fn folders_text(r: &[FolderReport]) -> String {
    if let [one] = r {
        return match &one.report {
            Some(rep) => report_text(rep),
            None => format!("{} is offline ({} not found)", one.name, storylight_ingest::pathkey::display(&one.path)),
        };
    }
    r.iter()
        .map(|f| match &f.report {
            Some(rep) => format!("{}: {}", f.name, report_text(rep)),
            None => format!("{} is offline ({} not found)", f.name, storylight_ingest::pathkey::display(&f.path)),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn run(ctx: &Ctx) -> Result<Run, String> {
    enabled(ctx)?;
    let settings = ctx.cat.settings();
    let cat = CATALOG.get().cloned().ok_or("the catalog is not ready")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("Synchronize is already running".into());
    }
    let spec = tasks::Spec { kind: "sync", label: "Synchronize".into(), resource: tasks::Resource::Io, class: tasks::Class::Chore, total: 0, writes_disk: false, };
    let id = tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        let cancel = CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let flag = cancel.shared();
        let reports = sync_folders(&cat, &settings, &flag, &mut |done, total| {
            tasks::set_total(task, total);
            tasks::progress(task, done);
        })
        .map_err(anyhow::Error::msg)?;
        let text = folders_text(&reports);
        crate::applog::proc(&format!("synchronize: {text}"));
        if reports.iter().any(|f| f.report.as_ref().is_some_and(|r| r.cancelled)) || flag.load(Ordering::Relaxed) {
            return Err(storylight_pipeline::Cancelled.into());
        }
        Ok(text)
    });
    Ok(Run::Done(json!({ "task": id, "by": ctx.msg.id })))
}

/// Clears [`RUNNING`] when the job ends, however it ends.
struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 12804 as "12,804".
fn grouped(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// What the task says when it is done.
pub fn report_text(r: &SyncReport) -> String {
    let mut parts = Vec::new();
    if r.new_folders > 0 || r.new_photos > 0 {
        parts.push(format!("{}, {}", plural(r.new_folders, "new folder", "new folders"), plural(r.new_photos, "new photo", "new photos")));
    }
    if r.missing_folders > 0 {
        parts.push(format!("{} not found", plural(r.missing_folders, "folder", "folders")));
    }
    if r.missing_photos > 0 {
        parts.push(format!("{} not found", plural(r.missing_photos, "photo", "photos")));
    }
    if parts.is_empty() {
        "Nothing new".into()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(nf: u32, np: u32, mf: u32, mp: u32) -> SyncReport {
        SyncReport { new_folders: nf, new_photos: np, missing_folders: mf, missing_photos: mp, ..Default::default() }
    }

    #[test]
    fn the_report_reads_as_the_toast_says_it() {
        assert_eq!(report_text(&report(41, 12804, 0, 0)), "41 new folders, 12,804 new photos");
        assert_eq!(report_text(&report(1, 1, 0, 0)), "1 new folder, 1 new photo");
        assert_eq!(report_text(&report(0, 0, 0, 0)), "Nothing new");
        assert_eq!(report_text(&report(2, 9, 3, 12)), "2 new folders, 9 new photos; 3 folders not found; 12 photos not found");
        assert_eq!(report_text(&report(0, 0, 1, 0)), "1 folder not found");
        assert_eq!(report_text(&report(0, 1_234_567, 0, 0)), "0 new folders, 1,234,567 new photos");
    }

    fn put(dir: &std::path::Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), b"raw").unwrap();
    }

    fn last(p: &str) -> String {
        p.rsplit('/').next().unwrap().to_string()
    }

    /// #898: Synchronize reads every listed writable folder with that folder's own rules: the import folder's and the second folder's excludes are not
    /// entered, a year the import folder also has is not read again from the second, a Sensitive folder's collections are born Sensitive, a folder
    /// whose drive is not there is skipped (and marks nothing missing), and each folder has its own line in the report.
    #[test]
    fn synchronize_reads_every_listed_folder_with_its_own_rules_and_skips_an_offline_one() {
        let base = std::env::temp_dir().join(format!("sl-sync898-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (e, m, gone, ro) = (base.join("E").join("Photography"), base.join("M").join("media"), base.join("Z").join("old"), base.join("N").join("ro"));
        std::fs::create_dir_all(&e).unwrap();
        std::fs::create_dir_all(&m).unwrap();
        put(&e.join("2025").join("Wedding"), "a.cr3");
        put(&e.join("2026").join("Scratch"), "x.cr3"); // E's own exclude
        put(&e.join("Private").join("Trip"), "p.cr3"); // E's own Sensitive folder
        put(&m.join("2025"), "dup.cr3"); // E has 2025 too: not read again
        put(&m.join("1999").join("Trip"), "b.cr3");
        put(&m.join("1998"), "c.cr3");
        put(&m.join("Skip"), "s.cr3"); // M's exclude
        put(&m.join("Nudes Etc"), "n.cr3"); // M's Sensitive
        put(&ro.join("2025"), "r1.cr3"); // a Read-only folder: E has 2025 too, not read again
        put(&ro.join("2020"), "r2.cr3");
        put(&ro.join("Skip"), "r3.cr3"); // its exclude
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        // a collection that is already known is left as it is, even one the rules would now skip
        cat.collection_add(&pathkey_of(&e.join("2026").join("Scratch")), "Scratch", "registered").unwrap();
        let settings = Settings {
            library_root: s(&e),
            library_exclude: vec![s(&e.join("2026"))],
            library_sensitive: vec![s(&e.join("Private"))],
            library_more: vec![
                OverflowRoot { path: s(&m), name: "media".into(), exclude: vec![s(&m.join("Skip"))], sensitive: vec![s(&m.join("Nudes Etc"))], ..OverflowRoot::default() },
                OverflowRoot { path: s(&gone), name: "old".into(), ..OverflowRoot::default() },
            ],
            overflow: vec![OverflowRoot { path: s(&ro), name: "ro".into(), read_only: true, exclude: vec![s(&ro.join("Skip"))], ..OverflowRoot::default() }],
            ..Settings::default()
        };
        let none = AtomicBool::new(false);
        let before = listing(&ro);
        let r = sync_folders(&cat, &settings, &none, &mut |_, _| {}).unwrap();
        assert_eq!(r.iter().map(|f| (f.name.as_str(), f.report.is_some())).collect::<Vec<_>>(), [("Photography", true), ("media", true), ("old", false), ("ro", true)], "one report per folder, the Read-only one last; the missing drive is skipped");
        let colls = |sensitive: bool| {
            let mut v: Vec<String> = cat
                .collections_with_ids()
                .unwrap()
                .into_iter()
                .filter(|(_, p, _)| cat.collection_privacy(p).map(|x| x.sensitive).unwrap_or(false) == sensitive)
                .map(|(_, p, _)| last(&p))
                .collect();
            v.sort();
            v
        };
        assert_eq!(colls(false), ["1998", "2020", "Scratch", "Trip", "Wedding"].map(String::from), "no excluded folder, no duplicate year registered (Scratch was known before; the two Trips are one name here)");
        assert_eq!(colls(true), ["Nudes Etc", "Trip"].map(String::from), "the folders under a Sensitive folder are born Sensitive");
        let n = |name: &str| r.iter().find(|f| f.name == name).and_then(|f| f.report.clone()).unwrap();
        assert_eq!((n("Photography").new_folders, n("Photography").new_photos), (2, 2), "Wedding and Private/Trip: {:?}", n("Photography"));
        assert_eq!((n("media").new_folders, n("media").new_photos), (3, 3), "1999/Trip, 1998 and Nudes Etc: {:?}", n("media"));
        assert_eq!((n("ro").new_folders, n("ro").new_photos), (1, 1), "a Read-only folder is read: only 2020 (2025 is E's year, Skip is excluded): {:?}", n("ro"));
        assert_eq!(listing(&ro), before, "no file or folder in the Read-only folder was added, removed or touched (names; sizes and modified times of the files)");
        assert_eq!(cat.photo_summary_in(&pathkey_of(&ro.join("2020"))).map(|p| p.photos).unwrap_or(0), 1, "and its photo row is in the catalog");
        assert!(cat.collections_missing().unwrap().is_empty(), "an offline folder marks nothing missing");
        let text = folders_text(&r);
        assert!(text.starts_with("Photography: 2 new folders, 2 new photos; media: 3 new folders, 3 new photos; old is offline"), "{text}");
        // a second run adds nothing
        let again = sync_folders(&cat, &settings, &none, &mut |_, _| {}).unwrap();
        assert!(again[..2].iter().all(|f| f.report.as_ref().is_some_and(|x| x.new_folders == 0 && x.new_photos == 0)), "{again:?}");
        // a single folder reads as it always did
        let one = Settings { library_root: s(&e), library_exclude: settings.library_exclude.clone(), ..Settings::default() };
        let r1 = sync_folders(&cat, &one, &none, &mut |_, _| {}).unwrap();
        assert_eq!(folders_text(&r1), "Nothing new");
        assert!(sync_targets(&Settings::default()).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Every file and folder under `dir` with its size and modified time, sorted.
    fn listing(dir: &std::path::Path) -> Vec<(String, u64, Option<std::time::SystemTime>)> {
        fn walk(d: &std::path::Path, out: &mut Vec<(String, u64, Option<std::time::SystemTime>)>) {
            for e in std::fs::read_dir(d).unwrap().filter_map(|e| e.ok()) {
                let m = e.metadata().unwrap();
                // (a folder's own modified time is filled in late by Windows, so only files carry size and time)
                out.push((e.path().to_string_lossy().into_owned(), if m.is_dir() { 0 } else { m.len() }, if m.is_dir() { None } else { m.modified().ok() }));
                if m.is_dir() {
                    walk(&e.path(), out);
                }
            }
        }
        let mut v = Vec::new();
        walk(dir, &mut v);
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    fn pathkey_of(p: &std::path::Path) -> String {
        storylight_ingest::pathkey::canon_keep_case(&storylight_ingest::pathkey::from_path(p))
    }
}

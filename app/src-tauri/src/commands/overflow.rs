//! `library.overflow.run`: read the Overflow places into the catalog (#870 slice 2), the way Synchronize reads the library.
//!
//! No payload. The reply is `{ "task": <id> }` at once; the walk runs as a task at the lowest class (a chore on plain disk I/O, cancellable with
//! `task.cancel`), progress is the number of folders looked at, and `task/done` carries the report: "Overflow: 120 new collections (530 folders read)".
//! It reads FOLDER LISTINGS only: each folder that holds photos becomes a collection (its photos are read when it is opened, as for any collection),
//! no sidecar and no analysis pass over the drive. Each place is walked with its own rules ([`storylight_catalog::walk_rules_for`]: its excludes, the
//! year folders the library also has, and the Sensitive folders, whose collections are born Sensitive).
//!
//! It never starts by itself: not at launch, not when the settings are saved; only this request starts it (Settings' "Read Overflow now" is slice 4's
//! button, and `ingest.settings.set` only saves the list). A place whose drive is not there is skipped and reported as offline, never an error: nothing
//! is registered, nothing is marked missing. Run it again and it adds only what is new. One at a time: a second request while one runs is refused.

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use storylight_catalog::Catalog;
use storylight_ingest::Settings;
use storylight_pipeline::CancelFlag;

use crate::commands::{Ctx, Run};
use crate::tasks;

/// The request that starts the walk.
pub const READ: &str = "library.overflow.run";

/// An Overflow read is running.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The catalog the job needs after the request has been answered, handed over once at startup by `commands::init_on`.
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

/// What the walk of one place found.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PlaceReport {
    pub name: String,
    pub path: String,
    /// The folder is not there (an unplugged drive): nothing was registered.
    pub offline: bool,
    /// Folders looked at.
    pub folders: usize,
    /// Collections registered (canonical paths).
    pub added: Vec<String>,
}

/// What the walk of every place found.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub places: Vec<PlaceReport>,
    pub cancelled: bool,
}

/// Walk every Overflow place of `settings` into `cat`, asking `cancelled` before each folder and telling `progress` how many folders (over all the
/// places) have been looked at. What was registered when it stops stays. A place whose folder is not there is `offline` and nothing else.
pub fn read_places(cat: &Catalog, settings: &Settings, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(usize)) -> Result<Report, String> {
    read_places_of(cat, settings, None, cancelled, progress)
}

/// [`read_places`] for one listed folder (#896: each folder's own Read now) when `only` names it, in whatever spelling; every read-in-place folder when `None`.
pub fn read_places_of(cat: &Catalog, settings: &Settings, only: Option<&str>, cancelled: &dyn Fn() -> bool, progress: &dyn Fn(usize)) -> Result<Report, String> {
    let looked = Cell::new(0usize);
    let mut report = Report::default();
    let want = only.map(|p| storylight_ingest::pathkey::canon(p.trim()));
    // every listed folder but the one imports go into (Synchronize reads that one): the other writable ones and the Read-only ones (#896)
    for o in settings.library_more.iter().chain(settings.overflow.iter()) {
        let path = o.path.trim();
        if path.is_empty() || want.as_ref().is_some_and(|w| &storylight_ingest::pathkey::canon(path) != w) {
            continue;
        }
        let name = if o.name.trim().is_empty() { storylight_ingest::pathkey::display_name(path) } else { o.name.trim().to_string() };
        if report.cancelled || cancelled() {
            report.cancelled = true;
            break;
        }
        if !Path::new(path).is_dir() {
            report.places.push(PlaceReport { name, path: path.to_string(), offline: true, ..Default::default() });
            continue;
        }
        let before = looked.get();
        let rules = storylight_catalog::walk_rules_for(settings, o);
        // the walk asks before each folder: that is the count
        let ask = || {
            looked.set(looked.get() + 1);
            progress(looked.get());
            cancelled()
        };
        let added = cat.walk_register_with(Path::new(path), true, true, &ask, &rules).map_err(|e| format!("{e:#}"))?;
        report.places.push(PlaceReport { name, path: path.to_string(), offline: false, folders: looked.get() - before, added });
        if cancelled() {
            report.cancelled = true;
        }
    }
    Ok(report)
}

/// What the task says when it is done.
pub fn report_text(r: &Report) -> String {
    if r.places.is_empty() {
        return "No folder to read is set".into();
    }
    let parts: Vec<String> = r
        .places
        .iter()
        .map(|p| {
            if p.offline {
                format!("{} is offline ({} not found)", p.name, storylight_ingest::pathkey::display(&p.path))
            } else if p.added.is_empty() {
                format!("{}: nothing new ({} folders read)", p.name, p.folders)
            } else {
                format!("{}: {} new collection{} ({} folders read)", p.name, p.added.len(), if p.added.len() == 1 { "" } else { "s" }, p.folders)
            }
        })
        .collect();
    format!("{}{}", parts.join("; "), if r.cancelled { " (stopped)" } else { "" })
}

/// The refusal for a path that is not a listed folder: it names the folders that are (what the person sees in Settings, and what an agent is told).
fn listed_folders_refusal(settings: &Settings) -> String {
    let listed: Vec<&str> = settings.library_more.iter().chain(settings.overflow.iter()).map(|o| o.path.trim()).filter(|p| !p.is_empty()).collect();
    if listed.is_empty() {
        "That folder is not in the list".into()
    } else {
        format!("That folder is not in the list. The folders that are: {}", listed.join("; "))
    }
}

pub fn enabled(ctx: &Ctx) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A folder is already being read".into());
    }
    let settings = ctx.cat.settings();
    if let Some(p) = ctx.msg.payload.get("path").and_then(|v| v.as_str()) {
        // one folder: it has to be a listed folder other than the one imports go into, which is read by Synchronize
        let k = storylight_ingest::pathkey::canon(p.trim());
        if !settings.library_more.iter().chain(settings.overflow.iter()).any(|o| storylight_ingest::pathkey::canon(o.path.trim()) == k) {
            return Err(if storylight_ingest::pathkey::canon(settings.library_root.trim()) == k { "This folder is read by Synchronize".into() } else { listed_folders_refusal(&settings) });
        }
        return Ok(());
    }
    if settings.library_more.iter().chain(settings.overflow.iter()).all(|o| o.path.trim().is_empty()) {
        return Err("No folder to read is set".into());
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<Run, String> {
    enabled(ctx)?;
    let settings = ctx.cat.settings();
    let cat = CATALOG.get().cloned().ok_or("the catalog is not ready")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A folder is already being read".into());
    }
    let only = ctx.msg.payload.get("path").and_then(|v| v.as_str()).map(String::from);
    let spec = tasks::Spec { kind: "overflow-read", label: "Reading folders".into(), resource: tasks::Resource::Io, class: tasks::Class::Chore, total: 0, writes_disk: false };
    let id = tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        let cancel = CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let report = read_places_of(&cat, &settings, only.as_deref(), &|| cancel.is_set(), &|n| tasks::progress(task, n)).map_err(anyhow::Error::msg)?;
        let text = report_text(&report);
        crate::applog::proc(&format!("overflow read: {text}"));
        crate::bus_bridge::publish(
            "library/overflow.done",
            json!({ "places": report.places.iter().map(|p| json!({ "name": p.name, "offline": p.offline, "folders": p.folders, "added": p.added.len() })).collect::<Vec<_>>(), "cancelled": report.cancelled }),
        );
        if report.cancelled {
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

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_ingest::OverflowRoot;

    /// A temp-dir pair stands in for E: (the library) and M: (Overflow); nothing here touches a drive.
    fn setup(name: &str) -> (std::path::PathBuf, Catalog, std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("sl-ovwalk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (lib, m) = (base.join("E"), base.join("M").join("media"));
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&m).unwrap();
        let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        (base, cat, lib, m)
    }

    fn put(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), b"raw").unwrap();
    }

    fn last(p: &str) -> String {
        p.rsplit('/').next().unwrap().to_string()
    }

    /// #1078: an agent runs the page's row, so a path that is not a listed folder is refused by the row, with the folders that are listed (what the person sees too); a listed one is let through.
    #[test]
    fn a_path_that_is_not_a_listed_folder_is_refused_and_the_refusal_lists_the_folders() {
        let (_base, cat, lib, m) = setup("refuse");
        cat.save_settings(&settings(&lib, &m)).unwrap();
        let listed = cat.settings().overflow[0].path.clone();
        let bus = storylight_bus::Bus::new();
        let ask = |path: &str| {
            let msg = storylight_bus::Message::backend(READ, json!({ "path": path }));
            enabled(&Ctx { cat: &cat, msg: &msg, bus: &bus })
        };
        let err = ask("Z:/nowhere").unwrap_err();
        assert!(err.contains("not in the list") && err.contains(&listed), "{err}");
        assert!(ask(&listed).is_ok(), "a listed folder is let through");
    }

    fn settings(lib: &Path, m: &Path) -> Settings {
        Settings {
            library_root: lib.to_string_lossy().into_owned(),
            overflow: vec![OverflowRoot {
                path: m.to_string_lossy().into_owned(),
                name: "Overflow".into(),
                read_only: true,
                exclude: vec![m.join("2026").to_string_lossy().into_owned()],
                sensitive: vec![m.join("Nudes Etc").to_string_lossy().into_owned()],
            }],
            ..Settings::default()
        }
    }

    fn fill(lib: &Path, m: &Path) {
        put(&lib.join("2025"), "e.cr3");
        put(&m.join("2025"), "dup.cr3"); // E has 2025 too
        put(&m.join("2026"), "left.cr3"); // excluded
        put(&m.join("1999").join("Trip"), "a.cr3");
        put(&m.join("1998"), "b.cr3");
        put(&m.join("Nudes Etc"), "n.cr3");
    }

    #[test]
    fn the_walk_registers_the_places_folders_with_their_rules_and_a_second_run_adds_nothing() {
        let (base, cat, lib, m) = setup("rules");
        fill(&lib, &m);
        let s = settings(&lib, &m);
        cat.save_settings(&s).unwrap();
        let steps = Cell::new(0usize);
        let r = read_places(&cat, &s, &|| false, &|n| steps.set(n)).unwrap();
        let mut names: Vec<String> = r.places[0].added.iter().map(|p| last(p)).collect();
        names.sort();
        assert_eq!(names, vec!["1998", "Nudes Etc", "Trip"], "the duplicate year and the excluded folder are not registered: {r:?}");
        assert!(!r.places[0].offline && !r.cancelled);
        assert!(r.places[0].folders == 5 && steps.get() == r.places[0].folders, "the progress counted the five folders read (the root, 1999, Trip, 1998, Nudes Etc; 2025 and 2026 not entered): {} {}", steps.get(), r.places[0].folders);
        let sensitive: Vec<String> = cat.collections_with_ids().unwrap().into_iter().filter(|(_, p, _)| cat.collection_privacy(p).map(|x| x.sensitive).unwrap_or(false)).map(|(_, p, _)| last(&p)).collect();
        assert_eq!(sensitive, vec!["Nudes Etc"], "it arrived Sensitive");
        let again = read_places(&cat, &s, &|| false, &|_| {}).unwrap();
        assert!(again.places[0].added.is_empty(), "a second run adds nothing: {again:?}");
        assert!(report_text(&again).contains("nothing new"), "{}", report_text(&again));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cancel_stops_the_walk_and_keeps_what_was_registered() {
        let (base, cat, lib, m) = setup("cancel");
        fill(&lib, &m);
        let s = settings(&lib, &m);
        cat.save_settings(&s).unwrap();
        let asked = Cell::new(0usize);
        // stop after a few folders have been asked about
        let r = read_places(&cat, &s, &|| { asked.set(asked.get() + 1); asked.get() > 3 }, &|_| {}).unwrap();
        assert!(r.cancelled, "{r:?}");
        let total_walked = cat.walked_collections().unwrap().len();
        assert_eq!(total_walked, r.places[0].added.len(), "what was registered stays, and no more");
        assert!(total_walked < 3, "it stopped before the end: {total_walked}");
        assert!(report_text(&r).ends_with("(stopped)"), "{}", report_text(&r));
        // a later run takes up what is left
        let rest = read_places(&cat, &s, &|| false, &|_| {}).unwrap();
        assert_eq!(total_walked + rest.places[0].added.len(), 3, "{rest:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_unplugged_place_registers_nothing_and_says_offline() {
        let (base, cat, lib, m) = setup("offline");
        fill(&lib, &m);
        let mut s = settings(&lib, &m);
        s.overflow[0].path = base.join("Z").join("media").to_string_lossy().into_owned(); // a drive that is not there
        s.overflow[0].exclude.clear();
        s.overflow[0].sensitive.clear();
        cat.save_settings(&s).unwrap();
        let r = read_places(&cat, &s, &|| false, &|_| {}).unwrap();
        assert!(r.places[0].offline && r.places[0].added.is_empty() && !r.cancelled, "{r:?}");
        assert!(cat.walked_collections().unwrap().is_empty());
        assert!(report_text(&r).contains("is offline"), "{}", report_text(&r));
        // no place at all
        let none = read_places(&cat, &Settings::default(), &|| false, &|_| {}).unwrap();
        assert_eq!(report_text(&none), "No folder to read is set");
        let _ = std::fs::remove_dir_all(&base);
    }
}

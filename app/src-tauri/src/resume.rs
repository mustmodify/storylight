//! Resume after the computer was shut down and started again (#551).
//!
//! Everything that FINISHED is on disk (renders, scores, groupings, merges); what was queued is not: the work queue
//! and the render fill live in memory, and began again only when a collection was opened. At startup this looks at
//! the catalog and
//!
//! - counts the imports that never finished (an import record with no finish time: the app closed or crashed
//!   mid-copy). Home says so on the Import tile; finishing needs the card and one click on the Import screen
//!   (`Finish import` copies only what is missing). Nothing is copied unasked.
//! - queues the background work of the collections touched last (most recent first, at most [`COLLECTIONS`]): the
//!   photos with no render of their own, and the photos whose analysis is missing or out of date. Both are the
//!   queues the UI feeds when a collection is opened, so they stop at red (the health rule) like any chore, and a
//!   photo that is done is never done twice.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use storylight_catalog::Catalog;
use storylight_library as lib;

/// How many of the most recently opened collections are picked up again.
pub const COLLECTIONS: usize = 2;

/// How long after startup the work is queued: the window and Home come first.
const AFTER_STARTUP: Duration = Duration::from_secs(20);

/// One collection's share of the resumed work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The collection's folder.
    pub collection: String,
    /// Its media files, in shooting (file name) order.
    pub files: Vec<String>,
    /// The files whose stored stats are current (not measured again).
    pub skip_stats: HashSet<String>,
}

impl Step {
    /// Whether anything is left to do here: a photo with no current stats (the render fill finds its own).
    pub fn has_stats_work(&self) -> bool {
        self.files.iter().any(|f| !self.skip_stats.contains(f))
    }
}

/// The imports that never finished: `(destination, files the record counted)`, by destination.
pub fn unfinished_imports(cat: &Catalog) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = cat
        .imports()
        .unwrap_or_default()
        .into_values()
        .filter(|r| r.imported_at.is_empty())
        .map(|r| (r.destination, r.file_count))
        .collect();
    out.sort();
    out
}

/// The collections to pick up again: the most recently opened, registered, still on disk; at most `limit`.
pub fn collections_to_resume(cat: &Catalog, limit: usize) -> Vec<String> {
    let known: HashSet<String> = cat.collections().unwrap_or_default().into_iter().map(|(path, ..)| path.to_ascii_lowercase()).collect();
    cat.recents("collection", 50)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| known.contains(&p.to_ascii_lowercase()) && PathBuf::from(p).is_dir())
        .take(limit)
        .collect()
}

/// What to queue for the `limit` most recent collections.
pub fn plan(cat: &Catalog, limit: usize) -> Vec<Step> {
    collections_to_resume(cat, limit).into_iter().map(|collection| step_for(cat, collection)).collect()
}

/// One collection's share: its files, and the ones needing nothing from the analysis pass. A photo whose stats are current is left
/// alone unless the Words model is installed and its record has no image-text embedding yet (#790): that one is queued again, and the
/// pass measures only the embedding (the rest of its record answers).
fn step_for(cat: &Catalog, collection: String) -> Step {
    let paths = lib::media_files_under(&collection, &HashSet::new());
    let files: Vec<String> = paths.iter().map(|p| storylight_catalog::pathkey::from_path(p)).collect();
    let current: HashSet<String> = cat
        .analysis_under(&collection)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, _, stats)| stats.as_deref().is_some_and(lib::stats_json_is_current))
        .map(|(p, _, _)| p)
        .collect();
    // a collection whose embedding pass already ended for this model and file count is not queued for it again (see above)
    let tried = tried_before(&tried_path(), &collection, paths.len());
    let skip_stats = frames_to_skip(paths.iter().map(|p| (storylight_catalog::pathkey::from_path(p), lib::clip_embedding_needed(p))), &current, tried);
    // Why a collection is queued again, counted by the embedding's state (#945: each launch queued every collection and the log could not say why)
    let mut why: std::collections::BTreeMap<&'static str, usize> = std::collections::BTreeMap::new();
    for p in &paths {
        *why.entry(lib::clip_embedding_state(p)).or_insert(0) += 1;
    }
    let stats_current = stats_current_count(files.iter().cloned(), &current);
    crate::applog::proc(&format!(
        "resume check: {} - {} files, {stats_current} with current stats, {} to skip{}; embedding: {why:?}",
        crate::applog::base(&collection),
        paths.len(),
        skip_stats.len(),
        if tried { ", embedding already tried for this model" } else { "" }
    ));
    Step { collection, files, skip_stats }
}

// ---- an embedding that was tried is not tried again at every launch (#945) --------------------------------------------------------------------
// JW's log, 2026-11-15 and 11-21: every launch queued EVERY collection for its image-text embedding (610 passes at 21:35, 4 launches in a day, the
// same counts each time) because the frames still had none afterwards, and the passes' traffic hung his window. Whatever the reason a frame stays without
// one, a collection whose embedding pass ENDED for this model and this number of files is not queued for it again: the next try is when the model or the
// files change. What is remembered is a small file next to the analysis cache: collection key -> "model|files".
const TRIED_FILE: &str = "embedding-tried.json";

fn tried_path() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join(TRIED_FILE)
}

fn tried_value(files: usize) -> String {
    format!("{}|{files}", lib::describe::MODEL)
}

fn tried_read(path: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Was the embedding pass of `collection` (with `files` files) already run to its end for the current model?
fn tried_before(path: &std::path::Path, collection: &str, files: usize) -> bool {
    tried_read(path).get(&storylight_catalog::pathkey::canon(collection)).is_some_and(|v| *v == tried_value(files))
}

fn tried_mark(path: &std::path::Path, collection: &str, files: usize) {
    let mut m = tried_read(path);
    m.insert(storylight_catalog::pathkey::canon(collection), tried_value(files));
    if let Ok(b) = serde_json::to_vec(&m) {
        let _ = storylight_ingest::write_atomic(path, &b);
    }
}

/// How many of `files` have current stats.
fn stats_current_count(files: impl Iterator<Item = String>, current: &HashSet<String>) -> usize {
    files.filter(|f| current.contains(&storylight_catalog::pathkey::canon(f))).count()
}

/// The frames the stats pass leaves alone: those with current stats and, unless this collection's embedding was `tried` already, with their embedding too.
/// `frames` is each frame's key and whether it still needs its embedding. Pure, so the launch / backfill / launch sequence is a test.
fn frames_to_skip(frames: impl Iterator<Item = (String, bool)>, current: &HashSet<String>, tried: bool) -> HashSet<String> {
    // `current` holds the catalog's keys (lower case): a frame is looked up by its key form and returned as it was given (the spelling on disk)
    frames.filter(|(file, needs_clip)| current.contains(&storylight_catalog::pathkey::canon(file)) && (tried || !needs_clip)).map(|(file, _)| file).collect()
}

/// The catalog, for the backfill that starts when the Words model has just been downloaded.
static CATALOG: std::sync::OnceLock<Arc<Catalog>> = std::sync::OnceLock::new();

/// Queue the image-text embedding (#790) for every analysed photo that lacks one, in every registered collection but those in `except`
/// (already queued by the caller). Each collection is its ordinary analysis pass at the background lane, throttled and yielding like the
/// rest, and its progress is in Tasks. It queues the analysis pass only, no render fill ([`run_analysis_only`]). Returns how many photos were queued; nothing while the model is not installed.
fn backfill_embeddings(cat: &Arc<Catalog>, except: &HashSet<String>) -> usize {
    if !lib::describe::model_present() {
        return 0;
    }
    let mut queued = 0;
    for (collection, ..) in cat.collections().unwrap_or_default() {
        if except.iter().any(|e| e.eq_ignore_ascii_case(&collection)) || !PathBuf::from(&collection).is_dir() {
            continue;
        }
        let step = step_for(cat, collection);
        if step.has_stats_work() {
            queued += step.files.iter().filter(|f| !step.skip_stats.contains(*f)).count();
            let task = run_analysis_only(cat, &step);
            wait_for_task(task);
            mark_if_done(task, &step); // one collection's pass at a time: a thousand queued tasks, each held and released by the health band, flooded the screen (JW, 2026-11-15)
        }
    }
    queued
}

/// Queue only the analysis pass of `step` (the embedding is made there), never the render fill: installing the Words model must not
/// redraw a picture or measure a photo again, and the fill is a GPU and decode chore that competes with what is on the screen (JW,
/// 2026-11-15: a preview's "Rendering..." stayed up after the install, when ~70 collections each queued a fill with the embedding).
fn run_analysis_only(cat: &Arc<Catalog>, step: &Step) -> u64 {
    let task = crate::work::start_stats(cat.clone(), &step.collection, &step.skip_stats);
    crate::applog::proc(&format!("embedding: {} - {} to analyse", crate::applog::base(&step.collection), step.files.iter().filter(|f| !step.skip_stats.contains(*f)).count()));
    task
}

/// The pass of `step` ended well: remember that its embedding was tried (see [`tried_mark`]).
fn mark_if_done(task: u64, step: &Step) {
    if crate::tasks::list().iter().any(|t| t.id == task && t.state == "done") {
        tried_mark(&tried_path(), &step.collection, step.files.len());
    }
}

/// Block (on the backfill's own thread) until the task `id` has ended: done, failed or gone from the list.
fn wait_for_task(id: u64) {
    while crate::tasks::list().iter().any(|t| t.id == id && t.state == "running") {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// The Words model has just been installed: the one-time embedding of every photo starts on its own, off the caller's thread.
pub fn backfill_after_download() {
    let Some(cat) = CATALOG.get().cloned() else { return };
    let _ = std::thread::Builder::new().name("embed-backfill".into()).spawn(move || {
        storylight_pipeline::lower_current_thread_priority();
        let n = backfill_embeddings(&cat, &HashSet::new());
        crate::applog::proc(&format!("words model installed: {n} photo(s) queued for their embedding"));
    });
}

/// Queue the steps: the render fill (it skips what has a render) and the stats pass (it skips what is current).
pub fn run(cat: &Arc<Catalog>, steps: &[Step]) {
    for step in steps {
        let queued = crate::fill::start(cat, &step.collection, &step.files);
        if step.has_stats_work() {
            let task = crate::work::start_stats(cat.clone(), &step.collection, &step.skip_stats);
            let step = step.clone();
            let _ = std::thread::Builder::new().name("embed-tried".into()).spawn(move || {
                wait_for_task(task);
                mark_if_done(task, &step);
            });
        }
        crate::applog::proc(&format!("resume: {} - {queued} picture(s) to draw, {} to analyse", crate::applog::base(&step.collection), step.files.iter().filter(|f| !step.skip_stats.contains(*f)).count()));
    }
}

/// At startup, a moment after the window is up: pick the recent collections' work up again.
pub fn spawn_after_startup(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat.clone());
    let _ = std::thread::Builder::new().name("resume".into()).spawn(move || {
        std::thread::sleep(AFTER_STARTUP);
        storylight_pipeline::lower_current_thread_priority();
        let steps = plan(&cat, COLLECTIONS);
        run(&cat, &steps);
        // A backfill the last run did not finish (the Words model is installed, some photos have no embedding yet) goes on in the other collections.
        let done: HashSet<String> = steps.iter().map(|s| s.collection.clone()).collect();
        backfill_embeddings(&cat, &done);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #953 probe (by hand; counts only, no names): on a COPY of JW's catalog (PROBE_CATALOG) and one collection folder (PROBE_DIR), how many rows
    /// the resume check's lookup returns and how many of them it takes for current. The resume check logged "0 with current stats" for every collection
    /// at every launch while the catalog holds current stats (v 2) for 78,891 of 78,943 photos.
    #[test]
    #[ignore = "a probe: set PROBE_CATALOG (a copy of the catalog file) and PROBE_DIR"]
    fn probe_resume_check_reads_the_catalogs_current_stats() {
        let db = std::env::var("PROBE_CATALOG").expect("PROBE_CATALOG");
        let dir = std::env::var("PROBE_DIR").expect("PROBE_DIR");
        let (cat, _) = Catalog::open_copy(std::path::Path::new(&db)).expect("open the copy");
        let rows = cat.analysis_under(&dir);
        eprintln!("PROBE analysis_under: {:?}", rows.as_ref().map(|r| r.len()).map_err(|e| format!("{e:#}")));
        let rows = rows.unwrap_or_default();
        let with_stats = rows.iter().filter(|(_, _, s)| s.is_some()).count();
        let current = rows.iter().filter(|(_, _, s)| s.as_deref().is_some_and(lib::stats_json_is_current)).count();
        eprintln!("PROBE rows {} with stats {with_stats} current {current}", rows.len());
        if let Some((p, _, Some(s))) = rows.first() {
            eprintln!("PROBE first row key {p:?}; stats parses: {:?}", serde_json::from_str::<lib::ImageStats>(s).map(|x| x.v).map_err(|e| e.to_string()));
        }
        let paths = lib::media_files_under(&dir, &HashSet::new());
        let keys: Vec<String> = paths.iter().map(|p| storylight_catalog::pathkey::from_path(p)).collect();
        let in_rows = keys.iter().filter(|k| rows.iter().any(|(p, _, _)| p == *k)).count();
        eprintln!("PROBE files on disk {} of which found among the rows by their key {in_rows}; first file key {:?}", paths.len(), keys.first());
    }

    fn cat(tag: &str) -> (Catalog, PathBuf) {
        let root = std::env::temp_dir().join(format!("storylight-resume-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (Catalog::open_at(&root.join("catalog.slcat"), None).unwrap().0, root)
    }

    fn shoot(root: &std::path::Path, name: &str, n: usize) -> String {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            image::RgbImage::new(8, 8).save(dir.join(format!("p{i}.png"))).unwrap();
        }
        storylight_catalog::pathkey::canon_keep_case(&dir.to_string_lossy())
    }

    #[test]
    fn a_collection_whose_embedding_pass_ended_is_not_queued_for_it_at_every_launch() {
        let (_c, root) = cat("tried");
        let file = root.join("embedding-tried.json");
        assert!(!tried_before(&file, "E:/Photography/2026/Sunrise", 162), "nothing tried yet");
        tried_mark(&file, "E:\\Photography\\2026\\Sunrise", 162);
        assert!(tried_before(&file, "e:/photography/2026/sunrise", 162), "the same collection, however spelled");
        assert!(!tried_before(&file, "e:/photography/2026/sunrise", 163), "a photo added: tried again");
        assert!(!tried_before(&file, "e:/photography/2026/other", 162), "another collection: its own");
        tried_mark(&file, "e:/photography/2026/other", 5);
        assert!(tried_before(&file, "e:/photography/2026/sunrise", 162) && tried_before(&file, "e:/photography/2026/other", 5), "marks add up");
        std::fs::write(&file, b"not json").unwrap();
        assert!(!tried_before(&file, "e:/photography/2026/sunrise", 162), "a damaged file is no mark");
    }

    /// #945: launch 1 queues a collection whose frames lack an embedding; its pass ends; launch 2 queues nothing (JW's 4 launches a day queued the same
    /// 610 passes each time and hung his window), until a photo is added.
    #[test]
    fn launch_backfill_launch_queues_a_collection_once() {
        let (_c, root) = cat("sequence");
        let file = root.join("embedding-tried.json");
        let collection = "e:/photography/2026/sunrise";
        let keys: Vec<String> = (0..162).map(|i| format!("{collection}/p{i}.cr3")).collect();
        let current: HashSet<String> = keys.iter().cloned().collect(); // every frame has current stats, none has an embedding
        let queued = |n_files: usize, current: &HashSet<String>| {
            let frames = keys.iter().take(n_files).map(|k| (k.clone(), true));
            let tried = tried_before(&file, collection, n_files);
            frames_to_skip(frames, current, tried).len()
        };
        assert_eq!(162 - queued(162, &current), 162, "launch 1: all 162 queued");
        tried_mark(&file, collection, 162); // the pass ended
        assert_eq!(162 - queued(162, &current), 0, "launch 2: nothing queued");
        assert_eq!(162 - queued(162, &current), 0, "launch 3: nothing queued");
        let mut more = current.clone();
        more.remove(&keys[161]); // a photo whose stats are missing is still measured
        assert_eq!(162 - queued(162, &more), 1, "a frame with no current stats is queued whatever was tried");
        assert_eq!(161 - queued(161, &current), 161, "a different file count: tried again");
    }

    #[test]
    fn only_an_import_with_no_finish_time_is_unfinished() {
        let (c, root) = cat("imports");
        let rec = |at: &str, n: usize| storylight_ingest::ImportRecord { destination: format!("{}/dest-{at}-{n}", root.display()), imported_at: at.into(), file_count: n, verified: false, content_hash: String::new(), copies: Vec::new() };
        c.import_put("a", &rec("", 40)).unwrap(); // cut mid-copy
        c.import_put("b", &rec("2026-10-20 10:00:00", 25)).unwrap(); // finished
        c.import_put("c", &rec("", 7)).unwrap(); // cut as well
        let left = unfinished_imports(&c);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.iter().any(|(d, n)| d.ends_with("dest--40") && *n == 40) && left.iter().any(|(d, n)| d.ends_with("dest--7") && *n == 7), "{left:?}");
        assert!(unfinished_imports(&cat("none").0).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_most_recent_collections_that_still_exist_are_picked_up_again_and_no_more_than_the_limit() {
        let (c, root) = cat("recent");
        let (a, b, d) = (shoot(&root, "a", 2), shoot(&root, "b", 2), shoot(&root, "d", 2));
        for (p, n) in [(&a, "A"), (&b, "B"), (&d, "D")] {
            c.collection_add(p, n, "registered").unwrap();
        }
        // opened in this order: a, b, d (d is the latest); a stale folder and an unregistered one are among them
        c.record_recent("collection", &a, 20).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        c.record_recent("collection", &b, 20).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        c.record_recent("collection", &d, 20).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        let gone = root.join("gone").to_string_lossy().into_owned();
        c.record_recent("collection", &gone, 20).unwrap();
        c.record_recent("collection", &root.join("a").join("elsewhere").to_string_lossy(), 20).unwrap();
        let picked = collections_to_resume(&c, 2);
        assert_eq!(picked.len(), 2, "{picked:?}");
        assert!(picked[0].to_lowercase().ends_with("/d") && picked[1].to_lowercase().ends_with("/b"), "most recent first, the missing and unregistered left out: {picked:?}");
        assert_eq!(collections_to_resume(&c, 10).len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_plan_names_every_file_of_a_collection_and_what_already_has_current_stats() {
        let (c, root) = cat("plan");
        let a = shoot(&root, "a", 3);
        c.collection_add(&a, "A", "registered").unwrap();
        c.record_recent("collection", &a, 20).unwrap();
        let steps = plan(&c, COLLECTIONS);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].files.len(), 3, "{:?}", steps[0].files);
        assert!(steps[0].has_stats_work(), "nothing is analysed yet");
        // with every file's stats current there is no analysis left to queue
        let all: HashSet<String> = steps[0].files.iter().cloned().collect();
        let done = Step { skip_stats: all, ..steps[0].clone() };
        assert!(!done.has_stats_work());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #953: the catalog keys its photos in lower case, the plan lists the files as they are spelled on disk (upper case and spaces in a real
    /// collection's path). The check compared the two forms, so no frame ever had "current stats": at every launch every frame of every collection was
    /// queued again (1,068 collection checks in a day's log, "0 with current stats" for each, while the catalog held current stats for 78,891 of 78,943
    /// photos; a copy of the catalog showed 162 of 162 current and 0 of 162 found by their on-disk spelling).
    #[test]
    fn a_frame_with_current_stats_is_skipped_whatever_the_case_of_its_folder() {
        let current: HashSet<String> = ["e:/photography/2026/juniper picnic 91, 2026/_t1a5811.cr3", "e:/photography/2026/juniper picnic 91, 2026/_t1a5812.cr3"].iter().map(|s| s.to_string()).collect();
        let on_disk = |n: u32| format!("E:/Photography/2026/Juniper Picnic 91, 2026/_T1A{n}.CR3");
        let frames = || [(on_disk(5811), false), (on_disk(5812), false), (on_disk(5813), false)].into_iter();
        let skipped = frames_to_skip(frames(), &current, false);
        assert_eq!(skipped, [on_disk(5811), on_disk(5812)].into_iter().collect::<HashSet<_>>(), "the two with current stats are skipped, as spelled on disk; the third is not");
        assert_eq!(stats_current_count(frames().map(|(f, _)| f), &current), 2);
    }
}

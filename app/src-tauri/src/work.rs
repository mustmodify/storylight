//! The app's side of the per-photo work queue (docs/design/per-photo-scheduling.md;
//! #45 Phase B, slice B2). The library owns the queue and the workers
//! (`storylight_library::work`); this module owns what a job does here: the
//! quality chore, and the screen's attention that decides which photos go first.
//!
//! B2 moves one chore, the quality (sharpness) pass, onto the queue. Stats, EXIF,
//! the raw check and the post-import pass follow in B3 and still run on the
//! library's own pools until then.
//!
//! Send and forget, as the rules ask (CONTRIBUTING §6b): `start_quality` queues
//! one job per photo and returns; each finished pile arrives as a
//! `quality/ranked` message with its frames, and `done` says the pass is over.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use storylight_bus::{Filter, Subscription};
use storylight_catalog::Catalog;
use storylight_ingest::pathkey::canon;
use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};

use crate::tasks;

/// Workers until B3 moves the other chores over: both pools exist until then, and
/// the quality and stats passes start together after grouping, so the queue takes
/// two threads, not the machine's half.
const WORKERS_UNTIL_B3: usize = 2;

/// The topic the UI reports its attention on (ui/library.js).
const ATTENTION: &str = "attention/set";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Runtime {
    queue: WorkQueue,
    _workers: Workers,
    _attention: Subscription,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// The queue, starting its workers and following the screen on first use.
fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        let queue = WorkQueue::new();
        lib::hold_while_scanning(&queue);
        let workers = Workers::start(&queue, WORKERS_UNTIL_B3, false, run);
        let q = queue.clone();
        let attention = storylight_bus::bus().subscribe(Filter::exact(ATTENTION), move |m| {
            if set_focus(&m.payload) {
                q.reprioritise(|j| (lane_for(&j.photo), j.order));
            }
        });
        Runtime { queue, _workers: workers, _attention: attention }
    })
}

// ------------------------------------------------------------------ attention

/// The photos the user is on: the open stack's frames, or the Develop photo.
#[derive(Default)]
struct Focus {
    open: HashSet<String>,
}

static FOCUS: Mutex<Option<Focus>> = Mutex::new(None);

/// Take the focus from an `attention/set` payload. `open` (a list of paths) names
/// the open stack; a Develop message names its photo; a message with neither
/// clears it. Returns whether it changed.
fn set_focus(payload: &serde_json::Value) -> bool {
    let paths = |a: &serde_json::Value| -> HashSet<String> {
        a.as_array().map(|v| v.iter().filter_map(|p| p.as_str()).map(canon).collect()).unwrap_or_default()
    };
    let open = match (payload.get("open"), payload.get("screen").and_then(|s| s.as_str()), payload.get("current").and_then(|c| c.as_str())) {
        (Some(list), _, _) => paths(list),
        (None, Some("develop"), Some(current)) => HashSet::from([canon(current)]),
        _ => HashSet::new(),
    };
    let mut focus = lock(&FOCUS);
    let changed = focus.as_ref().map_or(true, |f| f.open != open);
    *focus = Some(Focus { open });
    changed
}

/// Which lane a photo's job is in now.
fn lane_for(photo: &str) -> Lane {
    let focus = lock(&FOCUS);
    match focus.as_ref() {
        Some(f) if f.open.contains(&canon(photo)) => Lane::Open,
        _ => Lane::Collection,
    }
}

// -------------------------------------------------------------- the quality pass

/// One quality pass over a collection, while it runs.
struct QualityRun {
    /// The collection as the UI spelled it; messages carry it back.
    collection: String,
    task: u64,
    active: Mutex<Option<tasks::Active>>,
    pass: Mutex<lib::QualityPass>,
    catalog: Arc<Catalog>,
    label: String,
    started: Instant,
}

static RUNS: Mutex<Option<HashMap<String, Arc<QualityRun>>>> = Mutex::new(None);

fn runs() -> MutexGuard<'static, Option<HashMap<String, Arc<QualityRun>>>> {
    lock(&RUNS)
}

/// Queue the quality pass for `collection` and return its task id. A pass already
/// running for it is the answer (its id), not a second pass.
pub fn start_quality(catalog: Arc<Catalog>, collection: &str, piles: Vec<Vec<lib::PileFrame>>) -> u64 {
    let key = canon(collection);
    if let Some(run) = runs().as_ref().and_then(|r| r.get(&key)) {
        return run.task;
    }
    let (pass, files) = lib::QualityPass::new(collection, &piles);
    let label = crate::applog::base(collection).to_string();
    let active = tasks::Active::start(&tasks::Spec {
        kind: "sharpness",
        label: format!("Sharpness {label}"),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Chore,
        total: files.len(),
    });
    let task = active.id();
    let run = Arc::new(QualityRun {
        collection: collection.to_string(),
        task,
        active: Mutex::new(Some(active)),
        pass: Mutex::new(pass),
        catalog,
        label,
        started: Instant::now(),
    });
    {
        let mut all = runs();
        let all = all.get_or_insert_with(HashMap::new);
        if let Some(other) = all.get(&key) {
            return other.task; // another request got in first: its pass is the one
        }
        all.insert(key, run.clone());
    }
    crate::applog::proc(&format!("sharpness pass START: {} ({} frames, queued)", run.label, files.len()));
    if files.is_empty() {
        finish(&run);
        return task;
    }
    let want = Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() };
    let queue = &runtime().queue;
    for (i, p) in files.iter().enumerate() {
        let photo = p.to_string_lossy().into_owned();
        queue.push(Job { lane: lane_for(&photo), photo, collection: collection.to_string(), want, order: i as u64 });
    }
    task
}

/// What a worker does with a job.
fn run(job: Job) {
    if job.want.sharp {
        quality_step(&job);
    }
}

fn quality_step(job: &Job) {
    let Some(run) = runs().as_ref().and_then(|r| r.get(&canon(&job.collection))).cloned() else { return };
    tasks::throttle_for_item(tasks::Resource::IndexCpu, run.task);
    let path = Path::new(&job.photo);
    // A frame that can't be measured counts as measured (as an undecodable one
    // does), so the pass still ends.
    let m = std::panic::catch_unwind(|| lib::measure_frame(path)).unwrap_or_default();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (ready, done_count, done) = {
        let mut pass = lock(&run.pass);
        let ready = pass.record(&name, m);
        (ready, pass.progress().0, pass.is_done())
    };
    tasks::progress(run.task, done_count);
    if !ready.is_empty() {
        crate::bus_bridge::publish("quality/ranked", serde_json::json!({ "collection": run.collection, "frames": ready }));
    }
    if done {
        finish(&run);
    }
}

/// The pass is over: say so, and start the raw check as the old pass did.
fn finish(run: &Arc<QualityRun>) {
    let Some(active) = lock(&run.active).take() else { return }; // finished by another worker
    if let Some(all) = runs().as_mut() {
        all.remove(&canon(&run.collection));
    }
    active.finish("done");
    let ms = run.started.elapsed().as_secs_f64() * 1000.0;
    let n = lock(&run.pass).progress().0;
    let per_frame = if n > 0 { ms / n as f64 } else { 0.0 };
    crate::applog::proc(&format!("sharpness pass DONE: {} - {n} frames in {ms:.0} ms ({per_frame:.1} ms/frame)", run.label));
    crate::applog::perf(&format!("sharpness {}", run.label), per_frame, 40.0);
    crate::bus_bridge::publish("quality/ranked", serde_json::json!({ "collection": run.collection, "done": true }));
    crate::library_cmds::spawn_raw_check(run.catalog.clone(), run.collection.clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// #45 B2: the open stack's frames, or the Develop photo, go to the Open lane;
    /// a message naming neither clears it.
    #[test]
    fn attention_names_the_open_stack_or_the_develop_photo() {
        assert!(set_focus(&json!({ "screen": "library", "current": null, "open": ["C:/a/1.cr3", "C:/a/2.cr3"] })));
        assert_eq!(lane_for("C:/a/1.cr3"), Lane::Open);
        assert_eq!(lane_for("C:/a/3.cr3"), Lane::Collection);
        assert!(!set_focus(&json!({ "screen": "library", "open": ["C:/a/2.cr3", "C:/a/1.cr3"] })), "the same frames again changes nothing");
        assert!(set_focus(&json!({ "screen": "develop", "current": "C:/a/3.cr3", "sequence": ["C:/a/3.cr3"], "index": 0 })));
        assert_eq!((lane_for("C:/a/3.cr3"), lane_for("C:/a/1.cr3")), (Lane::Open, Lane::Collection));
        assert!(set_focus(&json!({ "screen": "home", "current": "C:/a/3.cr3", "sequence": [], "index": null })));
        assert_eq!(lane_for("C:/a/3.cr3"), Lane::Collection);
    }
}

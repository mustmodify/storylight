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
use storylight_metrics::Band;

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
        let workers = Workers::start(&queue, WORKERS_UNTIL_B3, run);
        spawn_governor(queue.clone());
        let q = queue.clone();
        let attention = storylight_bus::bus().subscribe(Filter::exact(ATTENTION), move |m| {
            if set_focus(&m.payload) {
                q.reprioritise(|j| (lane_for(&j.photo), j.order));
            }
        });
        Runtime { queue, _workers: workers, _attention: attention }
    })
}

// ------------------------------------------------------------------ health

/// Keep chores out of the way at red: while the band is red no worker takes a
/// `Collection` or `Background` job (the lane limit), so nothing sleeps holding a
/// job and an `Open` or `Action` job always finds a free worker (JW 2026-08-23:
/// "No chores when red"; the user's own work is not a chore). Returns whether the
/// band is red.
fn apply_band(queue: &WorkQueue, band: Band) -> bool {
    let red = band == Band::Red;
    queue.set_limit("health", if red { Lane::Open } else { Lane::Background });
    red
}

/// Watch the machine's health four times a second and apply it to the queue. While
/// chores are held it counts as a chore waiting at red (the 15-minute banner) and
/// marks the passes waiting in the Tasks panel.
fn spawn_governor(queue: WorkQueue) {
    let _ = std::thread::Builder::new().name("sl-work-health".into()).spawn(move || {
        let mut hold: Option<tasks::RedHold> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let red = apply_band(&queue, tasks::band_for(tasks::Resource::IndexCpu));
            let waiting = red && !queue.is_empty();
            if waiting != hold.is_some() {
                hold = if waiting { Some(tasks::hold_at_red(tasks::Resource::IndexCpu)) } else { None };
                for run in runs().iter().flat_map(|all| all.values()) {
                    tasks::mark_waiting(run.task, waiting);
                }
            }
        }
    });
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
    label: String,
    started: Instant,
    /// What follows the pass: the raw check, for the app.
    after: Box<dyn Fn() + Send + Sync>,
}

static RUNS: Mutex<Option<HashMap<String, Arc<QualityRun>>>> = Mutex::new(None);

fn runs() -> MutexGuard<'static, Option<HashMap<String, Arc<QualityRun>>>> {
    lock(&RUNS)
}

/// Queue the quality pass for `collection` and return its task id. A pass already
/// running for it is the answer (its id), not a second pass. When it ends the raw
/// check starts, as the old pass did.
pub fn start_quality(catalog: Arc<Catalog>, collection: &str, piles: Vec<Vec<lib::PileFrame>>) -> u64 {
    let path = collection.to_string();
    let after = Box::new(move || crate::library_cmds::spawn_raw_check(catalog.clone(), path.clone()));
    begin(&runtime().queue, collection, piles, after)
}

/// [`start_quality`] on a given queue, with what follows the pass given too.
fn begin(queue: &WorkQueue, collection: &str, piles: Vec<Vec<lib::PileFrame>>, after: Box<dyn Fn() + Send + Sync>) -> u64 {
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
        label,
        started: Instant::now(),
        after,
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
        finish(&run, &crate::bus_bridge::publish);
        return task;
    }
    let want = Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() };
    for (i, p) in files.iter().enumerate() {
        let photo = p.to_string_lossy().into_owned();
        queue.push(Job { lane: lane_for(&photo), photo, collection: collection.to_string(), want, order: i as u64 });
    }
    task
}

/// What a step does that a test replaces: the health throttle, the measurement and
/// the publishing.
struct Env {
    throttle: Box<dyn Fn(u64) + Send + Sync>,
    measure: Box<dyn Fn(&Path) -> lib::Measured + Send + Sync>,
    publish: Box<dyn Fn(&str, serde_json::Value) + Send + Sync>,
}

impl Env {
    fn real() -> Env {
        Env {
            throttle: Box::new(|_task| tasks::trickle_for_item(tasks::Resource::IndexCpu)),
            // A frame that can't be measured counts as measured (as an undecodable
            // one does), so the pass still ends.
            measure: Box::new(|path| std::panic::catch_unwind(|| lib::measure_frame(path)).unwrap_or_default()),
            publish: Box::new(crate::bus_bridge::publish),
        }
    }
}

/// What a worker does with a job.
fn run(job: Job) {
    static ENV: OnceLock<Env> = OnceLock::new();
    step(&job, ENV.get_or_init(Env::real));
}

fn step(job: &Job, env: &Env) {
    if job.want.sharp {
        quality_step(job, env);
    }
}

fn quality_step(job: &Job, env: &Env) {
    let Some(run) = runs().as_ref().and_then(|r| r.get(&canon(&job.collection))).cloned() else { return };
    // The user is waiting for an Action or Open job: the health throttle holds
    // back background work, not that (principle 3), so a machine at red doesn't
    // park the open stack behind the chores.
    if job.lane > Lane::Open {
        (env.throttle)(run.task);
    }
    let path = Path::new(&job.photo);
    let m = (env.measure)(path);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (ready, done_count, done) = {
        let mut pass = lock(&run.pass);
        let ready = pass.record(&name, m);
        (ready, pass.progress().0, pass.is_done())
    };
    tasks::progress(run.task, done_count);
    if !ready.is_empty() {
        (env.publish)("quality/ranked", serde_json::json!({ "collection": run.collection, "frames": ready }));
    }
    if done {
        finish(&run, &env.publish);
    }
}

/// The pass is over: say so, and start what follows it (the raw check).
fn finish(run: &Arc<QualityRun>, publish: &dyn Fn(&str, serde_json::Value)) {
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
    publish("quality/ranked", serde_json::json!({ "collection": run.collection, "done": true }));
    (run.after)();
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

    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    /// A throwaway folder of empty media files: the pass lists them, a stub measures them.
    fn folder(name: &str, files: &[&str]) -> String {
        let dir = std::env::temp_dir().join(format!("sl-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        dir.to_string_lossy().into_owned()
    }

    fn eventually(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    type Published = Arc<Mutex<Vec<serde_json::Value>>>;

    /// A step environment that measures nothing and records what it publishes.
    fn stub_env(published: &Published, measured: &Arc<AtomicUsize>) -> Env {
        let (published, measured) = (published.clone(), measured.clone());
        Env {
            throttle: Box::new(|_| {}),
            measure: Box::new(move |_| {
                measured.fetch_add(1, SeqCst);
                lib::Measured::default()
            }),
            publish: Box::new(move |_, v| published.lock().unwrap().push(v)),
        }
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// #45 B2: two piles and a lone frame through the real queue and workers (a stub
    /// measures): each pile arrives whole in one message, the lone frame alone, then
    /// `done` exactly once, last; and what follows the pass runs once.
    #[test]
    fn a_pass_through_the_real_queue_publishes_each_pile_then_done() {
        let dir = folder("pass", &["p1a.jpg", "p1b.jpg", "p2a.jpg", "p2b.jpg", "lone.jpg"]);
        let pile = |a: &str, b: &str| vec![(a.to_string(), Some(1)), (b.to_string(), Some(2))];
        let piles = vec![pile("p1a.jpg", "p1b.jpg"), pile("p2a.jpg", "p2b.jpg")];
        let (published, measured, after) = (Published::default(), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| step(&j, &env)
        });
        let a = after.clone();
        begin(&q, &dir, piles, Box::new(move || { a.fetch_add(1, SeqCst); }));
        eventually("the pass to be done", || published.lock().unwrap().iter().any(|m| m["done"] == true));
        workers.stop();

        let msgs = published.lock().unwrap().clone();
        let groups: Vec<BTreeSet<String>> =
            msgs.iter().filter_map(|m| m["frames"].as_object()).map(|o| o.keys().cloned().collect()).collect();
        assert_eq!(groups.len(), 3, "{msgs:?}");
        for want in [set(&["p1a.jpg", "p1b.jpg"]), set(&["p2a.jpg", "p2b.jpg"]), set(&["lone.jpg"])] {
            assert!(groups.contains(&want), "{want:?} should arrive in one message: {groups:?}");
        }
        assert_eq!(msgs.iter().filter(|m| m["done"] == true).count(), 1);
        assert_eq!(msgs.last().unwrap()["done"], true, "done comes last");
        assert_eq!((measured.load(SeqCst), after.load(SeqCst)), (5, 1));
    }

    /// #45 B2, review of 96984d6: a machine at red keeps chores queued, not workers
    /// asleep holding them, so an Open job still runs; green lets the chores go.
    #[test]
    fn at_red_an_open_job_still_runs_and_the_chores_wait_for_green() {
        let dir = folder("red", &["c1.jpg", "c2.jpg", "c3.jpg", "open.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        assert!(apply_band(&q, Band::Red), "red is red");
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| step(&j, &env)
        });
        begin(&q, &dir, Vec::new(), Box::new(|| {}));
        // The user opens a stack: its frame is promoted.
        q.reprioritise(|j| if j.photo.ends_with("open.jpg") { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
        eventually("the open frame to be measured at red", || measured.load(SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(measured.load(SeqCst), 1, "no chore ran at red");
        assert_eq!(q.len(), 3, "the three chores stay queued");
        assert!(!apply_band(&q, Band::Green));
        eventually("the chores to run once green", || measured.load(SeqCst) == 4);
        workers.stop();
    }

    /// #45 B2, review of 96984d6: a job running twice (pushed again while it ran) is
    /// recorded once, so the pass neither counts it twice nor ends early.
    #[test]
    fn a_frame_measured_twice_does_not_end_the_pass_early() {
        let dir = folder("twice", &["a.jpg", "b.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let env = stub_env(&published, &measured);
        let q = WorkQueue::new();
        begin(&q, &dir, Vec::new(), Box::new(|| {}));
        let mut jobs: Vec<Job> = std::iter::from_fn(|| q.try_pop_up_to(Lane::Background)).collect();
        assert_eq!(jobs.len(), 2);
        let a = jobs.remove(0);
        step(&a, &env);
        step(&a, &env); // the same frame again
        assert!(!published.lock().unwrap().iter().any(|m| m["done"] == true), "one frame of two is not a finished pass");
        step(&jobs[0], &env);
        let done = published.lock().unwrap().iter().filter(|m| m["done"] == true).count();
        assert_eq!(done, 1, "the other frame finishes it, once");
    }
}

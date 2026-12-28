//! The app's side of the per-photo work queue (docs/design/per-photo-scheduling.md;
//! #45 Phase B, slices B2-B3). The library owns the queue and the workers
//! (`storylight_library::work`); this module owns what a job does here: the
//! chores on the queue (the quality pass, the image-stats pass and the post-import
//! analysis), the grouping scan's fingerprints, and the screen's attention that
//! decides which photos go first.
//!
//! One measurement per photo serves every pass that wants it: a pass is a `Run`
//! registered for its collection, each job's measurement is handed to every run
//! that still wants that photo, and a photo two passes both queued is decoded
//! once. EXIF and the raw check follow in B3b and still run on the library's own
//! pools until then.
//!
//! Send and forget, as the rules ask (CONTRIBUTING 6b): a `start_*` call queues
//! one job per photo and returns; the quality pass publishes each finished stack as
//! a `quality/ranked` message with its frames, and `done` says the pass is over.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use storylight_bus::{Filter, Subscription};
use storylight_catalog::Catalog;
use storylight_ingest::pathkey::canon;
use storylight_library as lib;
use storylight_library::work::{Job, Lane, Want, WorkQueue, Workers};
use storylight_metrics::Band;

use crate::tasks;

/// The topic the UI reports its attention on (ui/open-photo.js `publishAttention`, ui/stack-column.js).
const ATTENTION: &str = "attention/set";
/// The page's visible waits (#985): `{ paths: [..] }`, sent when the set changes.
const WAITING: &str = "attention/waiting";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Runtime {
    queue: WorkQueue,
    _workers: Workers,
    _attention: Subscription,
    _waiting: Subscription,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// The queue, starting its workers and following the screen on first use.
fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        let queue = WorkQueue::new();
        // a queued job's place number, asked at the push, for the wait lines and the roll-up (#1016)
        lib::work::set_place_hook(|photo, collection| shadow_place("photo", photo, collection).map_or(0, |p| p.number()));
        // No chores while the splash is up (splash.rs): the user's own lanes only, until it has gone. A thread of its own
        // waits for that, so the limit lifts whenever it happens, before this queue exists or after.
        if crate::splash::is_up() {
            queue.set_limit("splash", Lane::Open);
            let q = queue.clone();
            let _ = crate::spawn::spawn_named("splash-lift", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
                crate::splash::wait();
                q.set_limit("splash", Lane::Background);
            });
        }
        let workers = Workers::start(&queue, lib::work::default_workers(), run);
        let wq = queue.clone();
        let waiting = storylight_bus::bus().subscribe(Filter::exact(WAITING), move |m| {
            // A hole the page shows is place 1 (#986 A3-1).
            if set_waiting(&m.payload) {
                wq.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
            }
        });
        apply_band(&queue, tasks::band_for(tasks::Resource::IndexCpu), tasks::disk_full());
        let q = queue.clone();
        let attention = storylight_bus::bus().subscribe(Filter::exact(ATTENTION), move |m| {
            if set_focus(&m.payload) {
                q.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
            }
        });
        Runtime { queue, _workers: workers, _attention: attention, _waiting: waiting }
    })
}

// ------------------------------------------------------------------ health

/// Keep chores out of the way at red: while the band is red no worker takes a
/// `Collection` or `Background` job (the lane limit), so nothing sleeps holding a
/// job and an `Open` or `Action` job always finds a free worker (JW 2026-08-23:
/// "No chores when red"; the user's own work is not a chore). Returns whether the
/// band is red. A nearly-full disk holds them the same way (#382): every pass here writes the catalog or the caches.
fn apply_band(queue: &WorkQueue, band: Band, disk_full: bool) -> bool {
    let red = band == Band::Red || disk_full;
    queue.set_limit("health", if red { Lane::Open } else { Lane::Background });
    red
}

/// The lane limit the processor budget asks for (#983 S3): while the running work has used the cap, only the lanes JW is looking at or waiting on
/// (Action, Open, Visible: places 1 and 2) start new jobs; Collection and Background wait, unstarted, until something ends.
fn budget_lane(used: usize, cap: usize) -> Lane {
    if used >= cap {
        Lane::Visible
    } else {
        Lane::Background
    }
}

/// Set the queue's "budget" limit from the budget's count now. Holds back only jobs not yet started: nothing running is touched.
fn apply_budget(queue: &WorkQueue, budget: &storylight_metrics::budget::Budget) {
    queue.set_limit("budget", budget_lane(budget.used(), budget.cap()));
}

/// Re-check the limit against the processor budget: a job started or ended, or the cap moved (the health sample). No queue yet: nothing to hold.
pub fn recheck_budget() {
    if let Some(rt) = RUNTIME.get() {
        apply_budget(&rt.queue, &tasks::PROCESSOR);
    }
}

/// One running job counted in the processor budget for as long as this lives, however the job ends (a panic included).
struct Counted(&'static storylight_metrics::budget::Budget);

impl Counted {
    fn new() -> Counted {
        Self::on(&tasks::PROCESSOR)
    }

    fn on(budget: &'static storylight_metrics::budget::Budget) -> Counted {
        budget.add(1);
        recheck_budget();
        Counted(budget)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.release(1);
        recheck_budget();
    }
}

/// Held while chores are kept back at red: counts as a chore waiting at red (the
/// 15-minute banner).
/// and whether it is held for a full disk (counted as a catalog-write waiter, so the banner says "disk") or for the processor.
static HOLD: Mutex<Option<(bool, tasks::RedHold)>> = Mutex::new(None);

/// Whether the processor's band was red at the last health sample (for [`on_health`]'s re-rank).
static RED_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The health monitor took a sample (`health.rs`, every 1.5 s): apply the
/// chores' band to the queue, and while chores are held at red say so in the
/// Tasks panel. A direct, non-blocking call once per sample, not a poll and not
/// the bus: the fact `health/sample` fires only when the OVERALL band changes,
/// and the processor's own band (the one the chores follow) can change without
/// it, so a CPU red -> green while storage keeps the overall band red would never
/// lift the hold. Before the queue exists there is nothing to hold.
pub fn on_health(band: Band, disk_full: bool) {
    let Some(rt) = RUNTIME.get() else { return };
    let red = apply_band(&rt.queue, band, disk_full);
    // The tiles in view whose kind the gates let run at red sit in the user's lane only while the band is red (#986 A3-2): re-rank when it flips.
    if RED_SEEN.swap(band == Band::Red, std::sync::atomic::Ordering::Relaxed) != (band == Band::Red) {
        rt.queue.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
    }
    let waiting = red && !rt.queue.is_empty();
    let mut hold = lock(&HOLD);
    // The reason can change while held (the disk fills while the processor was red): count the hold where the banner looks.
    let reason_changed = hold.as_ref().is_some_and(|h| h.0 != disk_full);
    if waiting != hold.is_some() || (waiting && reason_changed) {
        let resource = if disk_full { tasks::Resource::CatalogWrite } else { tasks::Resource::IndexCpu };
        *hold = if waiting { Some((disk_full, tasks::hold_at_red(resource))) } else { None };
        for run in registry().iter() {
            tasks::mark_waiting(run.task(), waiting);
        }
    }
}

// ------------------------------------------------------------------ attention

/// What the user is on, from `attention/set`: the open stack's frames (or the
/// Develop photo), the frames of the stacks on screen in tile order, and the
/// collection they are in.
#[derive(Default, PartialEq)]
struct Focus {
    open: HashSet<String>,
    /// Frame -> its place on screen (tile order, top-left first).
    visible: HashMap<String, u64>,
    collection: Option<String>,
    /// The Develop screen is up: the GPU and the decoder are the user's.
    develop: bool,
    /// The photos the page shows a hole for (a spinner, the Rendering pill, the HDR preview being made): the user is visibly waiting on
    /// them (#985, from `attention/waiting`). Kept across `attention/set` messages, which do not carry it.
    waiting: HashSet<String>,
    /// The photo full view or preview-view is waiting to show (#1172, `front` of `attention/waiting`); it goes before everything.
    front: Option<String>,
    /// In Develop or an open stack: the photos around the one in front, each with its step in the wanted order (0 = the very next), so a
    /// decode for one of them ranks as Next (#987 B3, read only by the ranked permit).
    next: HashMap<String, u64>,
}

/// Whether the user is in Develop on exactly this photo (#699): its viewport holds the photo, so a tile can be read
/// off it. `open` names the Develop photo alone while Develop is up.
pub fn develop_shows(path: &str) -> bool {
    let key = storylight_ingest::pathkey::canon(path);
    lock(&FOCUS).as_ref().is_some_and(|f| f.develop && f.open.len() == 1 && f.open.iter().any(|p| storylight_ingest::pathkey::canon(p) == key))
}

/// Whether the user is in Develop right now. The render fill (fill.rs) waits while they are: its
/// decodes and draws would compete with the photo being edited.
pub fn user_in_develop() -> bool {
    lock(&FOCUS).as_ref().is_some_and(|f| f.develop)
}

static FOCUS: Mutex<Option<Focus>> = Mutex::new(None);

thread_local! {
    /// A buffer the on-screen lookups build their key in, so a lookup allocates nothing after the first on a thread (#976: the thumbnail
    /// permit's hot path).
    static KEY_BUF: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `path` in the canonical key form ([`canon`]) written into `buf`: forward slashes, ASCII-lowercased, no trailing separator.
fn canon_into(buf: &mut String, path: &str) {
    buf.clear();
    buf.extend(path.chars().map(|c| if c == '\\' { '/' } else { c.to_ascii_lowercase() }));
    while buf.ends_with('/') {
        buf.pop();
    }
}

/// Whether the photo is on screen by the work queue's own reckoning: the open stack, the photo in Develop, or a stack on screen (the
/// page's last `attention/set`). `None` before the page has reported anything. Allocation-free after the first call on a thread, and
/// takes only the focus lock, which the page's thread never does (#976: stamped on a thumbnail's permit wait).
pub fn photo_on_screen(path: &str) -> Option<bool> {
    KEY_BUF.with(|b| {
        let mut b = b.borrow_mut();
        canon_into(&mut b, path);
        lock(&FOCUS).as_ref().map(|f| f.open.contains(b.as_str()) || f.visible.contains_key(b.as_str()))
    })
}

/// The place number (1 to 7) a photo's work stands in now, for the wait roll-up's `by_place` (#1016: a thumbnail's wait carried none, so every one counted as 0); 0 when
/// the page has not reported yet or there is no photo. The photo's collection is not known at a permit, so a photo that is not in front, in view, next
/// or named by an assistant counts as place 6 (places 5 and 6 are not told apart there). Allocation-free: it is read on the hot path of every thumbnail request.
pub fn photo_place_number(path: Option<&str>) -> u8 {
    path.and_then(|p| shadow_place("photo", p, "")).map_or(0, |pl| pl.number())
}

/// What A1's place function (storylight_metrics::place) says about a piece of work now, for the shadow log (#985): computed from the
/// page's last report, never acted on. `subject_kind` is as `sched_wait::Wait` names it ("photo", "stack", "collection", "none"); a photo
/// or a stack job's `subject` is its photo's canonical key. What the page does not report yet (visible waits, the next photo) and the
/// assistant's outstanding calls are the later parts of A2. `None` before the page has reported anything.
pub fn shadow_place(subject_kind: &str, subject: &str, collection: &str) -> Option<storylight_metrics::place::Place> {
    lock(&FOCUS).as_ref().map(|f| shadow_place_in(f, subject_kind, subject, collection))
}

fn shadow_place_in(f: &Focus, subject_kind: &str, subject: &str, collection: &str) -> storylight_metrics::place::Place {
    use storylight_metrics::place::{place_from, Facts};
    // Allocation-free: borrowed lookups only (on the pop path of every job, #985). The subject is a canonical key already; the collection
    // is compared in place with `canon_eq`, the photo through the thread's key buffer.
    let mut facts = Facts::default();
    let open_collection = f.collection.as_deref();
    match subject_kind {
        "photo" | "stack" => {
            facts.has_subject = !subject.is_empty() || !collection.is_empty();
            if !subject.is_empty() {
                KEY_BUF.with(|b| {
                    let mut b = b.borrow_mut();
                    canon_into(&mut b, subject);
                    let open = f.open.contains(b.as_str());
                    facts.now = (open && f.develop) || f.waiting.contains(b.as_str()); // the photo in front, or one the page shows a hole for
                    facts.on_screen = open || f.visible.contains_key(b.as_str());
                    facts.assistant_call = crate::mcp_calls::waits_on(b.as_str(), collection); // an assistant's outstanding call names it (place 4)
                });
            }
            facts.this_collection = !collection.is_empty() && open_collection.is_some_and(|c| canon_eq(collection, c));
        }
        "collection" => {
            facts.has_subject = !subject.is_empty();
            facts.this_collection = !subject.is_empty() && open_collection.is_some_and(|c| canon_eq(subject, c));
            facts.assistant_call = !subject.is_empty() && crate::mcp_calls::waits_on("", subject);
        }
        _ => {}
    }
    place_from(&facts)
}

/// Whether `raw` is `canonical` once canonicalised ([`canon_into`]'s rules: forward slashes, ASCII lower case, no trailing separator),
/// without building the canonical form.
pub(crate) fn canon_eq(raw: &str, canonical: &str) -> bool {
    let mut end = raw.len();
    while end > 0 && matches!(raw.as_bytes()[end - 1], b'/' | b'\\') {
        end -= 1;
    }
    raw[..end].chars().map(|c| if c == '\\' { '/' } else { c.to_ascii_lowercase() }).eq(canonical.chars())
}

/// Where a request for a permit stands now, from the page's last report (#987): the place and the order within it, for the ranked gates
/// (`ranked_gate`), read each time a permit frees. The photo in Develop, or one the page shows a hole for, is Now; the open stack's frames
/// are on screen first (order 0), then the tiles in view in tile order (1 and up); the rest of the open collection; everything else. A request
/// that names no photo, and every request before the page has reported anything, rank alike, so they go in arrival order. Allocation-free:
/// borrowed lookups on the thread's key buffer.
pub fn permit_rank(photo: Option<&str>) -> (storylight_metrics::place::Place, u64) {
    use storylight_metrics::place::Place;
    let Some(photo) = photo.filter(|p| !p.is_empty()) else { return (Place::Upkeep, u64::MAX) };
    let guard = lock(&FOCUS);
    let Some(f) = guard.as_ref() else { return (Place::Upkeep, u64::MAX) };
    KEY_BUF.with(|b| {
        let mut b = b.borrow_mut();
        canon_into(&mut b, photo);
        let k = b.as_str();
        let in_open = f.collection.as_deref().is_some_and(|c| k.len() > c.len() && k.starts_with(c) && k.as_bytes()[c.len()] == b'/');
        ladder(f, k, "", in_open, false)
    })
}

/// The one ladder (#986 A3-1): where the photo with canonical key `k` (in `collection`) stands by the page's last report, as A1's place function
/// reads it, and the step within the place (the on-screen order, the next-photo step; `u64::MAX` where the place has no order of its own). The
/// ranked permits ([`permit_rank`]) and the work queue's order ([`rank_in`] on) both read it. `in_open`: the photo is in the open collection.
/// `assistant`: ask whether an outstanding assistant call names the photo or its collection (place 4; the permits do not use it yet).
/// Allocation-free.
fn ladder(f: &Focus, k: &str, collection: &str, in_open: bool, assistant: bool) -> (storylight_metrics::place::Place, u64) {
    use storylight_metrics::place::{place_from, Facts, Place};
    let open = f.open.contains(k);
    let front = f.front.as_deref() == Some(k);
    let tile = f.visible.get(k).copied();
    let step = f.next.get(k).copied();
    let facts = Facts {
        now: front || f.waiting.contains(k) || (f.develop && open),
        on_screen: open || tile.is_some(),
        next: step.is_some(),
        assistant_call: assistant && crate::mcp_calls::waits_on(k, collection),
        this_collection: in_open,
        has_subject: true,
    };
    let place = place_from(&facts);
    let order = match place {
        Place::Now if front => storylight_metrics::place::FRONT_ORDER,
        Place::Now => storylight_metrics::place::FRONT_ORDER + 1,
        Place::OnScreen if open => 0,
        Place::OnScreen => 1 + tile.unwrap_or(0),
        Place::Next => step.unwrap_or(0),
        _ => u64::MAX,
    };
    (place, order)
}

/// An assistant's call that names a subject began or ended: its photos move to or from place 4 (#986 A3-1). A no-op when the queue has not started.
pub fn assistant_calls_changed() {
    if let Some(rt) = RUNTIME.get() {
        rt.queue.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
    }
}

/// The OS thread priority a job runs at (#986 A3-5, §11.4 Tech Lead ruling): what its place gets. #1002 measured that at the lowest priority
/// a FREE kind starves at red (thumbnails 15/s against 112/s at normal) while at normal one costs the frame about +16 ms at p99.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Priority {
    Normal,
    BelowNormal,
    Lowest,
}

/// The priority table (Tech Lead, §11.4, ruling 3843), one line per place: places 1 and 2 normal, places 3 to 7 the lowest, as the workers are
/// today. Place 2 is capped by `AT_MOST_RAISED` below.
const PRIORITY_OF_PLACE: [Priority; 7] = [
    Priority::Normal,      // 1 Now
    Priority::Normal,      // 2 OnScreen (at most 2 at a time, see AT_MOST_RAISED)
    Priority::Lowest,      // 3 Next
    Priority::Lowest,      // 4 AssistantCall
    Priority::Lowest,      // 5 ThisCollection
    Priority::Lowest,      // 6 Elsewhere
    Priority::Lowest,      // 7 Upkeep
];

/// How many jobs of one place may run above the lowest at once (Tech Lead 3843: #1002 measured 2 place-2 jobs at normal at +7.6/+4.3 ms frame p99,
/// 5 at +19/+26 ms). A job over the cap runs at the lowest. `None`: no cap.
const AT_MOST_RAISED: [Option<usize>; 7] = [None, Some(2), None, None, None, None, None];

/// How many jobs of each place hold a raised priority right now.
struct Raised([std::sync::atomic::AtomicUsize; 7]);

impl Raised {
    const fn new() -> Raised {
        use std::sync::atomic::AtomicUsize as A;
        Raised([A::new(0), A::new(0), A::new(0), A::new(0), A::new(0), A::new(0), A::new(0)])
    }
}

static RAISED: Raised = Raised::new();

fn priority_for(place: storylight_metrics::place::Place) -> Priority {
    PRIORITY_OF_PLACE[place.number() as usize - 1]
}

/// The place a queued job stands in now, for its priority: the one ladder, assistant calls included. `Upkeep` (the lowest) before the page has
/// reported anything or for a job with no photo.
fn job_place(photo: &str, collection: &str) -> storylight_metrics::place::Place {
    if photo.is_empty() {
        return storylight_metrics::place::Place::Upkeep;
    }
    fill_place(photo, collection)
}

/// A worker thread at a raised priority for one job: dropped (the job ended, or panicked) it returns the thread to the lowest, which is what a
/// work-queue worker is at between jobs, so a worker never carries a raised priority into the next job. It also frees its place's slot under the cap.
struct PriorityGuard<'a> {
    lowered_on_drop: bool,
    slot: Option<&'a std::sync::atomic::AtomicUsize>,
    priority: Priority,
}

impl PriorityGuard<'static> {
    fn set(p: Priority) -> PriorityGuard<'static> {
        PriorityGuard::raise(p, None)
    }
}

impl<'a> PriorityGuard<'a> {
    fn raise(p: Priority, slot: Option<&'a std::sync::atomic::AtomicUsize>) -> PriorityGuard<'a> {
        match p {
            Priority::Normal => storylight_pipeline::restore_current_thread_priority(),
            Priority::BelowNormal => lib::lower_current_thread_priority(),
            Priority::Lowest => {}
        }
        PriorityGuard { lowered_on_drop: p != Priority::Lowest, slot, priority: p }
    }

    /// The guard of a job in `place`: its table priority, unless the place's cap is full, then the lowest.
    fn for_place(place: storylight_metrics::place::Place, raised: &'a Raised) -> PriorityGuard<'a> {
        use std::sync::atomic::Ordering::SeqCst;
        let index = place.number() as usize - 1;
        let wanted = priority_for(place);
        if wanted == Priority::Lowest {
            return PriorityGuard::raise(wanted, None);
        }
        let count = &raised.0[index];
        let Some(cap) = AT_MOST_RAISED[index] else { return PriorityGuard::raise(wanted, None) };
        match count.fetch_update(SeqCst, SeqCst, |n| (n < cap).then_some(n + 1)) {
            Ok(_) => PriorityGuard::raise(wanted, Some(count)),
            Err(_) => PriorityGuard::raise(Priority::Lowest, None),
        }
    }
}

impl Drop for PriorityGuard<'_> {
    fn drop(&mut self) {
        if self.lowered_on_drop {
            lib::lowest_current_thread_priority();
        }
        if let Some(count) = self.slot {
            count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// The priority guard of a job: the thread priority of its place, for as long as the job runs.
fn guard_for_job<'a>(photo: &str, collection: &str, raised: &'a Raised) -> PriorityGuard<'a> {
    PriorityGuard::for_place(job_place(photo, collection), raised)
}

/// Whether the collection at `path` is the one the user is looking at. `None` before the page has reported anything.
pub fn collection_on_screen(path: &str) -> Option<bool> {
    let key = canon(path);
    lock(&FOCUS).as_ref().map(|f| f.collection.as_deref() == Some(key.as_str()))
}

/// Take the focus from an `attention/set` payload. `open` (a list of paths) names
/// the open stack, `visible` the frames of the stacks on screen, `collection` the
/// collection being looked at; a Develop message names its photo and leaves the
/// collection as it was; a message for the home screen clears the collection. A
/// message with none of these clears the open stack. Returns whether it changed.
/// For tests in other modules that need a screen: the lock every test that sets the focus takes, and the page's report as the one place it is set.
#[cfg(test)]
pub(crate) static FOCUS_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) fn set_focus_for_test(payload: &serde_json::Value) {
    set_focus(payload);
}

fn set_focus(payload: &serde_json::Value) -> bool {
    let list = |a: &serde_json::Value| -> Vec<String> {
        a.as_array().map(|v| v.iter().filter_map(|p| p.as_str()).map(canon).collect()).unwrap_or_default()
    };
    let screen = payload.get("screen").and_then(|s| s.as_str());
    let open: HashSet<String> = match (payload.get("open"), screen, payload.get("current").and_then(|c| c.as_str())) {
        (Some(l), _, _) => list(l).into_iter().collect(),
        (None, Some("develop"), Some(current)) => HashSet::from([canon(current)]),
        _ => HashSet::new(),
    };
    let visible: HashMap<String, u64> = payload.get("visible").map(|l| list(l)).unwrap_or_default().into_iter().zip(0u64..).collect();
    let mut focus = lock(&FOCUS);
    let collection = match payload.get("collection") {
        Some(c) => c.as_str().map(canon),
        None if screen == Some("home") => None,
        None => focus.as_ref().and_then(|f| f.collection.clone()),
    };
    let waiting = focus.as_ref().map(|f| f.waiting.clone()).unwrap_or_default();
    let front = focus.as_ref().and_then(|f| f.front.clone());
    let mut around = HashMap::new();
    if matches!(screen, Some("develop") | Some("stack")) {
        let seq = payload.get("sequence").map(|l| list(l)).unwrap_or_default();
        if let Some(i) = payload.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).filter(|i| *i < seq.len()) {
            for (step, k) in storylight_metrics::place::around(i, seq.len()).into_iter().enumerate() {
                around.entry(seq[k].clone()).or_insert(step as u64);
            }
        }
    }
    let next = Focus { open, visible, collection, develop: screen == Some("develop"), waiting, front, next: around };
    let changed = focus.as_ref().map_or(true, |f| *f != next);
    *focus = Some(next);
    changed
}

/// Take the page's visible waits from an `attention/waiting` payload (`paths`: the photos it shows a hole for). Returns whether they changed.
fn set_waiting(payload: &serde_json::Value) -> bool {
    let waiting: HashSet<String> = payload.get("paths").and_then(|a| a.as_array()).map(|v| v.iter().filter_map(|p| p.as_str()).map(canon).collect()).unwrap_or_default();
    let mut focus = lock(&FOCUS);
    let f = focus.get_or_insert_with(Focus::default);
    let front = payload.get("front").and_then(|p| p.as_str()).map(canon);
    let changed = f.waiting != waiting || f.front != front;
    f.waiting = waiting;
    f.front = front;
    changed
}

/// Where a photo's job stands now: `Open` when the user is on it; `Visible` (in
/// tile order) when its stack is on screen; `Background` when it belongs to a
/// collection the user has left (it continues, never cancelled, but behind
/// everything of the collection being looked at); else the lane its pass starts
/// in (`base`) in the order it was queued (`order`).
fn rank(photo: &str, collection: &str, base: Lane, order: u64, want: Want) -> (Lane, u64) {
    let focus = lock(&FOCUS);
    let world = world_now();
    rank_in(focus.as_ref(), photo, collection, base, order, (&want, &world))
}

/// The gates' view of the machine now (A1's `World`): the processor's band (the one the chores follow), the splash, a nearly full disk. Nothing
/// else reads yet (the graphics card and the disk have no band; a collection's pause is the queue's own hold).
fn world_now() -> storylight_metrics::place::World {
    use storylight_metrics::place::{Bands, World};
    World {
        bands: Bands { cpu: tasks::band_for(tasks::Resource::IndexCpu), ..Bands::default() },
        splash_up: crate::splash::is_up(),
        disk_nearly_full: tasks::disk_full(),
        ..World::default()
    }
}

/// What the gates know of each want of a job (#986 A3-2): the cost class of the work a want asks, per resource, from the cost harness (#980,
/// #980's slice 5 notes; red not yet measured: #1002). One line per want, so a number from #1002 moves a kind with one line.
/// `None`: nobody has measured it, and a kind like that keeps today's gate (the processor at red alone). Stack scoring (`sharp`) is
/// unclassified on purpose (§11.4: bimodal in the run); exif is not queue work. Trained denoise takes its permit per strip, not a queue slot.
fn weights_of(which: &str) -> Option<storylight_metrics::place::Weights> {
    use storylight_metrics::place::{Class::Free, Weights};
    let free = Some(Weights { cpu: Some(Free), disk: Some(Free), ..Weights::default() });
    match which {
        "signature" => free, // fingerprint: FREE (#980)
        "exif" => free,      // FREE (#980)
        _ => None,           // sharp (stack scoring), stats, blown, subjects, raw_blown: unclassified, today's gate
    }
}

/// The kind a job is for the gates: the worst of its wants' classes per resource, or unmeasured when any want it carries is. A job measures
/// its photo once for every want it carries, so it runs only as freely as its least-measured want allows.
fn kind_of(want: &Want) -> storylight_metrics::place::Kind {
    use storylight_metrics::place::{Class, Kind, Weights};
    let carried: Vec<&str> = [
        (want.signature, "signature"),
        (want.exif, "exif"),
        (want.sharp, "sharp"),
        (want.stats, "stats"),
        (want.blown, "blown"),
        (want.subjects, "subjects"),
        (want.raw_blown, "raw_blown"),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
    .collect();
    let mut all = Weights::default();
    for name in &carried {
        let Some(w) = weights_of(name) else { return Kind::default() };
        let worst = |a: Option<Class>, b: Option<Class>| match (a, b) {
            (Some(Class::Heavy), _) | (_, Some(Class::Heavy)) => Some(Class::Heavy),
            (Some(Class::Light), _) | (_, Some(Class::Light)) => Some(Class::Light),
            (Some(c), None) | (None, Some(c)) => Some(c),
            (a, _) => a,
        };
        all = Weights { cpu: worst(all.cpu, w.cpu), gpu: worst(all.gpu, w.gpu), memory: worst(all.memory, w.memory), disk: worst(all.disk, w.disk) };
    }
    if carried.is_empty() {
        return Kind::default();
    }
    Kind { weights: all, holds_for_develop: false }
}

/// Jobs of tiles in view that the gates let run at red go in the `Open` lane behind the open stack's (#986 A3-2).
const RED_VISIBLE_ORDER: u64 = 1 << 40;
/// The open collection's own stacking at red (#1044): after every tile in view ([`RED_VISIBLE_ORDER`]), in the order it was queued.
const RED_COLLECTION_ORDER: u64 = 1 << 44;

/// Jobs of the next photos sort after every tile in view of the `Visible` lane, and those an assistant waits on after those (#986 A3-1).
const NEXT_ORDER: u64 = 1 << 24;
const ASSISTANT_ORDER: u64 = 1 << 28;

/// What is outstanding for one photo, for the card on the gold dot (#1032): `{ items: [{ kind, state: "queued" | "running" }], held: null | "health" | "place" }`.
/// Read on hover only. The kinds are the queue's wants and the render fill's picture; `held` says why the queued part waits: "health" while a lane
/// limit of the machine's state holds it, "place" while photos better placed (on screen) are served first.
pub fn pending_for(path: &str) -> serde_json::Value {
    let p = RUNTIME.get().and_then(|rt| rt.queue.pending_for(&canon(path)));
    // The search embedding is made by the photo's analysis pass (the `subjects` want measures the whole record): it is outstanding while that pass
    // is, and only if the Words model is installed and the stored record has no current embedding. The record is read only then (one small file).
    let analysing = p.is_some_and(|p| p.queued.is_some_and(|w| w.subjects) || p.running.is_some_and(|w| w.subjects));
    let embedding_needed = analysing && lib::clip_embedding_needed(std::path::Path::new(path));
    let mut answer = pending_json(p, crate::fill::queued(path), embedding_needed, crate::auto_pending::is_pending(path));
    if crate::fill::timed_out(path) {
        answer["held"] = "timeout".into(); // its picture's draw was given up on (#1165)
    }
    answer
}

/// The answer's JSON from what the queue holds for the photo, whether the render fill has its picture to draw, whether its search embedding is still
/// to be made by its analysis pass, and whether an Auto-on-import task still has Auto settings coming for it (pure, for the tests).
fn pending_json(p: Option<lib::work::Pending>, picture_queued: bool, embedding_needed: bool, auto_coming: bool) -> serde_json::Value {
    let mut items = Vec::new();
    let mut item = |kind: &str, state: &str| items.push(serde_json::json!({ "kind": kind, "state": state }));
    if picture_queued {
        item("picture", "queued");
    }
    if let Some(p) = p {
        let flags = |w: Want| [("exif", w.exif), ("sharp", w.sharp), ("stats", w.stats), ("clipping", w.blown || w.raw_blown), ("subjects", w.subjects), ("signature", w.signature)];
        let (q, r) = (flags(p.queued.unwrap_or_default()), flags(p.running.unwrap_or_default()));
        for i in 0..q.len() {
            if r[i].1 {
                item(q[i].0, "running");
            } else if q[i].1 {
                item(q[i].0, "queued");
            }
            // the embedding is made by the same pass as the faces and people: it has that pass's state
            if q[i].0 == "subjects" && embedding_needed && (r[i].1 || q[i].1) {
                item("embedding", if r[i].1 { "running" } else { "queued" });
            }
        }
    }
    // Auto settings are put on every photo as one change at the end of the import's pass: until then it is waiting, never running
    if auto_coming {
        item("auto", "queued");
    }
    let waiting = items.iter().any(|i| i["state"] == "queued");
    let held = match p {
        Some(p) if waiting && p.held == Some("health") => Some("health"),
        Some(p) if waiting && p.behind => Some("place"),
        _ => None,
    };
    serde_json::json!({ "items": items, "held": held })
}

/// Whether a job is only the fingerprint scan that stacking is made of (#1044): nothing else is wanted of the photo.
fn is_stacking_scan(want: &Want) -> bool {
    want.signature && !want.sharp && !want.stats && !want.blown && !want.subjects && !want.raw_blown && !want.exif
}

/// [`rank`] for a given focus: the place function decides (the one [`ladder`]): the photo in front or one the page shows a hole for is `Open`
/// (place 1); the open stack and the tiles in view (place 2); the photos around the one in front go behind the tiles in the `Visible` lane, in
/// their step order (place 3), then those an assistant's outstanding call names (place 4); the rest of the open collection in its pass's lane
/// (5); another collection in `Background` (6). It changes the ORDER only: the lanes the gates hold at red (`Open` runs, everything below
/// waits) are the same ones.
fn rank_in(f: Option<&Focus>, photo: &str, collection: &str, base: Lane, order: u64, ranked: (&Want, &storylight_metrics::place::World)) -> (Lane, u64) {
    use storylight_metrics::place::{gate, Gate, Place, Screen};
    let Some(f) = f else { return (base, order) };
    let key = canon(photo);
    let in_open = f.collection.as_ref().map_or(true, |c| *c == canon(collection));
    let (want, world) = ranked;
    match ladder(f, &key, collection, in_open, true) {
        (Place::Now, _) => (Lane::Open, order),
        (Place::OnScreen, 0) => (Lane::Open, order),
        // a tile merely in view: the Visible lane, unless the gates let its kind run now (a FREE kind at red, §11.4: the same answer the
        // lanes give at green) and then the user's own lane, which the red limit does not hold
        (Place::OnScreen, tile) if gate(Place::OnScreen, Screen::Visible, &kind_of(want), world) == Gate::Run && world.bands.cpu == storylight_metrics::Band::Red => {
            (Lane::Open, RED_VISIBLE_ORDER + tile - 1)
        }
        (Place::OnScreen, tile) => (Lane::Visible, tile - 1),
        (Place::Next, step) => (Lane::Visible, NEXT_ORDER + step),
        (Place::AssistantCall, _) => (Lane::Visible, ASSISTANT_ORDER + order),
        _ if !in_open => (Lane::Background, order),
        // The open collection's own stacking (#1044): the user opened it and is waiting for its tiles to gather, so at red it runs in the
        // user's lane, after the tiles in view (health holds background work only). Scoring and the rest still wait; a splash or a full
        // disk still holds it.
        _ if is_stacking_scan(want) && world.bands.cpu == storylight_metrics::Band::Red && !world.splash_up && !world.disk_nearly_full => {
            (Lane::Open, RED_COLLECTION_ORDER + order)
        }
        _ => (base, order),
    }
}

/// Where the render fill (fill.rs) puts a photo now: the open stack first, then the stacks on
/// screen in tile order, then the rest of the collection in `order`, and a collection the user
/// has left behind all of those. Read each time the fill picks, so a stack opened a moment ago
/// moves to the front.
pub fn render_rank(photo: &str, collection: &str, order: u64) -> (Lane, u64) {
    let focus = lock(&FOCUS);
    let world = world_now();
    let want = Want::default(); // nothing measured: no red lift for a draw (the fill's own gate is `fill::hold_fill_for`)
    rank_in(focus.as_ref(), photo, collection, Lane::Collection, order, (&want, &world))
}

/// The place a photo's draw stands in now (#986 A3-4), for the fill's gate: the one ladder, assistant calls included. `Upkeep` before the
/// page has reported anything.
pub fn fill_place(photo: &str, collection: &str) -> storylight_metrics::place::Place {
    let focus = lock(&FOCUS);
    let Some(f) = focus.as_ref() else { return storylight_metrics::place::Place::Upkeep };
    let key = canon(photo);
    let in_open = f.collection.as_ref().map_or(true, |c| *c == canon(collection));
    ladder(f, &key, collection, in_open, true).0
}

/// The lane a collection's queued work belongs in when the user is not on it: the
/// best of its passes' lanes (`Collection` for the quality and stats passes,
/// `Background` for the post-import analysis).
fn base_lane(collection: &str) -> Lane {
    let key = canon(collection);
    registry().iter().filter(|r| canon(r.collection()) == key).map(|r| r.lane()).min().unwrap_or(Lane::Collection)
}

// ------------------------------------------------------------------ the passes

/// One chore pass over a collection, while it runs. Each is fed every measured
/// photo of its collection and takes the ones it still wants.
trait Run: Send + Sync {
    fn kind(&self) -> &'static str;
    fn collection(&self) -> &str;
    fn task(&self) -> u64;
    /// The lane its jobs start in.
    fn lane(&self) -> Lane;
    /// Take `photo`'s measurement if this pass still wants that photo. Returns
    /// whether it was taken and whether the pass is now over.
    fn record(&self, photo: &str, m: &lib::Measured, env: &Env) -> (bool, bool);
    /// Whether it is a camera-data pass (#1004): its jobs read a photo's facts.
    fn wants_exif(&self) -> bool {
        false
    }
    /// Take `photo`'s camera facts (`None`: unreadable, which still counts as done): whether it was taken, whether the pass is over.
    fn record_exif(&self, _photo: &str, _facts: Option<storylight_ingest::capture::ExifFacts>) -> (bool, bool) {
        (false, false)
    }
    /// The pass is over (called once): store, announce, start what follows.
    fn complete(&self, env: &Env);
    /// Where its jobs sit in a lane, before the photo's place in the pass: the
    /// grouping scan goes ahead of every chore of its collection.
    fn order_base(&self) -> u64 {
        CHORE_ORDER
    }
    /// Whether it is a grouping scan: fed fingerprints, not measurements.
    fn wants_fingerprint(&self) -> bool {
        false
    }
    /// Take `photo`'s fingerprint (a scan): whether it was taken, whether the scan is over.
    fn record_fingerprint(&self, _photo: &str, _item: &Option<(lib::Frame, lib::Signature)>) -> (bool, bool) {
        (false, false)
    }
    /// A second pass of this kind and collection joins the one running (the
    /// chores), or runs beside it (each scan returns its own groupings).
    fn joins_the_running_one(&self) -> bool {
        true
    }
    /// How long the pass's task stays open after its last piece of work (#963): a chore that keeps finding a little work is ONE task, not a
    /// new one for each crumb. `None`: the task ends with the pass.
    fn linger(&self) -> Option<std::time::Duration> {
        None
    }
    /// The pass's body, for a pass that lingers.
    fn body(&self) -> Option<&Body> {
        None
    }
    /// More photos for the pass while its task is open: returns those that were new to it (the others were already its own).
    fn absorb(&self, _files: &[PathBuf]) -> Vec<PathBuf> {
        Vec::new()
    }
    /// The pass has run out of work and its task now lingers: store what is waiting.
    fn on_idle(&self) {}
}

/// Jobs of the chores sort after every scan job of the lane: grouping first.
const CHORE_ORDER: u64 = 1 << 32;
/// And a re-read of sizes (#1190) sorts after the chores.
const REREAD_ORDER: u64 = 2 << 32;

/// What every pass keeps: its task, the photos still to come, and the clock.
struct Body {
    collection: String,
    task: u64,
    active: Mutex<Option<tasks::Active>>,
    todo: Mutex<HashSet<String>>,
    label: String,
    started: Instant,
    /// When the pass ran out of work and its task began to linger (#963); `None` while it has some.
    idle_since: Mutex<Option<Instant>>,
}

impl Body {
    /// The pass has no work left: its task begins to linger. False when it already was.
    fn go_idle(&self) -> bool {
        let mut idle = lock(&self.idle_since);
        if idle.is_some() {
            return false;
        }
        *idle = Some(Instant::now());
        true
    }
    /// Work arrived: the task is open again.
    fn resume(&self) {
        *lock(&self.idle_since) = None;
    }
    /// How long the task has lingered; `None` when it has work.
    fn idle_for(&self) -> Option<std::time::Duration> {
        lock(&self.idle_since).map(|t| t.elapsed())
    }

    fn new(kind: &'static str, verb: &str, collection: &str, files: &[PathBuf]) -> Body {
        let label = crate::applog::base(collection).to_string();
        let active = tasks::Active::start(&tasks::Spec {
            kind,
            label: format!("{verb} {label}"),
            resource: tasks::Resource::IndexCpu,
            class: tasks::Class::Chore,
            total: files.len(),
            writes_disk: true,
        });
        Body {
            collection: collection.to_string(),
            task: active.id(),
            active: Mutex::new(Some(active)),
            todo: Mutex::new(files.iter().map(|p| p.to_string_lossy().into_owned()).collect()),
            label,
            started: Instant::now(),
            idle_since: Mutex::new(None),
        }
    }

    /// Take `photo` off the list; returns whether it was on it, and whether the
    /// list is now empty.
    fn take(&self, photo: &str) -> (bool, bool) {
        let mut todo = lock(&self.todo);
        let was = todo.remove(photo);
        (was, todo.is_empty())
    }

    fn done_count(&self, total: usize) -> usize {
        total.saturating_sub(lock(&self.todo).len())
    }

    /// End the task as done; false if it already ended.
    fn end(&self) -> bool {
        match lock(&self.active).take() {
            Some(active) => {
                active.finish("done");
                true
            }
            None => false,
        }
    }

    fn ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }
}

static RUNS: Mutex<Vec<Arc<dyn Run>>> = Mutex::new(Vec::new());

fn registry() -> MutexGuard<'static, Vec<Arc<dyn Run>>> {
    lock(&RUNS)
}

/// Register `run` and queue a job per file, or return the task of the pass of the
/// same kind already running for the collection.
fn launch(queue: &WorkQueue, run: Arc<dyn Run>, files: &[PathBuf]) -> u64 {
    let key = canon(run.collection());
    {
        let mut all = registry();
        if run.joins_the_running_one() {
            if let Some(other) = all.iter().find(|r| r.kind() == run.kind() && canon(r.collection()) == key) {
                return other.task(); // that pass is the one
            }
        }
        all.push(run.clone());
    }
    crate::applog::proc(&format!("{} pass START: {} ({} frames, queued)", run.kind(), crate::applog::base(run.collection()), files.len()));
    if files.is_empty() {
        finish(&run, &Env::real());
        return run.task();
    }
    queue_jobs(queue, &run, files);
    run.task()
}

/// A job a file for `run`, in the lanes its photos rank into.
fn queue_jobs(queue: &WorkQueue, run: &Arc<dyn Run>, files: &[PathBuf]) {
    let want = if run.wants_fingerprint() {
        Want { signature: true, ..Default::default() }
    } else if run.wants_exif() {
        Want { exif: true, ..Default::default() }
    } else {
        Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() }
    };
    let base = run.lane();
    for (i, p) in files.iter().enumerate() {
        let photo = p.to_string_lossy().into_owned();
        let (lane, order) = rank(&photo, run.collection(), base, run.order_base() + i as u64, want);
        queue.push(Job { lane, photo, collection: run.collection().to_string(), want, order });
    }
}

/// More work for the pass of `kind` on `collection` that is still open or lingering (#963): its new photos are queued and join its task, whose
/// total grows. The task of the pass, or `None` when there is no such pass (a user's action is never a chore's pass, so it never joins one).
fn join_running(queue: &WorkQueue, kind: &str, collection: &str, files: &[PathBuf]) -> Option<u64> {
    let key = canon(collection);
    let (run, new) = {
        // The registry is held only to find the pass and take the photos into it (and to wake it, so the linger timer sees work and a pass that
        // is ending is not joined). It is let go BEFORE the queue's lock is taken, as `launch` does: `reprioritise` holds the queue's lock and
        // its rank closure takes the registry (`base_lane`), so holding the registry here while queueing could freeze the queue for good (#1037).
        let all = registry();
        let run = all.iter().find(|r| r.kind() == kind && r.linger().is_some() && canon(r.collection()) == key)?.clone();
        let new = run.absorb(files);
        if !new.is_empty() {
            if let Some(body) = run.body() {
                body.resume();
            }
        }
        (run, new)
    };
    if !new.is_empty() {
        queue_jobs(queue, &run, &new);
    }
    Some(run.task())
}

fn finish(run: &Arc<dyn Run>, env: &Env) {
    if let (Some(linger), Some(body)) = (run.linger(), run.body()) {
        if !linger.is_zero() {
            // the pass is out of work, and its task stays open for a linger (#963): work that arrives meanwhile joins it
            if body.go_idle() {
                run.on_idle();
                let run = run.clone();
                let _ = crate::spawn::spawn_named("storylight-linger", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
                    let mut wait = linger;
                    loop {
                        std::thread::sleep(wait);
                        let all = registry();
                        match run.body().and_then(|b| b.idle_for()) {
                            None => return, // work came: the task is open again, and the pass's next finish starts its own timer
                            Some(idle) if idle < linger => wait = linger - idle,
                            Some(_) => {
                                // leave the registry under the same lock a joining photo takes, so none joins a pass that is ending
                                let mut all = all;
                                let task = run.task();
                                let Some(i) = all.iter().position(|r| r.task() == task) else { return };
                                all.remove(i);
                                drop(all);
                                run.complete(&Env::real());
                                return;
                            }
                        }
                    }
                });
            }
            return;
        }
    }
    end_pass(run, env);
}

fn end_pass(run: &Arc<dyn Run>, env: &Env) {
    let task = run.task();
    let mut all = registry();
    let Some(i) = all.iter().position(|r| r.task() == task) else { return }; // finished by another worker
    all.remove(i);
    drop(all);
    run.complete(env);
}

// ---- the camera-data pass (#1004)

/// Rows of camera data stored in one transaction (the rest when the pass ends).
const EXIF_BATCH: usize = 50;

/// One camera-data pass of a collection on the place function: a job per photo (`Want.exif`), so the photos on screen get theirs first.
/// Facts are held and stored in batches of [`EXIF_BATCH`]; `after` runs once at the end (the work the pass did at its end), and `done`
/// carries how many photos were read.
struct ExifRun {
    /// Every photo of the pass already had a size: it is being read again (#1190).
    reread: bool,
    collection: String,
    task: u64,
    state: Mutex<ExifState>,
    store: Box<dyn Fn(Vec<(String, storylight_ingest::capture::ExifFacts)>) + Send + Sync>,
    after: Box<dyn Fn() + Send + Sync>,
    done: Mutex<Option<tokio::sync::oneshot::Sender<usize>>>,
}

struct ExifState {
    total: usize,
    todo: HashSet<String>,
    held: Vec<(String, storylight_ingest::capture::ExifFacts)>,
    read: usize,
}

impl Run for ExifRun {
    fn kind(&self) -> &'static str {
        "exif"
    }
    fn collection(&self) -> &str {
        &self.collection
    }
    fn task(&self) -> u64 {
        self.task
    }
    fn lane(&self) -> Lane {
        Lane::Collection
    }
    fn wants_exif(&self) -> bool {
        true
    }
    /// A pass that only re-reads photos that already have a size (#1190) goes behind every other chore of its collection: nothing waits
    /// for it, so it never holds a scan or a measurement up. A photo on screen still has its header read early.
    fn order_base(&self) -> u64 {
        if self.reread { REREAD_ORDER } else { CHORE_ORDER }
    }
    fn record(&self, _photo: &str, _m: &lib::Measured, _env: &Env) -> (bool, bool) {
        (false, false)
    }
    fn record_exif(&self, photo: &str, facts: Option<storylight_ingest::capture::ExifFacts>) -> (bool, bool) {
        let (was, over, batch) = {
            let mut st = lock(&self.state);
            let was = st.todo.remove(photo);
            if was {
                if let Some(f) = facts {
                    st.held.push((photo.to_string(), f));
                    st.read += 1;
                }
            }
            let batch = (st.held.len() >= EXIF_BATCH).then(|| std::mem::take(&mut st.held));
            if was && st.todo.len() % 10 == 0 {
                tasks::progress(self.task, st.total - st.todo.len());
            }
            (was, st.todo.is_empty(), batch)
        };
        if let Some(rows) = batch {
            (self.store)(rows);
        }
        (was, was && over)
    }
    fn complete(&self, _env: &Env) {
        let (rows, read) = {
            let mut st = lock(&self.state);
            (std::mem::take(&mut st.held), st.read)
        };
        if !rows.is_empty() {
            (self.store)(rows);
        }
        (self.after)();
        if let Some(tx) = lock(&self.done).take() {
            let _ = tx.send(read);
        }
    }
}

/// Queue a camera-data job for each of `files` and say how many were read when the last is in (#1004, only with the ranked switch on).
/// `store` takes the facts in batches; `after` runs once at the end. The task is `task` (its row in the Tasks panel).
pub fn start_exif(
    collection: &str,
    files: &[PathBuf],
    task: u64,
    reread: bool,
    store: Box<dyn Fn(Vec<(String, storylight_ingest::capture::ExifFacts)>) + Send + Sync>,
    after: Box<dyn Fn() + Send + Sync>,
) -> tokio::sync::oneshot::Receiver<usize> {
    begin_exif(&runtime().queue, collection, files, task, reread, store, after)
}

fn begin_exif(
    queue: &WorkQueue,
    collection: &str,
    files: &[PathBuf],
    task: u64,
    reread: bool,
    store: Box<dyn Fn(Vec<(String, storylight_ingest::capture::ExifFacts)>) + Send + Sync>,
    after: Box<dyn Fn() + Send + Sync>,
) -> tokio::sync::oneshot::Receiver<usize> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let run = Arc::new(ExifRun {
        collection: collection.to_string(),
        task,
        reread,
        state: Mutex::new(ExifState { total: files.len(), todo: files.iter().map(|p| p.to_string_lossy().into_owned()).collect(), held: Vec::new(), read: 0 }),
        store,
        after,
        done: Mutex::new(Some(tx)),
    });
    launch(queue, run, files);
    rx
}

// ---- the quality pass

struct QualityRun {
    body: Body,
    pass: Mutex<lib::QualityPass>,
    total: usize,
    /// What follows the pass: the raw check, for the app.
    after: Box<dyn Fn() + Send + Sync>,
    /// The scores waiting to be sent to the window, and when the last send was (#945: a 4,097-photo pass sent 2,443 `quality/ranked` messages in
    /// 43 s, each one a repaint in the page, and the page stopped answering).
    outbox: Mutex<ScoreOutbox>,
}

/// The least time between two `quality/ranked` messages of one pass (the same gate as the task list's, `coalesce.rs`): the scores that arrive
/// meanwhile go out together in the next one.
const SCORES_EVERY_MS: u64 = 250;

/// Scores gathered for the window: merged by frame name, handed out when the gate lets one through.
struct ScoreOutbox {
    held: serde_json::Map<String, serde_json::Value>,
    gate: crate::coalesce::Coalescer,
}

impl Default for ScoreOutbox {
    fn default() -> Self {
        ScoreOutbox { held: serde_json::Map::new(), gate: crate::coalesce::Coalescer::new(SCORES_EVERY_MS) }
    }
}

impl ScoreOutbox {
    /// Add `ready` at `now_ms`; the merged scores to send now, or `None` when the gate is shut (they wait for the next call or [`Self::flush`]).
    fn add(&mut self, ready: serde_json::Map<String, serde_json::Value>, now_ms: u64) -> Option<serde_json::Map<String, serde_json::Value>> {
        self.held.extend(ready);
        if self.held.is_empty() || self.gate.step(now_ms, false) != crate::coalesce::Step::Send {
            return None;
        }
        self.gate.sent_at(now_ms);
        Some(std::mem::take(&mut self.held))
    }
    /// Whatever is waiting, now (the pass is over).
    fn flush(&mut self) -> Option<serde_json::Map<String, serde_json::Value>> {
        (!self.held.is_empty()).then(|| std::mem::take(&mut self.held))
    }
}

impl Run for QualityRun {
    fn kind(&self) -> &'static str {
        "sharpness"
    }
    fn collection(&self) -> &str {
        &self.body.collection
    }
    fn task(&self) -> u64 {
        self.body.task
    }
    fn lane(&self) -> Lane {
        Lane::Collection
    }
    fn record(&self, photo: &str, m: &lib::Measured, env: &Env) -> (bool, bool) {
        let (was, _) = self.body.take(photo);
        if !was {
            return (false, false);
        }
        let name = Path::new(photo).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Recorded and published under one lock, and "over" decided by the pass
        // itself under that lock: the worker that records the last frame comes after
        // every other worker's publish, so `done` is the last message.
        let mut pass = lock(&self.pass);
        let ready = pass.record(&name, m.clone());
        tasks::progress(self.body.task, self.body.done_count(self.total));
        // sent at most four times a second, the scores of the meantime together (#945); `complete` sends what is left
        let ready = match serde_json::to_value(&ready) {
            Ok(serde_json::Value::Object(o)) => o,
            _ => serde_json::Map::new(),
        };
        let send = lock(&self.outbox).add(ready, crate::coalesce::now_ms());
        if let Some(frames) = send {
            (env.publish)("quality/ranked", serde_json::json!({ "collection": self.body.collection, "frames": frames }));
        }
        let over = pass.is_done();
        (true, over)
    }
    fn complete(&self, env: &Env) {
        if !self.body.end() {
            return;
        }
        let per_frame = if self.total > 0 { self.body.ms() / self.total as f64 } else { 0.0 };
        crate::applog::proc(&format!(
            "sharpness pass DONE: {} - {} frames in {:.0} ms ({per_frame:.1} ms/frame)",
            self.body.label,
            self.total,
            self.body.ms()
        ));
        crate::applog::perf(&format!("sharpness {}", self.body.label), per_frame, 40.0);
        if let Some(frames) = lock(&self.outbox).flush() {
            (env.publish)("quality/ranked", serde_json::json!({ "collection": self.body.collection, "frames": frames }));
        }
        (env.publish)("quality/ranked", serde_json::json!({ "collection": self.body.collection, "done": true }));
        (self.after)();
    }
}

/// Queue the quality pass for `collection` and return its task id. A pass already
/// running for it is the answer (its id), not a second pass. When it ends the raw
/// check starts, as the old pass did.
pub fn start_quality(catalog: Arc<Catalog>, collection: &str, stacks: Vec<Vec<lib::StackFrame>>, only: Option<HashSet<String>>) -> u64 {
    let path = collection.to_string();
    let after = Box::new(move || crate::library_cmds::spawn_raw_check(catalog.clone(), path.clone()));
    begin_quality_only(&runtime().queue, collection, stacks, only.as_ref(), after)
}

/// [`start_quality`] on a given queue, with what follows the pass given too.
fn begin_quality(queue: &WorkQueue, collection: &str, stacks: Vec<Vec<lib::StackFrame>>, after: Box<dyn Fn() + Send + Sync>) -> u64 {
    begin_quality_only(queue, collection, stacks, None, after)
}

/// [`begin_quality`] over only the stacks of the `only` frames (#994).
fn begin_quality_only(queue: &WorkQueue, collection: &str, stacks: Vec<Vec<lib::StackFrame>>, only: Option<&HashSet<String>>, after: Box<dyn Fn() + Send + Sync>) -> u64 {
    let (pass, files) = lib::QualityPass::new_only(collection, &stacks, only);
    let run = Arc::new(QualityRun { body: Body::new("sharpness", "Sharpness", collection, &files), pass: Mutex::new(pass), total: files.len(), after, outbox: Mutex::new(ScoreOutbox::default()) });
    launch(queue, run, &files)
}

// ---- the image-stats pass

type StatsRows = Vec<(String, lib::ImageStats)>;

/// The catalog sink (#45 B5): rows a pass has produced are stored in one short
/// transaction when `ROWS` of them have gathered or `EVERY` has passed since the
/// first, and what is left when the pass ends. A transaction of a whole
/// collection's rows held the catalog's one writer for 85 to 130 ms (1,800 rows,
/// `examples/writer_hold.rs`), and a flag press waited all that; batches of 200 hold it
/// about 13 ms, the longest press wait measured 10 ms.
///
/// And the writer is left free for `SINK_GAP` between two batches: its lock is not
/// fair, and a thread that stores again at once takes it again at once, so a flag
/// press would wait for every batch (measured: 95 to 265 ms, as bad as one
/// transaction). When the frames are already measured, rows arrive faster than
/// that and 200 can gather in well under 5 ms; the gap is explicit, not left to
/// the arrival rate.
const SINK_ROWS: usize = 200;
/// How long the stats task stays open after its last photo (#963): JW's 11-15 log had it start and end about 3,800 times, every ~0.5 s while he browsed.
const STATS_LINGER: std::time::Duration = std::time::Duration::from_secs(5);
const SINK_EVERY: std::time::Duration = std::time::Duration::from_millis(500);
const SINK_GAP: std::time::Duration = std::time::Duration::from_millis(5);

struct StatsRun {
    body: Body,
    /// The photos the pass has been given: grows as work joins it while its task is open (#963).
    total: std::sync::atomic::AtomicUsize,
    /// How long its task stays open after the last photo (#963); zero ends it with the pass.
    linger: std::time::Duration,
    /// Rows waiting for their transaction, and when the oldest arrived.
    pending: Mutex<(StatsRows, Option<Instant>)>,
    stored: std::sync::atomic::AtomicUsize,
    rows: usize,
    every: std::time::Duration,
    gap: std::time::Duration,
    /// When the last batch finished storing; held while one stores, so batches go
    /// one at a time with [`SINK_GAP`] between them.
    last_stored: Mutex<Option<Instant>>,
    /// Stores one batch (one catalog transaction).
    store: Box<dyn Fn(StatsRows) + Send + Sync>,
}

impl StatsRun {
    /// Store `batch`, outside the lock of the rows (the writer may be busy), after the
    /// gap since the last batch: the catalog's writer is free in between.
    fn flush(&self, batch: StatsRows) {
        if batch.is_empty() {
            return;
        }
        self.stored.fetch_add(batch.len(), std::sync::atomic::Ordering::SeqCst);
        let mut last = lock(&self.last_stored);
        if let Some(t) = *last {
            if let Some(wait) = self.gap.checked_sub(t.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        (self.store)(batch);
        *last = Some(Instant::now());
    }
}

impl Run for StatsRun {
    fn kind(&self) -> &'static str {
        "stats"
    }
    fn collection(&self) -> &str {
        &self.body.collection
    }
    fn task(&self) -> u64 {
        self.body.task
    }
    fn lane(&self) -> Lane {
        Lane::Collection
    }
    fn linger(&self) -> Option<std::time::Duration> {
        Some(self.linger)
    }
    fn body(&self) -> Option<&Body> {
        Some(&self.body)
    }
    fn absorb(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let mut todo = lock(&self.body.todo);
        let new: Vec<PathBuf> = files.iter().filter(|p| todo.insert(p.to_string_lossy().into_owned())).cloned().collect();
        drop(todo);
        if !new.is_empty() {
            let total = self.total.fetch_add(new.len(), std::sync::atomic::Ordering::SeqCst) + new.len();
            tasks::set_total(self.body.task, total);
        }
        new
    }
    fn on_idle(&self) {
        let rest = std::mem::take(&mut lock(&self.pending).0);
        self.flush(rest);
    }
    fn record(&self, photo: &str, m: &lib::Measured, _env: &Env) -> (bool, bool) {
        // The photo is taken off the list and its row put with the waiting rows under ONE hold of the rows' lock (#825): another worker
        // that takes the last photo sees the list empty, ends the pass and stores what waits, and that must include this row. With the
        // two steps apart, the row could arrive after the pass had stored its rest, and was never stored.
        let mut pending = lock(&self.pending);
        let (was, over) = self.body.take(photo);
        if !was {
            return (false, false);
        }
        let ready = m.stats().and_then(|s| {
            pending.0.push((storylight_ingest::pathkey::key_from_path(Path::new(photo)), *s));
            let first = *pending.1.get_or_insert_with(Instant::now);
            (pending.0.len() >= self.rows || first.elapsed() >= self.every).then(|| {
                pending.1 = None;
                std::mem::take(&mut pending.0)
            })
        });
        drop(pending);
        if let Some(batch) = ready {
            self.flush(batch);
        }
        tasks::progress(self.body.task, self.body.done_count(self.total.load(std::sync::atomic::Ordering::SeqCst)));
        (true, over)
    }
    fn complete(&self, _env: &Env) {
        if !self.body.end() {
            return;
        }
        let rest = std::mem::take(&mut lock(&self.pending).0);
        self.flush(rest);
        let n = self.stored.load(std::sync::atomic::Ordering::SeqCst);
        crate::applog::proc(&format!("image-stats pass DONE: {} - {n} new in {:.0} ms", self.body.label, self.body.ms()));
    }
}

/// Queue the image-stats pass for the media files of `collection` not in `skip`
/// (those whose stored stats are current); the rows are stored when it ends.
pub fn start_stats(catalog: Arc<Catalog>, collection: &str, skip: &HashSet<String>) -> u64 {
    let store = Box::new(move |rows: StatsRows| {
        let rows: Vec<storylight_catalog::StatsRow> = rows
            .into_iter()
            .filter_map(|(path, s)| serde_json::to_string(&s).ok().map(|stats_json| storylight_catalog::StatsRow { path, stats_json }))
            .collect();
        if !rows.is_empty() {
            if let Err(e) = catalog.set_stats_rows(&rows) {
                crate::applog::warn("proc", &format!("persist image stats failed: {e}"));
            }
        }
    });
    begin_stats(&runtime().queue, collection, skip, store)
}

fn begin_stats(queue: &WorkQueue, collection: &str, skip: &HashSet<String>, store: Box<dyn Fn(StatsRows) + Send + Sync>) -> u64 {
    begin_stats_batched(queue, collection, skip, store, SINK_ROWS, SINK_EVERY, SINK_GAP, STATS_LINGER)
}

/// [`begin_stats`] with the sink's two limits given, so a test can see each.
fn begin_stats_batched(
    queue: &WorkQueue,
    collection: &str,
    skip: &HashSet<String>,
    store: Box<dyn Fn(StatsRows) + Send + Sync>,
    rows: usize,
    every: std::time::Duration,
    gap: std::time::Duration,
    linger: std::time::Duration,
) -> u64 {
    let files = lib::media_files_under(collection, skip);
    // a pass of this collection that is open or lingering takes the new photos into its own task (#963)
    if let Some(task) = join_running(queue, "stats", collection, &files) {
        return task;
    }
    let run = Arc::new(StatsRun {
        body: Body::new("stats", "Analyzing photos", collection, &files),
        total: std::sync::atomic::AtomicUsize::new(files.len()),
        linger,
        pending: Mutex::new((Vec::new(), None)),
        stored: std::sync::atomic::AtomicUsize::new(0),
        rows,
        every,
        gap,
        last_stored: Mutex::new(None),
        store,
    });
    launch(queue, run, &files)
}

// ---- the subject merge's later pass (#1031)

/// Jobs of the subject merge sort below everything else of their lane: a frame measured only so two stacks can be compared waits for every photo anyone is looking at.
const BOUNDARY_ORDER: u64 = 1 << 48;

/// The frames the subject merge still needs boxes for: measured like any chore's frame (the record keeps what is measured), and when the last is in the merge is
/// worked out again (`then`, off the queue's thread of the window: a worker).
struct BoundaryRun {
    body: Body,
    total: usize,
    then: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Run for BoundaryRun {
    fn kind(&self) -> &'static str {
        "subject-merge"
    }
    fn collection(&self) -> &str {
        &self.body.collection
    }
    fn task(&self) -> u64 {
        self.body.task
    }
    fn lane(&self) -> Lane {
        Lane::Collection
    }
    fn order_base(&self) -> u64 {
        BOUNDARY_ORDER
    }
    fn joins_the_running_one(&self) -> bool {
        false
    }
    fn record(&self, photo: &str, _m: &lib::Measured, _env: &Env) -> (bool, bool) {
        let (was, over) = self.body.take(photo);
        tasks::progress(self.body.task, self.body.done_count(self.total));
        (was, was && over)
    }
    fn complete(&self, _env: &Env) {
        if !self.body.end() {
            return;
        }
        if let Some(then) = lock(&self.then).take() {
            then();
        }
    }
}

/// Measure `files` of `collection` at the lowest priority and run `then` when the last is in.
pub fn start_subject_merge(collection: &str, files: &[PathBuf], then: Box<dyn FnOnce() + Send>) -> u64 {
    let run = Arc::new(BoundaryRun { body: Body::new("subject-merge", "Joining stacks of", collection, files), total: files.len(), then: Mutex::new(Some(then)) });
    launch(&runtime().queue, run, files)
}

// ---- the post-import analysis

struct AnalysisRun {
    body: Body,
    /// The photos queued so far: fixed for a pass that listed its folder, growing while an import's
    /// files land ([`LandingAnalysis`]).
    total: std::sync::atomic::AtomicUsize,
    /// An import is still copying into the folder: more photos will be queued, so the pass is not over
    /// when the list runs empty.
    open: std::sync::atomic::AtomicBool,
    /// While the copy goes on only a few of an import's photos are on the queue at a time ([`Window`]).
    window: Mutex<Window>,
}

/// How many of the landed photos may be on the queue, or being measured, while the copy is still going.
/// The copy is what the person waits on, so the analysis gets only the idle moments. First measure (2026-10, a
/// cold source, the copy one file at a time, a shared machine): every landed photo queued at once copied 50 to 70%
/// slower, so the window was 2. Measured again once the copy runs three files at once (#288, #664, 2026-10-25;
/// landing_overlap_probe --cold --copy-threads 3, 40-file slices of a card, six runs a mode in rotated order): the
/// copy took 3978 ms with the analysis after it, 5041 ms at a window of 2 (three slow runs while other builds ran;
/// the clean ones equal) and 4084 ms uncapped, +2.7% over "after", inside the 5% bar, while every photo was measured
/// about 11% sooner than at 2. The window is 8, not unbounded: the one thing not measured is the interface staying
/// smooth while a big import is copied, so it stays bounded until JW has run one. If the interface stutters, it goes
/// back to 2. The rest follow the moment the copy ends.
const LANDING_WINDOW: usize = 8;

#[derive(Default)]
struct Window {
    queue: Option<WorkQueue>,
    /// Landed and not yet on the queue.
    waiting: std::collections::VecDeque<Job>,
    /// On the queue or being measured.
    outstanding: usize,
    cap: usize,
}

impl Window {
    /// Put waiting jobs on the queue while there is room under the cap.
    fn pump(&mut self) {
        let Some(queue) = self.queue.clone() else { return };
        while self.outstanding < self.cap {
            let Some(job) = self.waiting.pop_front() else { break };
            self.outstanding += 1;
            queue.push(job);
        }
    }
}

impl AnalysisRun {
    fn total(&self) -> usize {
        self.total.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Run for AnalysisRun {
    fn kind(&self) -> &'static str {
        "analysis"
    }
    fn collection(&self) -> &str {
        &self.body.collection
    }
    fn task(&self) -> u64 {
        self.body.task
    }
    fn lane(&self) -> Lane {
        Lane::Background
    }
    fn record(&self, photo: &str, _m: &lib::Measured, _env: &Env) -> (bool, bool) {
        let (was, over) = self.body.take(photo);
        if was {
            tasks::progress(self.body.task, self.body.done_count(self.total()));
            let mut w = lock(&self.window);
            w.outstanding = w.outstanding.saturating_sub(1);
            w.pump();
        }
        (was, was && over && !self.open.load(std::sync::atomic::Ordering::SeqCst))
    }
    fn complete(&self, _env: &Env) {
        if self.body.end() {
            crate::applog::proc(&format!("post-import analysis DONE: {} - {} frames in {:.0} ms", self.body.label, self.total(), self.body.ms()));
        }
    }
}

/// Queue the analysis of every frame of a folder at the `Background` lane: nothing the user is looking
/// at waits behind it. (An import's own pass is [`begin_landing_analysis`].)
#[cfg(test)]
fn begin_analysis(queue: &WorkQueue, collection: &str) -> u64 {
    let files = lib::media_files_under(collection, &HashSet::new());
    let run = Arc::new(AnalysisRun {
        body: Body::new("analysis", "Analyzing new photos", collection, &files),
        total: files.len().into(),
        open: false.into(),
        window: Default::default(),
    });
    launch(queue, run, &files)
}

/// The post-import analysis while the copy is still going (#226, #559 I2): each batch of landed
/// photos is queued at `Background` right after its rows are committed, while the bytes are still in
/// the OS file cache, instead of the whole folder after the copy ends. The copy stays first: the lane
/// is `Background`, so the health hold and every user-facing job go ahead of it. Cheap to clone; the
/// pass ends when the last clone is dropped or [`LandingAnalysis::end`] says the copy is over.
#[derive(Clone)]
pub struct LandingAnalysis(Arc<Landing>);

struct Landing {
    run: Arc<AnalysisRun>,
    /// Every photo queued so far, spelled canonically: what the end-of-copy listing leaves out.
    queued: Mutex<HashSet<String>>,
}

/// Begin the pass for `collection`, the folder an import is copying into.
pub fn begin_landing_analysis(collection: &str) -> LandingAnalysis {
    landing_on(&runtime().queue, collection)
}

fn landing_on(queue: &WorkQueue, collection: &str) -> LandingAnalysis {
    let run = Arc::new(AnalysisRun {
        body: Body::new("analysis", "Analyzing new photos", collection, &[]),
        total: 0.into(),
        open: true.into(),
        window: Mutex::new(Window { queue: Some(queue.clone()), cap: LANDING_WINDOW, ..Default::default() }),
    });
    registry().push(run.clone());
    crate::applog::proc(&format!("analysis pass START: {} (as its photos land)", crate::applog::base(collection)));
    LandingAnalysis(Arc::new(Landing { run, queued: Mutex::new(HashSet::new()) }))
}

impl LandingAnalysis {
    /// Queue the photos that have landed (committed rows); one already queued is not queued again.
    pub fn add(&self, paths: &[String]) {
        let l = &*self.0;
        let fresh: Vec<&String> = {
            let mut queued = lock(&l.queued);
            paths.iter().filter(|p| queued.insert(canon(p))).collect()
        };
        if fresh.is_empty() {
            return;
        }
        {
            // On the list before the first job exists, so a quick worker finds its photo on it.
            let mut todo = lock(&l.run.body.todo);
            todo.extend(fresh.iter().map(|p| (*p).clone()));
        }
        let total = l.run.total.fetch_add(fresh.len(), std::sync::atomic::Ordering::SeqCst) + fresh.len();
        tasks::set_total(l.run.body.task, total);
        let want = Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() };
        let run: Arc<dyn Run> = l.run.clone();
        let first = total - fresh.len();
        let mut w = lock(&l.run.window);
        for (i, photo) in fresh.into_iter().enumerate() {
            let (lane, order) = rank(photo, run.collection(), run.lane(), run.order_base() + (first + i) as u64, want);
            w.waiting.push_back(Job { lane, photo: photo.clone(), collection: run.collection().to_string(), want, order });
        }
        w.pump();
    }

    /// The copy is over. `rest` lists what else is in the folder (files that were there before, or
    /// whose rows were not written) and queues what was not queued; then the pass ends when its
    /// last photo is measured, or now if there is nothing.
    pub fn end(&self, rest: bool) {
        let l = &*self.0;
        if rest {
            let files: Vec<String> = lib::media_files_under(l.run.collection(), &HashSet::new())
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| !lock(&l.queued).contains(&canon(p)))
                .collect();
            self.add(&files);
        }
        l.run.open.store(false, std::sync::atomic::Ordering::SeqCst);
        {
            // The copy no longer needs the disk: everything that waited goes on the queue.
            let mut w = lock(&l.run.window);
            w.cap = usize::MAX;
            w.pump();
        }
        if lock(&l.run.body.todo).is_empty() {
            let run: Arc<dyn Run> = l.run.clone();
            finish(&run, &Env::real());
        }
    }
}

impl Drop for Landing {
    /// An import that ended any other way (an error, a stop) closes the pass without a listing.
    fn drop(&mut self) {
        self.run.open.store(false, std::sync::atomic::Ordering::SeqCst);
        {
            let mut w = lock(&self.run.window);
            w.cap = usize::MAX;
            w.pump();
        }
        if lock(&self.run.body.todo).is_empty() {
            let run: Arc<dyn Run> = self.run.clone();
            finish(&run, &Env::real());
        }
    }
}

// ------------------------------------------------------------------ one step

/// What a step does that a test replaces: the health trickle, the measurement and
/// the publishing.
struct Env {
    throttle: Box<dyn Fn(u64) + Send + Sync>,
    measure: Box<dyn Fn(&Path) -> lib::Measured + Send + Sync>,
    publish: Box<dyn Fn(&str, serde_json::Value) + Send + Sync>,
    /// Counts the clipped photosites of a raw (the raw check's frame job).
    raw_clip: Box<dyn Fn(&Path) -> Option<lib::RawClip> + Send + Sync>,
    /// Fingerprints a frame (a grouping scan's job).
    fingerprint: Box<dyn Fn(&Path) -> Option<(lib::Frame, lib::Signature)> + Send + Sync>,
    /// Reads a frame's camera facts (an exif job, #1004).
    read_exif: Box<dyn Fn(&Path) -> Option<storylight_ingest::capture::ExifFacts> + Send + Sync>,
}

impl Env {
    fn real() -> Env {
        Env {
            throttle: Box::new(|_task| tasks::trickle_for_item(tasks::Resource::IndexCpu)),
            // A frame that can't be measured counts as measured (as an undecodable
            // one does), so the pass still ends.
            measure: Box::new(|path| std::panic::catch_unwind(|| lib::measure_frame(path)).unwrap_or_default()),
            publish: Box::new(crate::bus_bridge::publish),
            raw_clip: Box::new(|path| std::panic::catch_unwind(|| lib::raw_clip_job(path)).unwrap_or(None)),
            fingerprint: Box::new(lib::fingerprint_frame),
            read_exif: Box::new(|path| std::panic::catch_unwind(|| storylight_ingest::capture::read_exif(path)).unwrap_or(None)),
        }
    }
}

/// What a worker does with a job: runs it, and says how long it waited and what held it (#976, the measuring line: nothing here changes
/// what runs or when).
fn run(job: Job) {
    static ENV: OnceLock<Env> = OnceLock::new();
    let wait = lib::work::take_wait(); // set by the pop that gave this worker the job
    // The job runs at the thread priority of its place and the worker goes back to the lowest when it ends, however it ends (#986 A3-5)
    let _priority = guard_for_job(&job.photo, &job.collection, &RAISED);
    let _counted = Counted::new(); // #983 S3: this job is running work in the one processor budget
    let started = Instant::now();
    let outcome = step(&job, ENV.get_or_init(Env::real));
    if let (Some(wait), Some(outcome)) = (wait, outcome) {
        report_wait(&job, &wait, &outcome, started.elapsed());
    }
}

/// Today's lane names, for the measuring line's `place`.
fn lane_name(l: Lane) -> &'static str {
    match l {
        Lane::Action => "Action",
        Lane::Open => "Open",
        Lane::Visible => "Visible",
        Lane::Collection => "Collection",
        Lane::Background => "Background",
    }
}

/// On screen by the queue's own reckoning: a lane the user is looking at or waiting on.
fn lane_on_screen(l: Lane) -> bool {
    l <= Lane::Visible
}

/// What held a job (#976): a lane limit's name (`health` is red, said so), a collection hold, the jobs served first, or nothing.
fn wait_reason(w: &lib::work::WaitInfo, outcome: &StepOutcome) -> String {
    match (w.limit, w.collection_held) {
        (Some("health"), _) => "health:red".to_string(),
        (Some(other), _) => other.to_string(),
        (None, true) => "collection-hold".to_string(),
        (None, false) if outcome.throttled > Duration::ZERO => "health:orange".to_string(),
        (None, false) if w.served_meanwhile > 0 => format!("queue-behind:{}", w.served_meanwhile),
        (None, false) => "none".to_string(),
    }
}

/// Count a finished job's wait and, when it is over 100 ms, write its line. The wait is the time in the queue plus the time the orange
/// trickle held it before it ran (`throttled`).
fn report_wait(job: &Job, w: &lib::work::WaitInfo, outcome: &StepOutcome, ran: Duration) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let waited = ms(w.waited) + ms(outcome.throttled);
    let (kind, subject_kind) = (outcome.kind, if job.want.signature { "stack" } else { "photo" });
    crate::sched_wait::note_run(kind, &job.photo); // #985: was this pass run for this photo before
    crate::sched_wait::record(&crate::sched_wait::Wait {
        kind,
        subject_kind,
        subject: &canon(&job.photo),
        collection: &job.collection,
        place: lane_name(w.lane_at_pop),
        reason: &wait_reason(w, outcome),
        on_screen_start: Some(lane_on_screen(w.lane_at_push)),
        on_screen_end: Some(lane_on_screen(w.lane_at_pop)),
        place_at_push: w.place_at_push,
        waited_ms: waited,
        ran_ms: Some((ms(ran) - ms(outcome.throttled)).max(0.0)),
    });
}

/// What a step ran: the kind of the pass it served (as `task.start` names it) and how long the orange trickle held it first.
struct StepOutcome {
    kind: &'static str,
    throttled: Duration,
}

/// Raw-check frames waiting for a worker: the photo's path and where the answer goes.
type ClipSender = std::sync::mpsc::Sender<Option<lib::RawClip>>;
static RAW_WAITERS: Mutex<Vec<(String, ClipSender)>> = Mutex::new(Vec::new());

/// Count the clipped photosites of the raw at `path` on the work queue (the raw
/// check's `clip_of`): one job at the `Background` lane, so it obeys the lane
/// limits (a scan, a machine at red) and the orange trickle, and it waits for
/// the answer. Called from the raw check's own driver thread, never the window's
/// or a worker's, so the wait is allowed (CONTRIBUTING 6b).
pub fn raw_clip_via_queue(collection: &str, path: &Path) -> Option<lib::RawClip> {
    raw_clip_on(&runtime().queue, collection, path)
}

fn raw_clip_on(queue: &WorkQueue, collection: &str, path: &Path) -> Option<lib::RawClip> {
    let photo = path.to_string_lossy().into_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    lock(&RAW_WAITERS).push((photo.clone(), tx));
    queue.push(Job {
        photo,
        collection: collection.to_string(),
        want: Want { raw_blown: true, ..Default::default() },
        lane: Lane::Background,
        order: 0,
    });
    rx.recv().ok().flatten()
}

/// Measure the job's photo once and hand the measurement to every pass of its
/// collection that still wants it; fingerprint it once for the grouping scans;
/// count its raw if the raw check asked.
fn step(job: &Job, env: &Env) -> Option<StepOutcome> {
    let wants_measure = job.want.sharp || job.want.stats || job.want.blown || job.want.subjects;
    let key = canon(&job.collection);
    let runs: Vec<Arc<dyn Run>> = if wants_measure || job.want.signature {
        registry().iter().filter(|r| canon(r.collection()) == key).cloned().collect()
    } else {
        Vec::new()
    };
    let exifs: Vec<Arc<dyn Run>> = if job.want.exif { registry().iter().filter(|r| r.wants_exif() && canon(r.collection()) == key).cloned().collect() } else { Vec::new() };
    let (scans, chores): (Vec<_>, Vec<_>) = runs.into_iter().partition(|r| r.wants_fingerprint());
    let scans = if job.want.signature { scans } else { Vec::new() };
    let chores = if wants_measure { chores } else { Vec::new() };
    if scans.is_empty() && chores.is_empty() && exifs.is_empty() && !job.want.raw_blown {
        return None;
    }
    let kind = scans.first().or(chores.first()).or(exifs.first()).map_or("rawcheck", |r| r.kind());
    let mut throttled = Duration::ZERO;
    // The user is waiting for an Action or Open job: the health trickle holds
    // back background work, not that (principle 3).
    if job.lane > Lane::Open {
        let t = Instant::now();
        (env.throttle)(scans.first().or(chores.first()).or(exifs.first()).map_or(0, |r| r.task()));
        throttled = t.elapsed();
    }
    if job.want.raw_blown {
        let clip = (env.raw_clip)(Path::new(&job.photo));
        let waiter = {
            let mut waiting = lock(&RAW_WAITERS);
            waiting.iter().position(|(p, _)| *p == job.photo).map(|i| waiting.remove(i))
        };
        if let Some((_, tx)) = waiter {
            let _ = tx.send(clip);
        }
    }
    if !scans.is_empty() {
        let item = (env.fingerprint)(Path::new(&job.photo));
        for run in scans {
            let (taken, over) = run.record_fingerprint(&job.photo, &item);
            if taken && over {
                finish(&run, env);
            }
        }
    }
    if !exifs.is_empty() {
        let facts = (env.read_exif)(Path::new(&job.photo));
        for run in exifs {
            let (taken, over) = run.record_exif(&job.photo, facts.clone());
            if taken && over {
                finish(&run, env);
            }
        }
    }
    if chores.is_empty() {
        return Some(StepOutcome { kind, throttled });
    }
    let m = (env.measure)(Path::new(&job.photo));
    for run in chores {
        let (taken, over) = run.record(&job.photo, &m, env);
        if taken && over {
            finish(&run, env);
        }
    }
    Some(StepOutcome { kind, throttled })
}

// ---- the grouping scan

/// One grouping scan of a collection: a fingerprint job per file, each result
/// pushed into the scan's buffer as it arrives (the ticker clusters that for the
/// partial stacks); `done` fires when the last file is in, and the command clusters
/// the lot with its own parameters. Each call of the command is its own scan, so
/// two for one collection run beside each other, and the queue joins their jobs,
/// one fingerprint a photo.
struct ScanRun {
    collection: String,
    task: u64,
    todo: Mutex<HashSet<String>>,
    buf: Arc<lib::ScanBuffer>,
    /// Frames fingerprinted so far, which the ticker reports.
    progress: Arc<std::sync::atomic::AtomicUsize>,
    done: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl Run for ScanRun {
    fn kind(&self) -> &'static str {
        "stacking"
    }
    fn collection(&self) -> &str {
        &self.collection
    }
    fn task(&self) -> u64 {
        self.task
    }
    fn lane(&self) -> Lane {
        Lane::Collection
    }
    fn order_base(&self) -> u64 {
        0
    }
    fn wants_fingerprint(&self) -> bool {
        true
    }
    fn joins_the_running_one(&self) -> bool {
        false
    }
    fn record(&self, _photo: &str, _m: &lib::Measured, _env: &Env) -> (bool, bool) {
        (false, false)
    }
    fn record_fingerprint(&self, photo: &str, item: &Option<(lib::Frame, lib::Signature)>) -> (bool, bool) {
        let (was, over) = {
            let mut todo = lock(&self.todo);
            let was = todo.remove(photo);
            (was, todo.is_empty())
        };
        if !was {
            return (false, false);
        }
        if let Some(item) = item {
            self.buf.push(item.clone());
            self.progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        (true, over)
    }
    fn complete(&self, _env: &Env) {
        if let Some(tx) = lock(&self.done).take() {
            let _ = tx.send(());
        }
    }
}

/// Queue the fingerprints of `files` for a grouping scan of `collection` and say
/// when the last is in. The scan's task is `task` (the command registers it and its
/// ticker reports progress; `progress` counts the frames fingerprinted).
pub fn start_scan(
    collection: &str,
    files: &[PathBuf],
    buf: Arc<lib::ScanBuffer>,
    progress: Arc<std::sync::atomic::AtomicUsize>,
    task: u64,
) -> tokio::sync::oneshot::Receiver<()> {
    begin_scan(&runtime().queue, collection, files, buf, progress, task)
}

fn begin_scan(
    queue: &WorkQueue,
    collection: &str,
    files: &[PathBuf],
    buf: Arc<lib::ScanBuffer>,
    progress: Arc<std::sync::atomic::AtomicUsize>,
    task: u64,
) -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    // The user has just opened this collection: it is the one being looked at, even
    // if the screen's own message has not arrived yet (it follows the first render),
    // so a scan of it never sits behind the chores of the collection they left.
    {
        let mut focus = lock(&FOCUS);
        let f = focus.get_or_insert_with(Focus::default);
        f.collection = Some(canon(collection));
    }
    queue.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
    let run = Arc::new(ScanRun {
        collection: collection.to_string(),
        task,
        todo: Mutex::new(files.iter().map(|p| p.to_string_lossy().into_owned()).collect()),
        buf,
        progress,
        done: Mutex::new(Some(tx)),
    });
    launch(queue, run, files);
    rx
}

/// `files` in the order the user shot them (#225): by the capture time the catalog
/// already holds for a photo (`stored`, by canonical path), else the file's own
/// time, then by name. The scan queues them in this order, so the first partial
/// stacks hold the first frames, not whichever finished first.
pub fn capture_order(mut files: Vec<PathBuf>, stored: &std::collections::HashMap<String, i64>) -> Vec<PathBuf> {
    let key = |p: &PathBuf| -> (i64, String) {
        let epoch = stored.get(&canon(&p.to_string_lossy())).copied().or_else(|| {
            let m = std::fs::metadata(p).ok()?.modified().ok()?;
            Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
        });
        (epoch.unwrap_or(i64::MAX), p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default())
    };
    files.sort_by_cached_key(key);
    files
}

/// A user action in `collection` asked its scan to stand aside (`control/pause`),
/// or to go on: its queued fingerprints are kept back, in place, and no worker
/// sleeps for it.
pub fn hold_collection(collection: &str, held: bool) {
    runtime().queue.set_collection_hold(collection, held);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The tests that set the process-wide focus take this, so they don't see each
    /// other's: that is every test that calls `set_focus` or `begin_scan` (which sets the
    /// focused collection), or its jobs are ranked against another test's screen (#603).
    use super::FOCUS_TEST;

    fn budget_job(photo: &str, lane: Lane) -> Job {
        Job { photo: photo.into(), collection: "c".into(), want: Want { sharp: true, ..Default::default() }, lane, order: 0 }
    }

    /// #983 S3: a full budget holds Collection and Background jobs back, never the lanes JW is looking at, and they start again when it drops.
    #[test]
    fn a_full_processor_budget_holds_the_lower_lanes_only_and_lets_them_go_when_it_drops() {
        let budget = storylight_metrics::budget::Budget::new(2);
        let q = WorkQueue::new();
        q.push(budget_job("bg", Lane::Background));
        q.push(budget_job("col", Lane::Collection));
        q.push(budget_job("open", Lane::Open));
        q.push(budget_job("vis", Lane::Visible));
        budget.add(2);
        apply_budget(&q, &budget);
        let got: Vec<String> = std::iter::from_fn(|| q.try_pop_up_to(Lane::Background)).map(|j| j.photo).collect();
        assert_eq!(got, ["open", "vis"], "the lanes in front of JW start though the budget is full; the others stay queued");
        budget.release(1);
        apply_budget(&q, &budget);
        assert!(q.try_pop_up_to(Lane::Background).is_some(), "room under the cap: a held job starts");
    }

    /// #983 S3: the cap itself moving (the health sample) frees jobs that were held.
    #[test]
    fn a_cap_that_rises_while_jobs_are_held_lets_them_resume() {
        let budget = storylight_metrics::budget::Budget::new(1);
        let q = WorkQueue::new();
        q.push(budget_job("col", Lane::Collection));
        budget.add(1);
        apply_budget(&q, &budget);
        assert!(q.try_pop_up_to(Lane::Background).is_none(), "held at the cap");
        budget.set_cap(3);
        apply_budget(&q, &budget);
        assert_eq!(q.try_pop_up_to(Lane::Background).map(|j| j.photo).as_deref(), Some("col"));
    }

    /// #983 S3: a job counts in the budget while it runs and gives it back when it ends, a panic included.
    #[test]
    fn a_job_is_counted_while_it_runs_and_a_panic_gives_it_back() {
        let budget: &'static storylight_metrics::budget::Budget = Box::leak(Box::new(storylight_metrics::budget::Budget::new(8)));
        {
            let _c = Counted::on(budget);
            assert_eq!(budget.used(), 1);
        }
        assert_eq!(budget.used(), 0);
        let r = std::panic::catch_unwind(|| {
            let _c = Counted::on(budget);
            panic!("the job failed");
        });
        assert!(r.is_err());
        assert_eq!(budget.used(), 0, "the panic gave it back");
    }

    /// A pass that lingers, whose `absorb` waits for the test (it is called with the registry held, as `join_running` calls it).
    struct HangRun {
        body: Body,
        entered: std::sync::mpsc::Sender<()>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Run for HangRun {
        fn kind(&self) -> &'static str {
            "stats"
        }
        fn collection(&self) -> &str {
            &self.body.collection
        }
        fn task(&self) -> u64 {
            self.body.task
        }
        fn lane(&self) -> Lane {
            Lane::Collection
        }
        fn linger(&self) -> Option<std::time::Duration> {
            Some(std::time::Duration::from_secs(3600))
        }
        fn body(&self) -> Option<&Body> {
            Some(&self.body)
        }
        fn absorb(&self, files: &[PathBuf]) -> Vec<PathBuf> {
            let _ = self.entered.send(()); // the registry is held now
            let _ = lock(&self.go).recv_timeout(std::time::Duration::from_secs(10));
            files.to_vec()
        }
        fn complete(&self, _env: &Env) {}
        fn record(&self, _photo: &str, _m: &lib::Measured, _env: &Env) -> (bool, bool) {
            (false, false)
        }
    }

    /// #1037 (FPA 3997): `join_running` took the registry and then the queue's lock, while `reprioritise` holds the queue's lock and its rank
    /// closure (`base_lane`) takes the registry: two threads, each holding the one the other wants. The test holds `join_running` inside the
    /// registry (in the pass's `absorb`) until `reprioritise` is inside the queue's lock, then lets both go: on the old order they wait on each
    /// other for good; here they must both end inside the time given.
    #[test]
    fn joining_a_lingering_pass_does_not_deadlock_with_reprioritising_the_queue() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        use std::time::Duration;
        let _own = lock(&FOCUS_TEST);
        let coll = "c:/lock1037/coll";
        let (entered_tx, entered_rx) = channel();
        let (go_tx, go_rx) = channel();
        let run: Arc<dyn Run> = Arc::new(HangRun {
            body: Body::new("stats", "Testing", coll, &[]),
            entered: entered_tx,
            go: Mutex::new(go_rx),
        });
        let task = run.task();
        registry().push(run.clone());
        let queue = WorkQueue::new();
        queue.push(Job { lane: Lane::Collection, photo: "c:/lock1037/coll/seed.cr3".into(), collection: coll.into(), want: Want::default(), order: 1 });

        let (done_tx, done_rx) = channel();
        let (b_queue, b_done) = (queue.clone(), done_tx.clone());
        let joiner = std::thread::spawn(move || {
            let r = join_running(&b_queue, "stats", coll, &[PathBuf::from("c:/lock1037/coll/new.cr3")]);
            let _ = b_done.send(("join", r.is_some()));
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).expect("join_running reached the pass with the registry held");
        let (inside_tx, inside_rx) = channel();
        let (a_queue, a_done) = (queue.clone(), done_tx);
        let reprioritiser = std::thread::spawn(move || {
            a_queue.reprioritise(|j| {
                let _ = inside_tx.send(()); // the queue's lock is held now
                (base_lane(&j.collection), j.order)
            });
            let _ = a_done.send(("reprioritise", true));
        });
        inside_rx.recv_timeout(Duration::from_secs(10)).expect("reprioritise is inside the queue's lock");
        go_tx.send(()).unwrap();
        let mut ended = Vec::new();
        for _ in 0..2 {
            match done_rx.recv_timeout(Duration::from_secs(5)) {
                Ok((who, _)) => ended.push(who),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    panic!("deadlock: the registry and the queue's lock are each held by one of join_running and reprioritise; ended: {ended:?}")
                }
            }
        }
        joiner.join().unwrap();
        reprioritiser.join().unwrap();
        let mut all = registry();
        all.retain(|r| r.task() != task);
    }

    /// #985 (A2): the page's report, read as A1's place function reads it: the Develop photo is Now, the open stack's frames and the tiles in
    /// view are on screen, the rest of the open collection is "this collection", any other is "elsewhere", work with no subject is upkeep.
    #[test]
    fn the_shadow_place_reads_the_pages_report_through_the_place_function() {
        use storylight_metrics::place::Place;
        let focus = |develop: bool, open: &[&str], visible: &[&str], coll: Option<&str>| Focus {
            open: open.iter().map(|s| s.to_string()).collect(),
            visible: visible.iter().enumerate().map(|(i, s)| (s.to_string(), i as u64)).collect(),
            collection: coll.map(|s| s.to_string()),
            develop,
            waiting: Default::default(),
            front: None,
            next: Default::default(),
        };
        let develop = focus(true, &["c:/a/3.cr3"], &[], Some("c:/a"));
        assert_eq!(shadow_place_in(&develop, "photo", "c:/a/3.cr3", "c:/a"), Place::Now, "the photo in Develop");
        let library = focus(false, &["c:/a/1.cr3"], &["c:/a/5.cr3"], Some("c:/a"));
        assert_eq!(shadow_place_in(&library, "stack", "c:/a/1.cr3", "c:/a"), Place::OnScreen, "the open stack");
        assert_eq!(shadow_place_in(&library, "photo", "c:/a/5.cr3", "c:/a"), Place::OnScreen, "a tile in view");
        assert_eq!(shadow_place_in(&library, "photo", "c:/a/9.cr3", "c:/a"), Place::ThisCollection);
        assert_eq!(shadow_place_in(&library, "photo", "c:/b/1.cr3", "c:/b"), Place::Elsewhere);
        assert_eq!(shadow_place_in(&library, "collection", "c:/a", ""), Place::ThisCollection, "the open collection itself");
        assert_eq!(shadow_place_in(&library, "collection", "c:/b", ""), Place::Elsewhere);
        assert_eq!(shadow_place_in(&library, "none", "", ""), Place::Upkeep);
        assert_eq!(shadow_place_in(&library, "photo", "", ""), Place::Upkeep, "a photo job that names nothing has no subject");
    }

    /// #986 A3-0: an assistant's outstanding call that names a photo of another collection makes it place 4 (it was 6); a call on the open collection's photo
    /// that is not on screen is still place 4 (not 5); a photo on screen stays place 2.
    #[test]
    fn an_outstanding_assistant_call_gives_its_photos_place_four() {
        use storylight_metrics::place::Place;
        let focus = Focus { open: ["c:/a3work/a/1.cr3".to_string()].into(), visible: Default::default(), collection: Some("c:/a3work/a".into()), develop: false, waiting: Default::default(), front: None, next: Default::default() };
        assert_eq!(shadow_place_in(&focus, "photo", "c:/a3work/b/7.cr3", "c:/a3work/b"), Place::Elsewhere, "before any call");
        let conn = crate::mcp_calls::new_conn();
        let call = crate::mcp_calls::begin_with(conn, crate::mcp_calls::Subject { collection: Some("c:/a3work/b".into()), photos: ["c:/a3work/b/7.cr3".to_string()].into() });
        assert_eq!(shadow_place_in(&focus, "photo", "c:/a3work/b/7.cr3", "c:/a3work/b"), Place::AssistantCall, "the photo the call names");
        assert_eq!(shadow_place_in(&focus, "photo", "c:/a3work/b/8.cr3", "c:/a3work/b"), Place::Elsewhere, "another photo of that collection");
        assert_eq!(shadow_place_in(&focus, "photo", "c:/a3work/a/1.cr3", "c:/a3work/a"), Place::OnScreen, "on screen stays place 2 whatever calls are out");
        drop(call);
        assert_eq!(shadow_place_in(&focus, "photo", "c:/a3work/b/7.cr3", "c:/a3work/b"), Place::Elsewhere, "the call ended");
        crate::mcp_calls::end_conn(conn);
    }

    /// #985: what one `sched_wait::record()` costs on the pop path with the shadow place in it (a short wait: no line is written, so this is
    /// the count plus the place). Runs only when BENCH_OUT names a file to write the nanoseconds per call to (the numbers go in the sha message);
    /// the loop is 100,000 records, and nothing is asserted about the time (a loaded machine would flake).
    #[test]
    #[ignore = "bench: run with BENCH_OUT set; disturbs shared log state"]
    fn shadow_place_cost_per_record() {
        let Ok(out) = std::env::var("BENCH_OUT") else { return };
        let _own = lock(&FOCUS_TEST);
        set_focus(&json!({ "screen": "library", "collection": "C:/Photos/Trip", "open": ["C:/Photos/Trip/IMG_0001.CR3"], "visible": ["C:/Photos/Trip/IMG_0002.CR3", "C:/Photos/Trip/IMG_0003.CR3"] }));
        let subjects = ["c:/photos/trip/img_0001.cr3", "c:/photos/trip/img_0003.cr3", "c:/photos/trip/img_0900.cr3", "c:/photos/other/img_0001.cr3"];
        let n = 100_000usize;
        let t0 = std::time::Instant::now();
        for i in 0..n {
            let subject = subjects[i % subjects.len()];
            crate::sched_wait::record(&crate::sched_wait::Wait {
                kind: "rendered-sweep",
                subject_kind: "photo",
                subject,
                collection: if i % 4 == 3 { "C:\\Photos\\Other" } else { "C:\\Photos\\Trip" },
                place: "Collection",
                reason: "none",
                on_screen_start: Some(true),
                on_screen_end: Some(true),
                place_at_push: 0,
                waited_ms: 5.0,
                ran_ms: None,
            });
        }
        let ns = t0.elapsed().as_nanos() as f64 / n as f64;
        let _ = crate::sched_wait::rollup_lines_of(Duration::from_secs(1), Some("rendered-sweep"));
        std::fs::write(out, format!("{ns:.1} ns per record()\n")).unwrap();
    }

    /// #985: a photo the page shows a hole for is "now" whatever its subject, the visible waits stay across attention messages, and an empty
    /// report takes them away.
    #[test]
    fn a_photo_the_page_waits_on_is_now_in_the_shadow() {
        use storylight_metrics::place::Place;
        let _own = lock(&FOCUS_TEST);
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"], "visible": ["C:/a/5.cr3"] }));
        set_waiting(&json!({ "paths": [] }));
        assert_eq!(shadow_place("photo", "c:/a/7.cr3", "c:/a"), Some(Place::ThisCollection), "nothing waits on it");
        assert!(set_waiting(&json!({ "paths": ["C:/b/9.CR3", "C:/a/7.cr3"] })), "the set changed");
        assert_eq!(shadow_place("photo", "c:/a/7.cr3", "c:/a"), Some(Place::Now), "a hole on screen waits for it: place 1 whatever it is");
        assert_eq!(shadow_place("photo", "c:/b/9.cr3", "c:/b"), Some(Place::Now), "even in a collection the user is not in");
        assert!(!set_waiting(&json!({ "paths": ["c:/a/7.cr3", "C:\\b\\9.cr3"] })), "the same photos in other spellings: no change");
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"], "visible": ["C:/a/5.cr3", "C:/a/6.cr3"] }));
        assert_eq!(shadow_place("photo", "c:/a/7.cr3", "c:/a"), Some(Place::Now), "an attention message does not carry the waits, and does not clear them");
        assert!(set_waiting(&json!({ "paths": [] })));
        assert_eq!(shadow_place("photo", "c:/a/7.cr3", "c:/a"), Some(Place::ThisCollection), "the hole is gone");
    }

    /// #1172: `front` of `attention/waiting` is the one photo that ranks first; it stays across a screen report and goes when the next
    /// waiting report leaves it out (the view closed, or moved to another photo).
    #[test]
    fn the_front_photo_ranks_first_until_the_report_drops_it() {
        use storylight_metrics::place::Place::Now;
        let _own = lock(&FOCUS_TEST);
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"], "visible": [] }));
        assert!(set_waiting(&json!({ "paths": ["C:/a/2.cr3"], "front": "C:/a/1.cr3" })));
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"], "visible": [] }));
        assert_eq!((permit_rank(Some("c:\\a\\1.CR3")), permit_rank(Some("C:/a/2.cr3"))), ((Now, 0), (Now, 1)));
        assert!(set_waiting(&json!({ "paths": ["C:/a/2.cr3"] })), "a dropped front is a change");
        assert_ne!(permit_rank(Some("C:/a/1.cr3")).0, Now, "it has left the front");
        set_waiting(&json!({ "paths": [] }));
    }

    /// #987: where a request for a permit stands, read from the page's report.
    #[test]
    fn a_request_for_a_permit_ranks_by_where_its_photo_is_and_the_front_one_first() {
        use storylight_metrics::place::Place::*;
        let _own = lock(&FOCUS_TEST);
        *lock(&FOCUS) = None;
        assert_eq!(permit_rank(Some("C:/a/1.cr3")), (Upkeep, u64::MAX), "before the page reports: all alike, so arrival order");
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"], "visible": ["C:/a/5.cr3", "C:/a/6.cr3"] }));
        set_waiting(&json!({ "paths": ["C:/z/9.cr3"] }));
        assert_eq!(permit_rank(Some("C:\\z\\9.CR3")), (Now, 1), "a hole on screen waits for it");
        assert_eq!(permit_rank(Some("c:/a/1.cr3")), (OnScreen, 0), "the open stack first");
        assert_eq!(permit_rank(Some("C:/a/5.cr3")), (OnScreen, 1), "then the tiles in view, in tile order");
        assert_eq!(permit_rank(Some("C:/a/6.cr3")), (OnScreen, 2));
        assert_eq!(permit_rank(Some("C:/a/7.cr3")), (ThisCollection, u64::MAX), "the rest of the open collection");
        assert_eq!(permit_rank(Some("C:/ab/7.cr3")), (Elsewhere, u64::MAX), "a folder that merely starts with the collection's name is not in it");
        assert_eq!(permit_rank(Some("C:/b/1.cr3")), (Elsewhere, u64::MAX));
        assert_eq!(permit_rank(None), (Upkeep, u64::MAX));
        set_waiting(&json!({ "paths": [] }));
        set_focus(&json!({ "screen": "develop", "current": "C:/a/3.cr3", "sequence": ["C:/a/3.cr3"], "index": 0 }));
        assert_eq!(permit_rank(Some("C:/a/3.cr3")), (Now, 1), "the photo in Develop");
    }

    /// #987 B3: the photos around the one in Develop rank as Next, ahead of the rest of the open collection.
    #[test]
    fn a_develop_neighbour_outranks_a_tile_of_the_collection() {
        use storylight_metrics::place::Place::*;
        let _own = lock(&FOCUS_TEST);
        *lock(&FOCUS) = None;
        set_focus(&json!({ "screen": "develop", "current": "C:/a/2.cr3", "sequence": ["C:/a/1.cr3", "C:/a/2.cr3", "C:/a/3.cr3", "C:/a/4.cr3"], "index": 1, "collection": "C:/a" }));
        assert_eq!(permit_rank(Some("C:/a/2.cr3")).0, Now, "the photo in front");
        assert_eq!(permit_rank(Some("C:/a/3.cr3")), (Next, 0), "+1 first");
        assert_eq!(permit_rank(Some("C:/a/1.cr3")), (Next, 1), "then -1");
        assert_eq!(permit_rank(Some("C:/a/4.cr3")), (Next, 2));
        let other = permit_rank(Some("C:/a/9.cr3"));
        assert_eq!(other.0, ThisCollection);
        assert!((Next as u8) < (other.0 as u8) && (OnScreen as u8) < (Next as u8), "on screen, then next, then the collection");
        set_focus(&json!({ "screen": "home", "current": "C:/a/2.cr3", "sequence": [], "index": null }));
        assert_eq!(permit_rank(Some("C:/a/3.cr3")).0, Elsewhere, "nothing is next once Develop is left");
    }

    fn focus_for_rank() -> Focus {
        let k = |s: &str| s.to_string();
        Focus {
            open: [k("c:/a3rank/a/1.cr3")].into(),
            visible: [(k("c:/a3rank/a/5.cr3"), 0), (k("c:/a3rank/a/6.cr3"), 1)].into(),
            collection: Some(k("c:/a3rank/a")),
            develop: false,
            waiting: [k("c:/a3rank/a/8.cr3")].into(),
            front: None,
            next: [(k("c:/a3rank/a/2.cr3"), 0), (k("c:/a3rank/a/3.cr3"), 1)].into(),
        }
    }

    /// Before the page has reported anything every photo keeps its pass's lane and order.
    #[test]
    fn before_the_page_has_reported_a_photo_keeps_its_passs_lane() {
        assert_eq!(rank_in(None, "c:/x.cr3", "c:/", Lane::Collection, 7, (&Want::default(), &storylight_metrics::place::World::default())), (Lane::Collection, 7));
    }

    /// #986 A3-1: the place function decides: a hole the page shows is first, the next photos follow the tiles in view, an assistant's
    /// call's photos follow those, then the rest of the collection, then the other collections. What does not move for any photo that is none of
    /// those three is checked against the switch-off order.
    #[test]
    fn the_queue_follows_the_place_function() {
        let f = focus_for_rank();
        let r = |photo: &str, coll: &str| rank_in(Some(&f), photo, coll, Lane::Collection, 7, (&Want::default(), &storylight_metrics::place::World::default()));
        assert_eq!(r("c:/a3rank/a/8.cr3", "c:/a3rank/a"), (Lane::Open, 7), "place 1: a hole the page shows");
        assert_eq!(r("c:/a3rank/a/1.cr3", "c:/a3rank/a"), (Lane::Open, 7), "place 2: the open stack");
        assert_eq!(r("c:/a3rank/a/6.cr3", "c:/a3rank/a"), (Lane::Visible, 1), "place 2: a tile in view, in tile order");
        let next = r("c:/a3rank/a/2.cr3", "c:/a3rank/a");
        assert_eq!(next, (Lane::Visible, NEXT_ORDER), "place 3: the next photo, after every tile");
        assert_eq!(r("c:/a3rank/a/3.cr3", "c:/a3rank/a"), (Lane::Visible, NEXT_ORDER + 1));
        assert!(next > (Lane::Visible, 1) && next < (Lane::Collection, 0), "behind the tiles, ahead of the collection");
        assert_eq!(r("c:/a3rank/a/9.cr3", "c:/a3rank/a"), (Lane::Collection, 7), "place 5: the rest of the open collection keeps its pass's lane");
        assert_eq!(r("c:/a3rank/b/1.cr3", "c:/a3rank/b"), (Lane::Background, 7), "place 6: another collection");
        // place 4: an outstanding call names a photo of the other collection, and (alone) the whole of a third
        let conn = crate::mcp_calls::new_conn();
        let photo_call = crate::mcp_calls::begin_with(conn, crate::mcp_calls::Subject { collection: Some("c:/a3rank/b".into()), photos: ["c:/a3rank/b/2.cr3".to_string()].into() });
        let whole_call = crate::mcp_calls::begin_with(conn, crate::mcp_calls::Subject { collection: Some("c:/a3rank/c".into()), photos: Default::default() });
        let called = r("c:/a3rank/b/2.cr3", "c:/a3rank/b");
        assert_eq!(called, (Lane::Visible, ASSISTANT_ORDER + 7), "place 4: the photo a call names");
        assert!(called > next && called < (Lane::Collection, 0), "behind the next photos, ahead of the collection");
        assert_eq!(r("c:/a3rank/b/3.cr3", "c:/a3rank/b"), (Lane::Background, 7), "another photo of that collection is not named");
        assert_eq!(r("c:/a3rank/c/1.cr3", "c:/a3rank/c"), (Lane::Visible, ASSISTANT_ORDER + 7), "a call that names a collection waits on all of it");
        assert_eq!(r("c:/a3rank/a/1.cr3", "c:/a3rank/a"), (Lane::Open, 7), "calls out never move what is on screen");
        drop((photo_call, whole_call));
        assert_eq!(r("c:/a3rank/b/2.cr3", "c:/a3rank/b"), (Lane::Background, 7), "the call ended");
        crate::mcp_calls::end_conn(conn);
    }

    /// #986 A3-5: each place has its priority, and a worker is back at the lowest once its job is over, however the job ended.
    #[test]
    fn a_job_runs_at_its_places_priority_and_the_worker_goes_back_to_the_lowest() {
        use storylight_metrics::place::Place::*;
        assert_eq!(priority_for(Now), Priority::Normal);
        assert_eq!(priority_for(OnScreen), Priority::Normal, "place 2 is normal, at most 2 at a time");
        assert_eq!([Next, AssistantCall, ThisCollection, Elsewhere, Upkeep].map(priority_for), [Priority::Lowest; 5]);
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};
            // SAFETY: the pseudo-handle of the calling thread is always valid.
            let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
            std::thread::spawn(move || {
                lib::lowest_current_thread_priority(); // a worker between jobs
                assert_eq!(now(), THREAD_PRIORITY_LOWEST.0);
                {
                    let _g = PriorityGuard::set(Priority::Normal);
                    assert_eq!(now(), THREAD_PRIORITY_NORMAL.0, "place 1");
                }
                assert_eq!(now(), THREAD_PRIORITY_LOWEST.0, "back to the lowest when the job ends");
                {
                    let _g = PriorityGuard::set(Priority::BelowNormal);
                    assert_eq!(now(), THREAD_PRIORITY_BELOW_NORMAL.0, "a table line may name below normal");
                }
                assert_eq!(now(), THREAD_PRIORITY_LOWEST.0);
                {
                    let _g = PriorityGuard::set(Priority::Lowest);
                    assert_eq!(now(), THREAD_PRIORITY_LOWEST.0, "places 4 to 7: as today");
                }
                // a job that panics: the guard drops while unwinding
                let _ = std::panic::catch_unwind(|| {
                    let _g = PriorityGuard::set(Priority::Normal);
                    panic!("a job panicked");
                });
                assert_eq!(now(), THREAD_PRIORITY_LOWEST.0, "even after a panic");
            })
            .join()
            .unwrap();
        }
    }

    /// #986 §11.4 (Tech Lead 3843): at most 2 place-2 jobs run at normal at once; a third runs at the lowest; the slot is freed when a job ends,
    /// also by a panic; the other places are not counted; with the switch off nothing changes.
    #[test]
    fn at_most_two_place_2_jobs_run_at_normal() {
        use storylight_metrics::place::Place::*;
        let raised = Raised::new();
        let count = |n: usize| raised.0[n].load(std::sync::atomic::Ordering::SeqCst);
        let a = PriorityGuard::for_place(OnScreen, &raised);
        let b = PriorityGuard::for_place(OnScreen, &raised);
        let c = PriorityGuard::for_place(OnScreen, &raised);
        assert_eq!([a.priority, b.priority, c.priority], [Priority::Normal, Priority::Normal, Priority::Lowest], "the third is lowest");
        assert_eq!(count(1), 2);
        drop(c);
        assert_eq!(count(1), 2, "a job that was never raised frees nothing");
        drop(a);
        assert_eq!(count(1), 1, "freed when the job ends");
        let d = PriorityGuard::for_place(OnScreen, &raised);
        assert_eq!(d.priority, Priority::Normal, "the freed slot is used again");
        drop((b, d));
        assert_eq!(count(1), 0);
        // a panic frees the slot, the guard's Drop
        let r = &raised;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = PriorityGuard::for_place(OnScreen, r);
            assert_eq!(count(1), 1);
            panic!("a job panicked");
        }));
        assert_eq!(count(1), 0, "freed by a panic too");
        // the other places: place 1 is not capped, the rest are the lowest and never counted
        let ones: Vec<_> = (0..4).map(|_| PriorityGuard::for_place(Now, &raised)).collect();
        assert!(ones.iter().all(|g| g.priority == Priority::Normal), "place 1 has no cap");
        let rest: Vec<_> = [Next, AssistantCall, ThisCollection, Elsewhere, Upkeep].map(|p| PriorityGuard::for_place(p, &raised)).into();
        assert!(rest.iter().all(|g| g.priority == Priority::Lowest));
        assert_eq!((0..7).map(count).sum::<usize>(), 0, "no slot is held by places 1, 3 to 7");
        drop((ones, rest));
    }

    /// The same on real threads: the third place-2 job's worker stays at the lowest.
    #[cfg(windows)]
    #[test]
    fn the_third_place_2_job_stays_at_the_lowest_thread_priority() {
        use storylight_metrics::place::Place::OnScreen;
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};
        static RAISED_HERE: Raised = Raised::new();
        // SAFETY: the pseudo-handle of the calling thread is always valid.
        let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = std::sync::Arc::new(std::sync::Mutex::new(go_rx));
        let holders: Vec<_> = (0..2)
            .map(|_| {
                let (held_tx, go_rx) = (held_tx.clone(), go_rx.clone());
                std::thread::spawn(move || {
                    lib::lowest_current_thread_priority();
                    let _g = PriorityGuard::for_place(OnScreen, &RAISED_HERE);
                    held_tx.send(now()).unwrap();
                    let _ = go_rx.lock().unwrap().recv();
                })
            })
            .collect();
        assert_eq!([held_rx.recv().unwrap(), held_rx.recv().unwrap()], [THREAD_PRIORITY_NORMAL.0; 2]);
        std::thread::spawn(move || {
            lib::lowest_current_thread_priority();
            let _g = PriorityGuard::for_place(OnScreen, &RAISED_HERE);
            assert_eq!(now(), THREAD_PRIORITY_LOWEST.0, "the third place-2 job runs at the lowest");
        })
        .join()
        .unwrap();
        drop(go_tx);
        for h in holders {
            h.join().unwrap();
        }
    }

    /// #986 A3-4: the place a draw stands in is the one ladder's: a hole the page shows is place 1, the open stack and tiles place 2, the rest of the
    /// collection place 5.
    #[test]
    fn the_fill_place_is_the_ladders() {
        use storylight_metrics::place::Place::*;
        let _own = lock(&FOCUS_TEST);
        *lock(&FOCUS) = None;
        assert_eq!(fill_place("C:/a3fill/a/1.cr3", "C:/a3fill/a"), Upkeep, "before the page has reported anything");
        set_focus(&json!({ "screen": "library", "open": ["C:/a3fill/a/1.cr3"], "visible": ["C:/a3fill/a/5.cr3"], "collection": "C:/a3fill/a" }));
        set_waiting(&json!({ "paths": ["C:/a3fill/a/8.cr3"] }));
        assert_eq!(fill_place("C:/a3fill/a/8.cr3", "C:/a3fill/a"), Now);
        assert_eq!(fill_place("C:/a3fill/a/1.cr3", "C:/a3fill/a"), OnScreen);
        assert_eq!(fill_place("C:/a3fill/a/5.cr3", "C:/a3fill/a"), OnScreen);
        assert_eq!(fill_place("C:/a3fill/a/9.cr3", "C:/a3fill/a"), ThisCollection);
        assert_eq!(fill_place("C:/a3fill/b/9.cr3", "C:/a3fill/b"), Elsewhere);
        *lock(&FOCUS) = None;
    }

    /// #986 A3-2: the kinds' classes are one table, and a job is as free as its least-measured want allows.
    #[test]
    fn a_jobs_kind_is_its_least_measured_want() {
        use storylight_metrics::place::Class;
        let k = |w: Want| kind_of(&w);
        assert!(k(Want::default()).weights.is_unmeasured(), "no want: nothing measured");
        assert_eq!(k(Want { signature: true, ..Default::default() }).weights.cpu, Some(Class::Free), "a fingerprint scan is FREE (#980)");
        assert!(k(Want { sharp: true, ..Default::default() }).weights.is_unmeasured(), "stack scoring is unclassified on purpose (§11.4)");
        assert!(k(Want { signature: true, sharp: true, ..Default::default() }).weights.is_unmeasured(), "one unmeasured want makes the job unmeasured");
        for w in [Want { stats: true, ..Default::default() }, Want { blown: true, ..Default::default() }, Want { subjects: true, ..Default::default() }, Want { raw_blown: true, ..Default::default() }] {
            assert!(k(w).weights.is_unmeasured(), "{w:?}");
        }
    }

    /// #986 A3-2: at red a tile in view whose kind is FREE runs in the user's lane (§11.4: places 1 and 2 at red run FREE kinds); an unmeasured
    /// kind waits as today; at any other band nothing moves; a splash or a full disk still holds it; place 1 and the open stack are as before.
    #[test]
    fn at_red_a_free_kind_on_screen_runs_and_the_rest_wait_as_today() {
        use storylight_metrics::place::{Bands, World};
        use storylight_metrics::Band as B;
        let f = focus_for_rank();
        let scan = Want { signature: true, ..Default::default() };
        let quality = Want { sharp: true, ..Default::default() };
        let world = |cpu: B| World { bands: Bands { cpu, ..Bands::default() }, ..World::default() };
        let r = |w: &Want, world: &World, photo: &str| rank_in(Some(&f), photo, "c:/a3rank/a", Lane::Collection, 7, (w, world));
        let red = world(B::Red);
        assert_eq!(r(&scan, &red, "c:/a3rank/a/6.cr3"), (Lane::Open, RED_VISIBLE_ORDER + 1), "a tile in view, FREE kind, red: the user's lane, in tile order");
        assert_eq!(r(&scan, &red, "c:/a3rank/a/5.cr3").1, RED_VISIBLE_ORDER);
        assert_eq!(r(&quality, &red, "c:/a3rank/a/6.cr3"), (Lane::Visible, 1), "stack scoring is unclassified: today's gate");
        assert_eq!(r(&Want::default(), &red, "c:/a3rank/a/6.cr3"), (Lane::Visible, 1), "unmeasured: today's gate");
        assert_eq!(r(&scan, &world(B::Green), "c:/a3rank/a/6.cr3"), (Lane::Visible, 1), "not red: nothing moves");
        assert_eq!(r(&scan, &world(B::Orange), "c:/a3rank/a/6.cr3"), (Lane::Visible, 1));
        let splash = World { splash_up: true, ..red };
        assert_eq!(r(&scan, &splash, "c:/a3rank/a/6.cr3"), (Lane::Visible, 1), "the splash still holds it");
        let full = World { disk_nearly_full: true, ..red };
        assert_eq!(r(&scan, &full, "c:/a3rank/a/6.cr3"), (Lane::Visible, 1), "a full disk still holds it");
        assert_eq!(r(&scan, &red, "c:/a3rank/a/9.cr3"), (Lane::Open, RED_COLLECTION_ORDER + 7), "#1044: the open collection's own stacking runs at red, after the tiles in view");
        assert_eq!(r(&quality, &red, "c:/a3rank/a/9.cr3"), (Lane::Collection, 7), "the rest of its work (scoring) still waits at red");
        assert_eq!(r(&scan, &splash, "c:/a3rank/a/9.cr3"), (Lane::Collection, 7), "the splash still holds it");
        assert_eq!(r(&scan, &full, "c:/a3rank/a/9.cr3"), (Lane::Collection, 7), "a full disk still holds it");
        // another collection's stacking is background work: held at red as before
        let other = |photo: &str| rank_in(Some(&f), photo, "c:/a3rank/b", Lane::Collection, 7, (&scan, &red));
        assert_eq!(other("c:/a3rank/b/1.cr3"), (Lane::Background, 7), "a background collection's stacking still waits");
        assert_eq!(r(&quality, &red, "c:/a3rank/a/8.cr3"), (Lane::Open, 7), "place 1 runs at red whatever the kind");
        assert_eq!(r(&quality, &red, "c:/a3rank/a/1.cr3"), (Lane::Open, 7), "the open stack too");
    }

    /// #1044: the open collection's stacking at red never goes ahead of the photo in front or the open stack, and a tile in view stays ahead of it.
    #[test]
    fn the_open_collections_stacking_at_red_runs_after_place_1_and_the_tiles_in_view() {
        use storylight_metrics::place::{Bands, World};
        let f = focus_for_rank();
        let scan = Want { signature: true, ..Default::default() };
        let red = World { bands: Bands { cpu: storylight_metrics::Band::Red, ..Bands::default() }, ..World::default() };
        let r = |photo: &str, order: u64| rank_in(Some(&f), photo, "c:/a3rank/a", Lane::Collection, order, (&scan, &red));
        let (front, open_stack, tile, rest) = (r("c:/a3rank/a/8.cr3", 5), r("c:/a3rank/a/1.cr3", 5), r("c:/a3rank/a/6.cr3", 5), r("c:/a3rank/a/9.cr3", 0));
        assert!(front < rest && open_stack < rest, "place 1 and the open stack run first, even against the earliest-queued stacking job: {front:?} {open_stack:?} {rest:?}");
        assert!(tile < rest, "a tile in view runs before the rest: {tile:?} {rest:?}");
    }

    /// #1044: opening another collection moves the old one's stacking out of the user's lane and the new one's in (the queue re-ranks on every
    /// attention change that changes the focus, and the collection is part of the focus).
    #[test]
    fn changing_the_open_collection_moves_whose_stacking_is_the_users() {
        use storylight_metrics::place::{Bands, World};
        let _own = lock(&FOCUS_TEST);
        let scan = Want { signature: true, ..Default::default() };
        let red = World { bands: Bands { cpu: storylight_metrics::Band::Red, ..Bands::default() }, ..World::default() };
        let lane_of = |photo: &str, coll: &str| {
            let focus = lock(&FOCUS);
            rank_in(focus.as_ref(), photo, coll, Lane::Collection, 3, (&scan, &red)).0
        };
        assert!(set_focus(&json!({ "screen": "library", "collection": "c:/b1044/a", "open": [], "visible": [] })));
        assert_eq!(lane_of("c:/b1044/a/1.cr3", "c:/b1044/a"), Lane::Open, "A is open: its stacking runs");
        assert_eq!(lane_of("c:/b1044/b/1.cr3", "c:/b1044/b"), Lane::Background, "B waits");
        assert!(set_focus(&json!({ "screen": "library", "collection": "c:/b1044/b", "open": [], "visible": [] })), "a changed collection is a changed focus: the queue re-ranks");
        assert_eq!(lane_of("c:/b1044/a/1.cr3", "c:/b1044/a"), Lane::Background, "A is left behind");
        assert_eq!(lane_of("c:/b1044/b/1.cr3", "c:/b1044/b"), Lane::Open, "B is open now");
        *lock(&FOCUS) = None;
    }

    /// #1055 (#1047's later sha): the camera-data pass of a seeded collection (one nobody has open) may start while the open collection's scan still
    /// has work, because the lanes keep its photos behind: whatever order they were queued in, a photo of another collection ranks in `Background`,
    /// after every photo of the open collection (its pass lane, the tiles in view, the open stack).
    #[test]
    fn a_seeded_collections_camera_data_waits_behind_the_open_collections_jobs() {
        use storylight_metrics::place::World;
        let _own = lock(&FOCUS_TEST);
        let exif = Want { exif: true, ..Default::default() };
        let world = World::default();
        assert!(set_focus(&json!({ "screen": "library", "collection": "c:/s1055/open", "open": [], "visible": [] })));
        let rank = |photo: &str, coll: &str, order: u64| {
            let focus = lock(&FOCUS);
            rank_in(focus.as_ref(), photo, coll, Lane::Collection, order, (&exif, &world))
        };
        let seeded_first = rank("c:/s1055/seeded/1.cr3", "c:/s1055/seeded", 0);
        let open_last = rank("c:/s1055/open/9.cr3", "c:/s1055/open", 1_000_000);
        assert_eq!(seeded_first.0, Lane::Background, "another collection is in the Background lane");
        assert!(open_last < seeded_first, "the open collection's last job still goes before the seeded collection's first: {open_last:?} {seeded_first:?}");
        *lock(&FOCUS) = None;
    }

    #[test]
    fn canon_eq_agrees_with_canon_into() {
        for raw in ["C:\\Photos\\Trip", "c:/photos/trip/", "C:/Photos/Trip//", "E:\\", "", "/", "Ünï/X"] {
            let mut b = String::new();
            canon_into(&mut b, raw);
            assert!(canon_eq(raw, &b), "{raw:?} is {b:?}");
            assert!(!canon_eq(raw, &format!("{b}x")), "{raw:?}");
        }
        assert!(!canon_eq("c:/a", "c:/b") && !canon_eq("c:/a/b", "c:/a"));
    }

    /// #1016: a thumbnail's wait is counted with the place of its photo: 2 on screen, 0 before the page reports or with no photo.
    #[test]
    fn the_place_number_of_a_photo_is_read_for_the_roll_up() {
        let _own = lock(&FOCUS_TEST);
        *lock(&FOCUS) = None;
        assert_eq!(photo_place_number(Some("c:/p1014/a/1.cr3")), 0, "the page has not reported");
        set_focus(&json!({ "screen": "library", "collection": "C:/p1014/a", "open": ["C:/p1014/a/1.cr3"] }));
        assert_eq!(photo_place_number(Some("C:\\p1014\\a\\1.cr3")), 2, "on screen, in another spelling");
        assert_eq!(photo_place_number(Some("c:/p1014/a/9.cr3")), 6, "not on screen: the collection is not known here, so places 5 and 6 are not told apart");
        assert_eq!(photo_place_number(None), 0, "no photo");
    }

    #[test]
    fn before_the_page_has_reported_there_is_no_shadow_place() {
        let _own = lock(&FOCUS_TEST);
        *lock(&FOCUS) = None;
        assert_eq!(shadow_place("photo", "c:/a/1.cr3", "c:/a"), None);
        set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/1.cr3"] }));
        assert_eq!(shadow_place("photo", "c:/a/1.cr3", "c:/a"), Some(storylight_metrics::place::Place::OnScreen));
    }

    /// #45 B2/B4: the open stack's frames, or the Develop photo, go to the Open lane;
    /// the frames of stacks on screen to Visible in tile order; a collection the
    /// user has left to Background; a message naming none of them clears the open
    /// stack and the visible ones.
    #[test]
    fn attention_names_the_open_stack_the_visible_ones_and_the_collection() {
        let _own = lock(&FOCUS_TEST);
        let lane = |photo: &str, coll: &str| rank(photo, coll, Lane::Collection, 7, Want::default());
        assert!(set_focus(&json!({ "screen": "library", "current": null, "collection": "C:/a", "open": ["C:/a/1.cr3", "C:/a/2.cr3"], "visible": ["C:/a/5.cr3", "C:/a/4.cr3", "C:/a/1.cr3"] })));
        assert_eq!(lane("C:/a/1.cr3", "C:/a"), (Lane::Open, 7), "open beats visible");
        assert_eq!(lane("C:/a/5.cr3", "C:/a"), (Lane::Visible, 0), "visible, first on screen first");
        assert_eq!(lane("C:/a/4.cr3", "C:/a"), (Lane::Visible, 1));
        assert_eq!(lane("C:/a/3.cr3", "C:/a"), (Lane::Collection, 7), "the rest of the open collection");
        assert_eq!(lane("C:/b/9.cr3", "C:/b"), (Lane::Background, 7), "another collection is behind it");
        assert!(!set_focus(&json!({ "screen": "library", "collection": "C:/a", "open": ["C:/a/2.cr3", "C:/a/1.cr3"], "visible": ["C:/a/5.cr3", "C:/a/4.cr3", "C:/a/1.cr3"] })), "the same frames again changes nothing");
        // Develop names its photo and leaves the collection alone.
        assert!(set_focus(&json!({ "screen": "develop", "current": "C:/a/3.cr3", "sequence": ["C:/a/3.cr3"], "index": 0 })));
        assert_eq!((lane("C:/a/3.cr3", "C:/a").0, lane("C:/a/1.cr3", "C:/a").0, lane("C:/b/9.cr3", "C:/b").0), (Lane::Open, Lane::Collection, Lane::Background));
        assert!(user_in_develop(), "Develop is up: the render fill waits");
        // Home: no collection, nothing open: no demotion.
        assert!(set_focus(&json!({ "screen": "home", "current": "C:/a/3.cr3", "sequence": [], "index": null })));
        assert_eq!((lane("C:/a/3.cr3", "C:/a").0, lane("C:/b/9.cr3", "C:/b").0), (Lane::Collection, Lane::Collection));
        assert!(!user_in_develop(), "Home: the render fill goes on");
    }

    /// #45 B4 (#224): the user opens collection B while A's chores are queued: B's
    /// frames go first (its visible ones, then the rest), A's keep their place
    /// behind and are served afterwards, none dropped.
    #[test]
    fn a_collection_the_user_left_is_served_after_the_one_they_are_in() {
        let _own = lock(&FOCUS_TEST);
        let (a, b) = (folder("left-a", &["a1.jpg", "a2.jpg", "a3.jpg"]), folder("left-b", &["b1.jpg", "b2.jpg", "b3.jpg"]));
        let q = WorkQueue::new();
        set_focus(&json!({ "screen": "home" }));
        begin_stats(&q, &a, &HashSet::new(), Box::new(|_| {}));
        begin_stats(&q, &b, &HashSet::new(), Box::new(|_| {}));
        let b3 = Path::new(&b).join("b3.jpg").to_string_lossy().into_owned();
        set_focus(&json!({ "screen": "library", "collection": b, "visible": [b3] }));
        q.reprioritise(|j| rank(&j.photo, &j.collection, base_lane(&j.collection), j.order, j.want));
        let order: Vec<String> = std::iter::from_fn(|| q.try_pop_up_to(Lane::Background)).map(|j| Path::new(&j.photo).file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(order.len(), 6, "nothing dropped: {order:?}");
        assert_eq!(order[0], "b3.jpg", "the visible frame first: {order:?}");
        assert!(order[1..3].iter().all(|n| n.starts_with('b')), "then the rest of the open collection: {order:?}");
        assert!(order[3..].iter().all(|n| n.starts_with('a')), "the collection left comes last: {order:?}");
        set_focus(&json!({ "screen": "home" }));
        for dir in [&a, &b] {
            registry().retain(|r| canon(r.collection()) != canon(dir));
        }
    }

    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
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
            assert!(t.elapsed() < Duration::from_secs(60), "timed out waiting for {what}"); // only ends a hung test: a loaded machine is slow, not hung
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
            raw_clip: Box::new(|_| None),
            fingerprint: Box::new(|_| None),
            read_exif: Box::new(|_| None),
        }
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// #45 B2: two stacks and a lone frame through the real queue and workers (a stub
    /// measures): each stack arrives whole in one message, the lone frame alone, then
    /// `done` exactly once, last; and what follows the pass runs once.
    #[test]
    fn a_pass_through_the_real_queue_publishes_every_stack_then_done() {
        let dir = folder("pass", &["p1a.jpg", "p1b.jpg", "p2a.jpg", "p2b.jpg", "lone.jpg"]);
        let stack = |a: &str, b: &str| vec![(a.to_string(), Some(1)), (b.to_string(), Some(2))];
        let stacks = vec![stack("p1a.jpg", "p1b.jpg"), stack("p2a.jpg", "p2b.jpg")];
        let (published, measured, after) = (Published::default(), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        let a = after.clone();
        begin_quality(&q, &dir, stacks, Box::new(move || { a.fetch_add(1, SeqCst); }));
        eventually("the pass to be done", || published.lock().unwrap().iter().any(|m| m["done"] == true));
        workers.stop();

        let msgs = published.lock().unwrap().clone();
        let groups: Vec<BTreeSet<String>> =
            msgs.iter().filter_map(|m| m["frames"].as_object()).map(|o| o.keys().cloned().collect()).collect();
        // #945: the scores go out together at most four times a second, so a quick pass is one message or a few, every frame once
        assert!(!groups.is_empty() && groups.len() <= 3, "{msgs:?}");
        let all: Vec<&String> = groups.iter().flatten().collect();
        assert_eq!(all.len(), 5, "every frame is published once: {groups:?}");
        assert_eq!(groups.iter().flatten().cloned().collect::<BTreeSet<_>>(), set(&["p1a.jpg", "p1b.jpg", "p2a.jpg", "p2b.jpg", "lone.jpg"]));
        assert_eq!(msgs.iter().filter(|m| m["done"] == true).count(), 1);
        assert_eq!(msgs.last().unwrap()["done"], true, "done comes last");
        assert_eq!((measured.load(SeqCst), after.load(SeqCst)), (5, 1));
    }

    /// #945: a 4,097-photo pass sent 2,443 `quality/ranked` messages in 43 s and the page stopped answering: the scores go out together, at most
    /// four times a second, and what is left goes out when the pass ends.
    #[test]
    fn the_scores_of_a_pass_go_out_together_at_most_four_times_a_second() {
        let one = |name: &str| {
            let mut m = serde_json::Map::new();
            m.insert(name.to_string(), serde_json::json!({ "score": 3.0 }));
            m
        };
        let mut out = ScoreOutbox::default();
        let ms = |n: u64| 10_000 + n;
        let mut got = 0usize;
        let mut sent = 0usize;
        if let Some(m) = out.add(one("a"), ms(0)) {
            sent += 1;
            got += m.len();
        }
        assert_eq!((sent, got), (1, 1), "the first goes at once");
        for n in 1..=60u64 {
            if let Some(m) = out.add(one(&format!("f{n}")), ms(n * 4)) {
                sent += 1;
                got += m.len();
            }
        }
        assert_eq!(sent, 1, "60 scores in 240 ms are no new message at all (250 ms gap)");
        got += out.flush().map_or(0, |m| m.len());
        assert_eq!(got, 61, "none is lost");
        assert!(out.flush().is_none(), "flushed is empty");
        assert_eq!(out.add(one("late"), ms(400)).map(|m| m.len()), Some(1), "after the gap the next goes");
    }

    /// #45 B2, review of 96984d6: a machine at red keeps chores queued, not workers
    /// asleep holding them, so an Open job still runs; green lets the chores go.
    #[test]
    fn at_red_an_open_job_still_runs_and_the_chores_wait_for_green() {
        let dir = folder("red", &["c1.jpg", "c2.jpg", "c3.jpg", "open.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        assert!(apply_band(&q, Band::Red, false), "red is red");
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        begin_quality(&q, &dir, Vec::new(), Box::new(|| {}));
        // The user opens a stack: its frame is promoted.
        q.reprioritise(|j| if j.photo.ends_with("open.jpg") { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
        eventually("the open frame to be measured at red", || measured.load(SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(measured.load(SeqCst), 1, "no chore ran at red");
        assert_eq!(q.len(), 3, "the three chores stay queued");
        assert!(!apply_band(&q, Band::Green, false));
        eventually("the chores to run once green", || measured.load(SeqCst) == 4);
        workers.stop();
    }

    /// JW's slow open after the Words model install (2026-11-15): a photo the user opens is measured ahead of a full backlog of
    /// background analysis (the embedding backlog). Asserted by POSITION, never by time (#998): the order jobs are taken in is recorded, and
    /// the on-screen photo, the last of the backlog, is taken within the jobs already in the workers' hands when it was asked for, not after the
    /// sixty. Deterministic on a loaded machine.
    #[test]
    fn an_on_screen_photo_is_served_ahead_of_a_full_analysis_backlog() {
        const WORKERS: usize = 2;
        let names: Vec<String> = (0..60).map(|i| format!("b{i:02}.jpg")).collect();
        let dir = folder("backlog", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let taken = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut env = stats_env(&published, &measured);
        let (order, count) = (taken.clone(), measured.clone());
        env.measure = Box::new(move |p| {
            order.lock().unwrap().push(p.file_name().unwrap().to_string_lossy().into_owned());
            count.fetch_add(1, SeqCst);
            std::thread::sleep(Duration::from_millis(20)); // an analysis job takes a moment, so the backlog is still there when the photo is asked for
            lib::measured_with_stats_probe(lib::ImageStats::default())
        });
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        begin_stats_batched(&q, &dir, &HashSet::new(), Box::new(|_| {}), 200, Duration::from_secs(3600), Duration::ZERO, Duration::ZERO);
        let workers = Workers::start(&q, WORKERS, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the backlog to be going", || taken.lock().unwrap().len() >= 4);
        let before = taken.lock().unwrap().len(); // jobs taken when the photo is asked for (a worker may take one more before the ask lands)
        q.reprioritise(|j| if j.photo.ends_with("b59.jpg") { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
        eventually("the on-screen photo to be measured", || taken.lock().unwrap().iter().any(|n| n == "b59.jpg"));
        let at = taken.lock().unwrap().iter().position(|n| n == "b59.jpg").unwrap();
        assert!(
            at < before + 2 * WORKERS,
            "the on-screen photo was taken {at}th, after {before} jobs were already taken (it would be 59th at the back of the line)"
        );
        eventually("the backlog to finish", || measured.load(SeqCst) == 60);
        workers.stop();
    }

    /// #1004: the camera-data pass is a job per photo: every photo is read once, the facts are stored in batches of 50 and the rest at the end,
    /// the end work runs once, and the count is what was read (an unreadable photo is done, not stalled, and is not counted).
    #[test]
    fn exif_jobs_read_each_photo_store_in_batches_and_end_once() {
        let names: Vec<String> = (0..120).map(|i| format!("e{i:03}.jpg")).collect();
        let dir = folder("exifjobs", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut env = stub_env(&published, &measured);
        let r = reads.clone();
        env.read_exif = Box::new(move |p| {
            r.fetch_add(1, SeqCst);
            (!p.to_string_lossy().ends_with("e007.jpg")).then(storylight_ingest::capture::ExifFacts::default)
        });
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        let (batches, ends) = (Arc::new(Mutex::new(Vec::<usize>::new())), Arc::new(AtomicUsize::new(0)));
        let (b, e) = (batches.clone(), ends.clone());
        let files: Vec<PathBuf> = names.iter().map(|n| Path::new(&dir).join(n)).collect();
        let rx = std::cell::RefCell::new(begin_exif(&q, &dir, &files, 10_041, false, Box::new(move |rows| b.lock().unwrap().push(rows.len())), Box::new(move || {
            e.fetch_add(1, SeqCst);
        })));
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the pass to end", || rx.borrow_mut().try_recv().map(|n| assert_eq!(n, 119, "119 read, the unreadable one not counted")).is_ok());
        assert_eq!(reads.load(SeqCst), 120, "each photo read once");
        assert_eq!(*batches.lock().unwrap(), vec![50, 50, 19], "batches of 50, the rest at the end");
        assert_eq!(ends.load(SeqCst), 1, "the end work ran once");
        workers.stop();
    }

    /// #1190: a pass that only re-reads sizes goes behind the collection's other chores, whenever they were queued.
    #[test]
    fn a_re_read_of_sizes_waits_behind_the_other_chores() {
        let dir = folder("exifreread", &["x.jpg"]);
        let q = WorkQueue::new();
        let files = vec![Path::new(&dir).join("x.jpg")];
        let _rx = begin_exif(&q, &dir, &files, 10_044, true, Box::new(|_| {}), Box::new(|| {}));
        q.push(Job { lane: Lane::Collection, photo: "c:/reread1190/chore.cr3".into(), collection: dir.clone(), want: Want { sharp: true, ..Default::default() }, order: CHORE_ORDER + 100_000 });
        let first = q.try_pop_up_to(Lane::Background).expect("two jobs");
        assert!(first.photo.ends_with("chore.cr3"), "the chore goes first: {}", first.photo);
    }

    /// #1004: the photo on screen has its camera data read ahead of a backlog of the collection (by position, not time: #998).
    #[test]
    fn an_on_screen_photo_has_its_exif_read_ahead_of_the_backlog() {
        const WORKERS: usize = 2;
        let names: Vec<String> = (0..60).map(|i| format!("x{i:02}.jpg")).collect();
        let dir = folder("exifahead", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let taken = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut env = stub_env(&published, &measured);
        let order = taken.clone();
        env.read_exif = Box::new(move |p| {
            order.lock().unwrap().push(p.file_name().unwrap().to_string_lossy().into_owned());
            std::thread::sleep(Duration::from_millis(20));
            Some(storylight_ingest::capture::ExifFacts::default())
        });
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        let files: Vec<PathBuf> = names.iter().map(|n| Path::new(&dir).join(n)).collect();
        let rx = std::cell::RefCell::new(begin_exif(&q, &dir, &files, 10_042, false, Box::new(|_| {}), Box::new(|| {})));
        let workers = Workers::start(&q, WORKERS, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the backlog to be going", || taken.lock().unwrap().len() >= 4);
        let before = taken.lock().unwrap().len();
        q.reprioritise(|j| if j.photo.ends_with("x59.jpg") { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
        eventually("the on-screen photo to be read", || taken.lock().unwrap().iter().any(|n| n == "x59.jpg"));
        let at = taken.lock().unwrap().iter().position(|n| n == "x59.jpg").unwrap();
        assert!(at < before + 2 * WORKERS, "the on-screen photo was read {at}th, after {before} were already read (59th at the back of the line)");
        eventually("the backlog to finish", || rx.borrow_mut().try_recv().is_ok());
        workers.stop();
    }

    /// #1004 measurement (not a test): the camera data of the files listed in EXIF_BENCH_LIST (one path a line), read as today (EXIF_BENCH_MODE=off:
    /// the folder pass's parallel reader) or as queue jobs (on: the real workers; the last 20 files are the screenful, at the Open lane; red: the
    /// band held red, so only those 20 run). Prints seconds to the first 20 files read (off), to the screenful (on/red) and to all.
    #[test]
    #[ignore = "measurement: set EXIF_BENCH_LIST and EXIF_BENCH_MODE"]
    fn exif_bench() {
        let (Ok(list), Ok(mode)) = (std::env::var("EXIF_BENCH_LIST"), std::env::var("EXIF_BENCH_MODE")) else { return };
        let files: Vec<PathBuf> = std::fs::read_to_string(list).unwrap().lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect();
        let screen: HashSet<String> = files.iter().rev().take(20).map(|p| p.to_string_lossy().into_owned()).collect();
        let t0 = Instant::now();
        let line = if mode == "off" {
            let first20 = Mutex::new(None::<f64>);
            let n = lib::exif_read_files(&files, &|n| {
                if n == 20 {
                    *first20.lock().unwrap() = Some(t0.elapsed().as_secs_f64());
                }
            });
            format!("off: {} files, first 20 read at {:.2} s, all {} read at {:.2} s", files.len(), first20.lock().unwrap().unwrap_or(f64::NAN), n, t0.elapsed().as_secs_f64())
        } else {
            let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
            let mut env = stub_env(&published, &measured);
            let screen_left = Arc::new(AtomicUsize::new(screen.len()));
            let screen_at = Arc::new(Mutex::new(None::<f64>));
            let (sl, sa, sc) = (screen_left.clone(), screen_at.clone(), screen.clone());
            env.read_exif = Box::new(move |p| {
                let f = std::panic::catch_unwind(|| storylight_ingest::capture::read_exif(p)).unwrap_or(None);
                if sc.contains(&*p.to_string_lossy()) && sl.fetch_sub(1, SeqCst) == 1 {
                    *sa.lock().unwrap() = Some(t0.elapsed().as_secs_f64());
                }
                f
            });
            let (q, env) = (WorkQueue::new(), Arc::new(env));
            if mode == "red" {
                apply_band(&q, Band::Red, false);
            }
            let dir = files[0].parent().unwrap().to_string_lossy().into_owned();
            let rx = std::cell::RefCell::new(begin_exif(&q, &dir, &files, 10_043, false, Box::new(|_| {}), Box::new(|| {})));
            q.reprioritise(|j| if screen.contains(&j.photo) { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
            let workers = Workers::start(&q, lib::work::default_workers(), {
                let env = env.clone();
                move |j| {
                    step(&j, &env);
                }
            });
            let t = Instant::now();
            while screen_at.lock().unwrap().is_none() && t.elapsed() < Duration::from_secs(600) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let at = screen_at.lock().unwrap().unwrap_or(f64::NAN);
            let all = if mode == "red" {
                f64::NAN
            } else {
                while rx.borrow_mut().try_recv().is_err() && t.elapsed() < Duration::from_secs(900) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                t0.elapsed().as_secs_f64()
            };
            workers.stop();
            format!("{mode}: {} files, the screenful (20) read at {at:.2} s, all read at {all:.2} s", files.len())
        };
        println!("EXIF_BENCH {line}");
        if let Ok(out) = std::env::var("EXIF_BENCH_OUT") {
            use std::io::Write;
            let _ = writeln!(std::fs::OpenOptions::new().create(true).append(true).open(out).unwrap(), "{line}");
        }
    }

    /// #1032: the hover card's answer: the queue's wants as the Tech Lead's kinds, running before queued for the same kind, the picture first, and
    /// a reason only when something is waiting.
    #[test]
    fn the_hover_answer_lists_the_kinds_with_their_state_and_why_they_wait() {
        let want = Want { exif: true, sharp: true, stats: true, raw_blown: true, ..Default::default() };
        let running = Want { sharp: true, ..Default::default() };
        let p = lib::work::Pending { queued: Some(want), running: Some(running), held: Some("health"), behind: true };
        let a = pending_json(Some(p), true, false, false);
        let kinds: Vec<(String, String)> = a["items"].as_array().unwrap().iter().map(|i| (i["kind"].as_str().unwrap().into(), i["state"].as_str().unwrap().into())).collect();
        let want_kinds: Vec<(String, String)> = [("picture", "queued"), ("exif", "queued"), ("sharp", "running"), ("stats", "queued"), ("clipping", "queued")].iter().map(|(k, s)| (k.to_string(), s.to_string())).collect();
        assert_eq!(kinds, want_kinds);
        assert_eq!(a["held"], "health", "a limit of the machine's state wins over being behind others");
        let b = pending_json(Some(lib::work::Pending { queued: Some(want), running: None, held: None, behind: true }), false, false, false);
        assert_eq!(b["held"], "place", "behind photos on screen");
        let c = pending_json(Some(lib::work::Pending { queued: None, running: Some(running), held: None, behind: false }), false, false, false);
        assert_eq!(c["held"], serde_json::Value::Null, "only running: nothing waits, so nothing is held");
        let d = pending_json(None, false, false, false);
        assert_eq!((d["items"].as_array().unwrap().len(), d["held"].clone()), (0, serde_json::Value::Null), "nothing left");
    }

    /// #1032 slice 2: the search embedding rides the analysis pass (the faces and people want) and has its state; Auto settings wait for the import's
    /// one change; an embedding nobody needs (model missing, or already stored) is not listed; Auto alone still makes the photo "not done".
    #[test]
    fn the_hover_answer_adds_the_embedding_with_the_analysis_pass_and_auto_while_it_is_coming() {
        let analysis = Want { subjects: true, signature: true, ..Default::default() };
        let queued = |w| Some(lib::work::Pending { queued: Some(w), running: None, held: None, behind: false });
        let kinds = |a: &serde_json::Value| -> Vec<String> { a["items"].as_array().unwrap().iter().map(|i| format!("{}:{}", i["kind"].as_str().unwrap(), i["state"].as_str().unwrap())).collect() };
        assert_eq!(kinds(&pending_json(queued(analysis), false, true, true)), ["subjects:queued", "embedding:queued", "signature:queued", "auto:queued"]);
        let running = Some(lib::work::Pending { queued: None, running: Some(analysis), held: None, behind: false });
        assert_eq!(kinds(&pending_json(running, false, true, false)), ["subjects:running", "embedding:running", "signature:running"]);
        assert_eq!(kinds(&pending_json(queued(analysis), false, false, false)), ["subjects:queued", "signature:queued"], "no embedding needed: not listed");
        assert_eq!(kinds(&pending_json(None, false, false, true)), ["auto:queued"], "Auto alone, nothing in the queue");
        assert_eq!(kinds(&pending_json(queued(Want { sharp: true, ..Default::default() }), false, true, false)), ["sharp:queued"], "an embedding is made only by an analysis pass");
        assert!(crate::commands::list::OFF_LANE.contains(&"photo.pending.list"), "it reads the stored record of the photo, so it runs off the lane (#1048)");
        let held = pending_json(None, false, false, true);
        assert_eq!(held["held"], serde_json::Value::Null, "Auto waits for the import, not for the queue: no reason is given");
    }

    /// #382: a nearly-full disk keeps the queue's chores back exactly as red does (every pass writes the catalog or the caches), with the
    /// processor green; an Open job still runs.
    #[test]
    fn on_a_full_disk_the_chores_wait_with_the_processor_green_and_an_open_job_still_runs() {
        let dir = folder("diskfull", &["c1.jpg", "c2.jpg", "c3.jpg", "open.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        assert!(apply_band(&q, Band::Green, true), "a full disk holds the chores though the processor is green");
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        begin_quality(&q, &dir, Vec::new(), Box::new(|| {}));
        q.reprioritise(|j| if j.photo.ends_with("open.jpg") { (Lane::Open, 0) } else { (Lane::Collection, j.order) });
        eventually("the open frame to be measured on a full disk", || measured.load(SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(measured.load(SeqCst), 1, "no chore ran on a full disk");
        assert_eq!(q.len(), 3, "the three chores stay queued");
        assert!(!apply_band(&q, Band::Green, false), "space freed");
        eventually("the chores to run once the disk has room", || measured.load(SeqCst) == 4);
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
        begin_quality(&q, &dir, Vec::new(), Box::new(|| {}));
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

    /// #45 B3a: a photo two passes both want is measured once, and each pass gets
    /// the measurement: the quality and stats passes of one collection, queued
    /// together, cost one decode a frame (the queue joins their jobs; a run hands
    /// the measurement to every pass that still wants the photo).
    #[test]
    fn a_photo_wanted_by_two_passes_is_measured_once() {
        let dir = folder("two-passes", &["a.jpg", "b.jpg", "c.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let stored = Arc::new(Mutex::new(Vec::<usize>::new()));
        let s = stored.clone();
        begin_quality(&q, &dir, Vec::new(), Box::new(|| {}));
        begin_stats(&q, &dir, &HashSet::new(), Box::new(move |rows| s.lock().unwrap().push(rows.len())));
        assert_eq!(q.len(), 3, "one job a photo, not one a pass");
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        let left = || registry().iter().filter(|r| canon(r.collection()) == canon(&dir)).count() == 0;
        eventually("both passes to finish", || published.lock().unwrap().iter().any(|m| m["done"] == true) && left());
        workers.stop();
        assert_eq!(measured.load(SeqCst), 3, "three photos, three measurements, not six");
        assert!(stored.lock().unwrap().is_empty(), "these frames have no tone measurement, so nothing is stored (no empty transaction)");
    }

    /// The tasks of the stats kind for the folder `dir` (a label ends in its name), oldest first.
    fn stats_tasks(dir: &str) -> Vec<crate::tasks::TaskInfo> {
        let base = crate::applog::base(dir).to_string();
        crate::tasks::list().into_iter().filter(|t| t.kind == "stats" && t.label.ends_with(&base)).collect()
    }

    /// Run every job on the queue now (a stub measures), so a small pass ends.
    fn run_queue(q: &WorkQueue, env: &Env) {
        while let Some(j) = q.try_pop_up_to(Lane::Background) {
            step(&j, env);
        }
    }

    /// #963: a chore that keeps finding a little work is ONE task. Twenty small stats batches 0.1 s apart make one task (one task/started, one
    /// task/done), which stays open while the work keeps coming and closes a linger after the last piece of it.
    #[test]
    fn twenty_small_stats_batches_are_one_task_that_closes_after_the_last() {
        let dir = folder("crumbs", &["a.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), stub_env(&published, &measured));
        let linger = Duration::from_millis(600);
        let store = || -> Box<dyn Fn(StatsRows) + Send + Sync> { Box::new(|_| {}) };
        for i in 0..20 {
            let name = format!("n{i}.jpg");
            std::fs::write(std::path::Path::new(&dir).join(&name), b"x").unwrap(); // one new frame a batch
            let skip: HashSet<String> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| !e.path().to_string_lossy().ends_with(&name)).map(|e| storylight_ingest::pathkey::key_from_path(&e.path())).collect();
            begin_stats_batched(&q, &dir, &skip, store(), SINK_ROWS, SINK_EVERY, Duration::ZERO, linger);
            run_queue(&q, &env);
            std::thread::sleep(Duration::from_millis(30));
        }
        let tasks = stats_tasks(&dir);
        assert_eq!(tasks.len(), 1, "twenty small batches are one task: found");
        assert_eq!(tasks[0].state, "running", "and it is still open while the work keeps coming");
        assert_eq!(tasks[0].total, 20, "its total grew as the work joined");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(stats_tasks(&dir)[0].state, "running", "it does not close until a linger has passed since the last piece of work");
        eventually("the task to close after the linger", || stats_tasks(&dir)[0].state == "done");
        assert_eq!(stats_tasks(&dir).len(), 1);
        eventually("the run to leave the registry", || registry().iter().all(|r| canon(r.collection()) != canon(&dir)));
    }

    /// #963: a user's action never joins a chore's task: another task of the same kind that is not a chore pass stays its own.
    #[test]
    fn a_users_action_never_joins_a_chores_task() {
        let dir = folder("crumbs-action", &["a.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), stub_env(&published, &measured));
        let action = crate::tasks::Active::start(&crate::tasks::Spec {
            kind: "stats",
            label: format!("Analyzing photos {}", crate::applog::base(&dir)),
            resource: crate::tasks::Resource::IndexCpu,
            class: crate::tasks::Class::Action,
            total: 1,
            writes_disk: false,
        });
        let chore = begin_stats_batched(&q, &dir, &HashSet::new(), Box::new(|_| {}), SINK_ROWS, SINK_EVERY, Duration::ZERO, Duration::from_millis(100));
        assert_ne!(chore, action.id(), "the chore pass made its own task");
        run_queue(&q, &env);
        eventually("the chore's task to close", || crate::tasks::list().iter().any(|t| t.id == chore && t.state == "done"));
        assert!(crate::tasks::list().iter().any(|t| t.id == action.id() && t.state == "running"), "the action's task was not touched");
        action.finish("done");
    }

    /// #45 B3a: the post-import analysis queues at Background (nothing on screen
    /// waits behind it), unless a pass of the same collection the user is looking at
    /// shares it; and it ends like the others.
    #[test]
    fn the_post_import_analysis_queues_at_background_and_ends() {
        let dir = folder("analysis", &["a.jpg", "b.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        begin_analysis(&q, &dir);
        assert_eq!(q.len_by_lane(), [0, 0, 0, 0, 2], "Background");
        assert_eq!(base_lane(&dir), Lane::Background);
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the analysis to be measured", || measured.load(SeqCst) == 2);
        eventually("the run to leave the registry", || registry().iter().all(|r| canon(r.collection()) != canon(&dir)));
        workers.stop();
    }

    /// #226 (#559 I2): photos queued as they land are measured while the copy goes on; the pass does not
    /// end when its list runs empty mid-copy, and ends when the copy does and the list is empty.
    #[test]
    fn photos_queued_as_they_land_are_measured_and_the_pass_ends_with_the_copy() {
        let dir = folder("landing", &["a.jpg", "b.jpg", "c.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        let in_registry = || registry().iter().any(|r| canon(r.collection()) == canon(&dir));
        let path = |n: &str| Path::new(&dir).join(n).to_string_lossy().into_owned();
        let landing = landing_on(&q, &dir);
        landing.add(&[path("a.jpg")]);
        eventually("the first photo to be measured", || measured.load(SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(100));
        assert!(in_registry(), "the copy is still going: an empty list is not the end");
        landing.add(&[path("a.jpg"), path("b.jpg")]); // a is announced twice: measured once
        eventually("the second", || measured.load(SeqCst) == 2);
        landing.end(false);
        eventually("the pass to end with the copy", || !in_registry());
        assert_eq!(measured.load(SeqCst), 2, "c.jpg never landed through this import and is not asked for");
        workers.stop();
    }

    /// #226: at the end of the copy the photos that never came through a batch (they were in the folder
    /// already, or their rows were not written) are queued too, so nothing the old whole-folder pass
    /// measured is left out.
    #[test]
    fn the_end_of_the_copy_queues_what_never_landed_through_a_batch() {
        let dir = folder("landing-rest", &["a.jpg", "b.jpg", "c.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let landing = landing_on(&q, &dir);
        landing.add(&[Path::new(&dir).join("a.jpg").to_string_lossy().into_owned()]);
        landing.end(true);
        assert_eq!(q.len(), 3, "the landed one and the two the listing found");
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("all three to be measured", || measured.load(SeqCst) == 3);
        eventually("the pass to end", || registry().iter().all(|r| canon(r.collection()) != canon(&dir)));
        workers.stop();
    }

    /// #226: while the copy goes on only LANDING_WINDOW landed photos are on the queue (the copy is what the
    /// person waits on); the next goes on as one is measured, and the rest the moment the copy ends.
    #[test]
    fn while_the_copy_goes_on_only_a_few_landed_photos_are_queued() {
        // Two more photos than the window, whatever the window is.
        let total = LANDING_WINDOW + 2;
        let names: Vec<String> = (0..total).map(|i| format!("p{i}.jpg")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = folder("landing-window", &name_refs);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stub_env(&published, &measured)));
        let path = |n: &str| Path::new(&dir).join(n).to_string_lossy().into_owned();
        let landing = landing_on(&q, &dir);
        let first: Vec<String> = names[..LANDING_WINDOW + 1].iter().map(|n| path(n)).collect();
        landing.add(&first);
        assert_eq!(q.len(), LANDING_WINDOW, "one more landed than the window holds, the window's worth queued");
        // one is measured: the next takes its place
        let job = q.try_pop_up_to(Lane::Background).unwrap();
        step(&job, &env);
        assert_eq!((measured.load(SeqCst), q.len()), (1, LANDING_WINDOW), "one measured, the next queued");
        landing.add(&[path(&names[total - 1])]);
        assert_eq!(q.len(), LANDING_WINDOW, "a late arrival waits its turn");
        landing.end(false);
        assert_eq!(q.len(), total - 1, "the copy is over: everything that waited is queued");
        while let Some(j) = q.try_pop_up_to(Lane::Background) {
            step(&j, &env);
        }
        assert_eq!(measured.load(SeqCst), total);
        assert!(registry().iter().all(|r| canon(r.collection()) != canon(&dir)), "and the pass ended");
    }

    /// #226: an import that ends in an error drops its pass, which ends once what is queued is measured
    /// (or at once when nothing is).
    #[test]
    fn a_pass_whose_import_failed_still_ends() {
        let dir = folder("landing-drop", &["a.jpg"]);
        let q = WorkQueue::new();
        let landing = landing_on(&q, &dir);
        assert!(registry().iter().any(|r| canon(r.collection()) == canon(&dir)));
        drop(landing);
        assert!(registry().iter().all(|r| canon(r.collection()) != canon(&dir)), "nothing was queued, nothing to wait for");
    }

    /// #1031: the subject merge's frames are a pass of the Collection lane whose jobs sit below every other order the queue hands out, and the pass runs its `then`
    /// once, when the last frame is in (a frame it was not asked for changes nothing).
    #[test]
    fn the_subject_merge_run_sits_below_every_order_and_runs_its_then_once_after_the_last_frame() {
        for other in [NEXT_ORDER, ASSISTANT_ORDER, CHORE_ORDER, RED_VISIBLE_ORDER, RED_COLLECTION_ORDER] {
            assert!(BOUNDARY_ORDER > other, "{BOUNDARY_ORDER} is not below {other}");
        }
        let dir = folder("boundary", &["a.jpg", "b.jpg"]);
        let files: Vec<PathBuf> = ["a.jpg", "b.jpg"].iter().map(|f| Path::new(&dir).join(f)).collect();
        let ran = Arc::new(AtomicUsize::new(0));
        let then = {
            let ran = ran.clone();
            Box::new(move || {
                ran.fetch_add(1, SeqCst);
            })
        };
        let run = BoundaryRun { body: Body::new("subject-merge", "Joining stacks of", &dir, &files), total: 2, then: Mutex::new(Some(then)) };
        assert!(run.lane() == Lane::Collection && run.order_base() == BOUNDARY_ORDER && !run.joins_the_running_one());
        let (m, env) = (lib::Measured::default(), Env::real());
        let name = |i: usize| files[i].to_string_lossy().into_owned();
        assert_eq!(run.record(&name(0), &m, &env), (true, false));
        assert_eq!(run.record(&dir, &m, &env), (false, false), "a frame it was not asked for");
        assert_eq!(run.record(&name(1), &m, &env), (true, true), "the last frame ends the pass");
        run.complete(&env);
        run.complete(&env);
        assert_eq!(ran.load(SeqCst), 1, "then ran once");
    }

    /// #45 B3b: a raw-check frame is a job on the queue: the driver waits for its
    /// answer, and under the red hold the frame waits too (no raw decode at red),
    /// then runs at green.
    #[test]
    fn a_raw_check_frame_waits_under_the_red_hold_and_runs_at_green() {
        let dir = folder("rawcheck", &["a.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let clips = Arc::new(AtomicUsize::new(0));
        let mut env = stub_env(&published, &measured);
        env.raw_clip = {
            let clips = clips.clone();
            Box::new(move |_| {
                clips.fetch_add(1, SeqCst);
                None
            })
        };
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        assert!(apply_band(&q, Band::Red, false));
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        let driver = {
            let (q, dir) = (q.clone(), dir.clone());
            std::thread::spawn(move || raw_clip_on(&q, &dir, &Path::new(&dir).join("a.jpg")))
        };
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(clips.load(SeqCst), 0, "no raw decode at red");
        assert!(!driver.is_finished(), "the driver is still waiting for its frame");
        assert!(!apply_band(&q, Band::Green, false));
        eventually("the raw frame to run at green", || clips.load(SeqCst) == 1);
        assert_eq!(driver.join().unwrap(), None, "the answer reaches the driver");
        assert_eq!(measured.load(SeqCst), 0, "a raw-only job measures nothing");
        workers.stop();
    }

    /// An environment whose every frame measures to a tone measurement.
    fn stats_env(published: &Published, measured: &Arc<AtomicUsize>) -> Env {
        let mut env = stub_env(published, measured);
        let count = measured.clone();
        env.measure = Box::new(move |_| {
            count.fetch_add(1, SeqCst);
            lib::measured_with_stats_probe(lib::ImageStats::default())
        });
        env
    }

    /// #45 B5: the stats rows are stored in transactions of 200, the rest when
    /// the pass ends, not one transaction for the whole collection; none lost.
    #[test]
    fn stats_rows_are_stored_in_batches_of_200_and_the_rest_at_the_end() {
        let names: Vec<String> = (0..450).map(|i| format!("f{i:03}.jpg")).collect();
        let dir = folder("sink", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stats_env(&published, &measured)));
        let batches = Arc::new(Mutex::new(Vec::<usize>::new()));
        let b = batches.clone();
        // only the SIZE decides here (#825): the production time limit would split a batch whenever a loaded machine was slow
        begin_stats_batched(&q, &dir, &HashSet::new(), Box::new(move |rows| b.lock().unwrap().push(rows.len())), 200, Duration::from_secs(3600), Duration::ZERO, Duration::ZERO);
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the pass to end and store its rows", || batches.lock().unwrap().iter().sum::<usize>() == 450 && q.pending() == 0);
        workers.stop();
        let mut sizes = batches.lock().unwrap().clone();
        sizes.sort();
        assert_eq!(sizes, [50, 200, 200], "two full batches as they gathered, the rest at the end");
    }

    /// #45 B5: rows that have waited `every` are stored without waiting for a full
    /// batch (so a slow pass doesn't keep them back for ever).
    #[test]
    fn stats_rows_that_have_waited_long_enough_are_stored_before_a_batch_fills() {
        let dir = folder("sink-time", &["a.jpg", "b.jpg", "c.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stats_env(&published, &measured)));
        let batches = Arc::new(Mutex::new(Vec::<usize>::new()));
        let b = batches.clone();
        begin_stats_batched(&q, &dir, &HashSet::new(), Box::new(move |rows| b.lock().unwrap().push(rows.len())), 1000, Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("the rows", || batches.lock().unwrap().iter().sum::<usize>() == 3 && q.pending() == 0);
        workers.stop();
        assert_eq!(batches.lock().unwrap().len(), 3, "each row went as soon as it had waited the (zero) limit, not in one batch of 3");
    }

    /// #45 B5 (review): rows that arrive instantly (frames already measured) still
    /// leave the writer free between batches: no two batches start closer than the
    /// gap, however fast they fill.
    #[test]
    fn batches_are_spaced_by_the_gap_even_when_rows_arrive_instantly() {
        let names: Vec<String> = (0..6).map(|i| format!("g{i}.jpg")).collect();
        let dir = folder("sink-gap", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let (q, env) = (WorkQueue::new(), Arc::new(stats_env(&published, &measured)));
        let starts = Arc::new(Mutex::new(Vec::<(Instant, Instant)>::new()));
        let st = starts.clone();
        // One row to a batch, so every row is a batch; each "store" takes 1 ms.
        let gap = Duration::from_millis(30);
        begin_stats_batched(
            &q,
            &dir,
            &HashSet::new(),
            Box::new(move |_rows| {
                let t = Instant::now();
                std::thread::sleep(Duration::from_millis(1));
                st.lock().unwrap().push((t, Instant::now()));
            }),
            1,
            Duration::from_secs(60),
            gap,
            Duration::ZERO,
        );
        let workers = Workers::start(&q, 4, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("six batches", || starts.lock().unwrap().len() == 6);
        workers.stop();
        let mut spans = starts.lock().unwrap().clone();
        spans.sort_by_key(|s| s.0);
        for w in spans.windows(2) {
            let between = w[1].0.duration_since(w[0].1);
            assert!(between >= gap, "a batch started {between:?} after the last ended, less than the {gap:?} gap");
        }
    }

    /// A fingerprint as a scan would get one, for a file named `name`.
    fn frame_of(path: &Path) -> Option<(lib::Frame, lib::Signature)> {
        let filename = path.file_name()?.to_string_lossy().into_owned();
        let frame = lib::Frame {
            path: path.to_string_lossy().into_owned(),
            filename,
            captured: "2026-10-26 06:00:00".into(),
            epoch: 0,
            mtime: 0,
            size: 1,
            phash: "0".into(),
            raw: false,
            ev: None,
            iso: None,
            unreadable: false,
        };
        Some((frame, lib::Signature::default()))
    }

    /// #45 Phase C: a grouping scan through the real queue and workers: every
    /// fingerprint streams into the scan's buffer, progress counts them, and the
    /// scan says when the last is in (the command then clusters the lot).
    #[test]
    fn a_scan_through_the_real_queue_streams_its_fingerprints_and_says_when_it_is_done() {
        let _own = lock(&FOCUS_TEST); // begin_scan sets the process-wide focus (#603)
        let dir = folder("scan", &["s1.jpg", "s2.jpg", "s3.jpg", "s4.jpg", "s5.jpg"]);
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let mut env = stub_env(&published, &measured);
        env.fingerprint = Box::new(frame_of);
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        let buf = Arc::new(lib::ScanBuffer::default());
        let progress = Arc::new(AtomicUsize::new(0));
        let files = lib::scan_files(&dir, &HashSet::new());
        assert_eq!(files.len(), 5);
        let rx = begin_scan(&q, &dir, &files, buf.clone(), progress.clone(), 9_000_001);
        let workers = Workers::start(&q, 2, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        rx.blocking_recv().expect("the scan says it is done");
        workers.stop();
        assert_eq!((buf.len(), progress.load(SeqCst)), (5, 5));
        assert_eq!(measured.load(SeqCst), 0, "a scan measures nothing");
        assert!(registry().iter().all(|r| canon(r.collection()) != canon(&dir)), "the scan left the registry");
        set_focus(&json!({ "screen": "home" }));
    }

    /// #45 Phase C (review): a scan's jobs go ahead of any chore of its collection,
    /// so a quality pass queued mid-scan does not start before the grouping reply.
    /// A frame both want is one job, at the scan's place; the chore-only ones follow.
    #[test]
    fn a_scan_is_served_before_the_chores_of_its_collection() {
        let _own = lock(&FOCUS_TEST);
        let dir = folder("scan-first", &["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"]);
        let q = WorkQueue::new();
        set_focus(&json!({ "screen": "home" }));
        begin_quality(&q, &dir, Vec::new(), Box::new(|| {})); // the chores first, as if asked mid-scan
        let files: Vec<PathBuf> = ["c.jpg", "d.jpg", "e.jpg"].iter().map(|n| Path::new(&dir).join(n)).collect(); // the scan handles the last three (a and b are already grouped)
        let _rx = begin_scan(&q, &dir, &files, Arc::new(lib::ScanBuffer::default()), Arc::new(AtomicUsize::new(0)), 9_000_002);
        let order: Vec<(String, bool)> = std::iter::from_fn(|| q.try_pop_up_to(Lane::Background))
            .map(|j| (Path::new(&j.photo).file_name().unwrap().to_string_lossy().into_owned(), j.want.signature))
            .collect();
        let names: Vec<&str> = order.iter().map(|o| o.0.as_str()).collect();
        assert_eq!(names, ["c.jpg", "d.jpg", "e.jpg", "a.jpg", "b.jpg"], "the scan's frames first, then the chore-only ones: {order:?}");
        assert!(order[..3].iter().all(|o| o.1) && order[3..].iter().all(|o| !o.1), "the scan's frames carry the fingerprint want: {order:?}");
        set_focus(&json!({ "screen": "home" }));
        registry().retain(|r| canon(r.collection()) != canon(&dir));
    }

    /// #225 (backend): the scan's files go in the order the photos were taken: the
    /// stored capture time first, the file's own time for the rest, then the name.
    #[test]
    fn capture_order_sorts_by_the_stored_time_then_the_files_own_then_the_name() {
        let dir = folder("order", &["z1.jpg", "y2.jpg", "x3.jpg", "b.jpg", "a.jpg", "c.jpg"]);
        let path = |n: &str| Path::new(&dir).join(n);
        let mut stored = HashMap::new();
        for (n, t) in [("z1.jpg", 300), ("y2.jpg", 100), ("x3.jpg", 200)] {
            stored.insert(canon(&path(n).to_string_lossy()), t);
        }
        // The files with no stored time go by the file's own time, whole seconds, then by name. The test sets those times itself: files
        // written one after the other get whatever seconds the clock was at, and a tick between "b" and "a" put b first (#715). "c" is
        // older than the other two and last by name, so the file time is shown to come before the name.
        let set_mtime = |n: &str, secs: u64| {
            let t = std::time::UNIX_EPOCH + Duration::from_secs(secs);
            std::fs::OpenOptions::new().write(true).open(path(n)).unwrap().set_modified(t).unwrap();
        };
        set_mtime("a.jpg", 1_000_000);
        set_mtime("b.jpg", 1_000_000);
        set_mtime("c.jpg", 999_000);
        let sorted = capture_order(["a.jpg", "b.jpg", "c.jpg", "x3.jpg", "y2.jpg", "z1.jpg"].iter().map(|n| path(n)).collect(), &stored);
        let names: Vec<String> = sorted.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["y2.jpg", "x3.jpg", "z1.jpg", "c.jpg", "a.jpg", "b.jpg"], "known times first (shot order), then by file time and name");
    }

    /// #225 (backend): after the first few fingerprints of a scan the partial holds the
    /// first frames of the shoot (the queue serves the jobs in capture order; a pool
    /// that finishes out of order had 2-3 of the first 10).
    #[test]
    fn the_first_partial_of_a_scan_holds_the_first_frames() {
        let _own = lock(&FOCUS_TEST); // begin_scan sets the process-wide focus (#603)
        let names: Vec<String> = (0..12).map(|i| format!("p{i:02}.jpg")).collect();
        let dir = folder("first-partial", &names.iter().map(String::as_str).collect::<Vec<_>>());
        let (published, measured) = (Published::default(), Arc::new(AtomicUsize::new(0)));
        let mut env = stub_env(&published, &measured);
        // A fingerprint takes a moment, and the later frames are the quicker ones, so a
        // pool that took them all at once would finish them out of order. The frames past
        // the seventh wait (bounded) until the test has read its partial, so a stall of
        // the test thread under load cannot let the whole shoot into the buffer first (#690).
        let partial_read = Arc::new(AtomicBool::new(false));
        env.fingerprint = Box::new({
            let partial_read = partial_read.clone();
            move |p| {
                let i: u64 = p.file_stem().unwrap().to_string_lossy()[1..].parse().unwrap();
                std::thread::sleep(Duration::from_millis(40 - i.min(11) * 3));
                if i >= 7 {
                    let t = Instant::now();
                    while !partial_read.load(SeqCst) && t.elapsed() < Duration::from_secs(5) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                frame_of(p)
            }
        });
        let (q, env) = (WorkQueue::new(), Arc::new(env));
        let buf = Arc::new(lib::ScanBuffer::default());
        // Handed over in reverse, as a directory listing could be; capture order puts them right.
        let mut files = lib::scan_files(&dir, &HashSet::new());
        files.reverse();
        let files = capture_order(files, &HashMap::new());
        let rx = begin_scan(&q, &dir, &files, buf.clone(), Arc::new(AtomicUsize::new(0)), 9_000_003);
        let workers = Workers::start(&q, 3, {
            let env = env.clone();
            move |j| {
                step(&j, &env);
            }
        });
        eventually("four fingerprints", || buf.len() >= 4);
        std::thread::sleep(Duration::from_millis(300)); // the test thread stalls, as it does on a loaded machine
        let first: Vec<String> = buf.cluster(&dir, &lib::StackingParams::default()).into_iter().flat_map(|g| g.frames).map(|f| f.filename).collect();
        assert!(first.len() >= 4, "{first:?}");
        partial_read.store(true, SeqCst);
        assert!(first.iter().all(|n| names[..7].contains(n)), "the first partial holds the first frames of the shoot: {first:?}");
        rx.blocking_recv().unwrap();
        workers.stop();
        set_focus(&json!({ "screen": "home" }));
    }

    /// #976: whether a photo is on screen is the open stack, the Develop photo or a visible stack, looked up by a key built in a reused
    /// buffer (so the lookup allocates nothing after a thread's first): the same answer for any spelling of the path.
    #[test]
    fn a_photo_is_on_screen_when_it_is_open_or_visible_whatever_the_spelling() {
        let _own = lock(&FOCUS_TEST);
        set_focus(&json!({ "screen": "library", "collection": "C:/Shoot", "open": ["C:/Shoot/1.CR3"], "visible": ["C:/Shoot/2.CR3"] }));
        assert_eq!(photo_on_screen("c:\\shoot\\1.cr3"), Some(true), "open, in another spelling");
        assert_eq!(photo_on_screen("C:/Shoot/2.CR3"), Some(true), "visible");
        assert_eq!(photo_on_screen("C:/Shoot/9.CR3"), Some(false), "neither");
        assert_eq!(collection_on_screen("c:\\shoot\\"), Some(true));
        assert_eq!(collection_on_screen("C:/Other"), Some(false));
        let mut buf = String::new();
        canon_into(&mut buf, "C:\\A\\B.CR3");
        assert_eq!(buf, canon("C:\\A\\B.CR3"), "the buffer's key is the canonical key");
        set_focus(&json!({ "screen": "home" }));
    }

    /// #976: what held a job, in the log's words: red, another lane limit by its name, a collection hold, the orange trickle, the jobs
    /// served first, or nothing.
    #[test]
    fn a_waits_reason_is_named_in_the_logs_words() {
        let info = |limit, held, served| lib::work::WaitInfo { waited: Duration::from_millis(5), lane_at_push: Lane::Collection, place_at_push: 0, lane_at_pop: Lane::Collection, limit, collection_held: held, served_meanwhile: served };
        let out = |ms| StepOutcome { kind: "stats", throttled: Duration::from_millis(ms) };
        assert_eq!(wait_reason(&info(Some("health"), false, 0), &out(0)), "health:red");
        assert_eq!(wait_reason(&info(Some("splash"), false, 0), &out(0)), "splash");
        assert_eq!(wait_reason(&info(None, true, 0), &out(0)), "collection-hold");
        assert_eq!(wait_reason(&info(None, false, 0), &out(200)), "health:orange");
        assert_eq!(wait_reason(&info(None, false, 7), &out(0)), "queue-behind:7");
        assert_eq!(wait_reason(&info(None, false, 0), &out(0)), "none");
        assert!(lane_on_screen(Lane::Action) && lane_on_screen(Lane::Open) && lane_on_screen(Lane::Visible));
        assert!(!lane_on_screen(Lane::Collection) && !lane_on_screen(Lane::Background));
    }
}

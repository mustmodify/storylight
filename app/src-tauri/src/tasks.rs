//! Background task registry.
//!
//! Every long-running operation registers itself here, so the app always knows
//! — and can show — what is queued, running, finished, or failed, with real
//! progress numbers. The UI subscribes to `tasks://changed` for its tasks
//! button; `tasks_list` answers on demand; and everything is mirrored to the
//! on-disk log, so status is fully visible even when the UI shows none of it.
//!
//! Deliberately simple: a mutexed Vec of small structs, capped so it can never
//! grow past a screenful. Tasks are milestones (a grouping scan, a sharpness
//! pass, an import) — never per-frame spam.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use storylight_metrics::{Band, Health, Score};
use tauri::Emitter;

use crate::applog;

/// Finished tasks kept around for the panel's recent-history section.
const KEEP: usize = 24;
/// Progress events are paced: at most one `tasks://changed` per this interval,
/// except state changes (start/finish/fail) which always emit.
use crate::coalesce::{Coalescer, Step};
const EMIT_EVERY_MS: u64 = 250;

#[derive(Serialize, Clone)]
pub struct TaskInfo {
    pub id: u64,
    /// Machine-readable kind: "stacking", "sharpness", …
    pub kind: String,
    /// Human label: "Stacking Maple Morning 25".
    pub label: String,
    /// The scarce resource this work leans on, and its priority class. Recorded
    /// at the call site; shown in the panel and read by the (deferred) scheduler
    /// throttle — the task record is where those fields live.
    pub resource: Resource,
    pub class: Class,
    /// "running" | "done" | "error".
    pub state: String,
    /// A running chore held (throttled) because its resource is red
    /// (it has not started its work yet). Shown in the panel as waiting, not
    /// as running at 0 / N.
    pub waiting: bool,
    /// The user can stop it (`task.cancel`, the Cancel button in the panel): it handed its flag to
    /// [`register_cancel`] and has not ended.
    pub cancellable: bool,
    pub done: usize,
    pub total: usize,
    /// Epoch milliseconds.
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    /// Result note ("87 groupings in 12.3 s") or the error message.
    pub detail: String,
    /// The last [`progress_step`] announced on the bus as `task/progress`.
    #[serde(skip)]
    announced_step: u8,
}

/// Coarse progress: how many fifths of `total` are done (0..=5), or 0 when
/// there is no total. The bus hears each step once, not every item.
fn progress_step(done: usize, total: usize) -> u8 {
    if total == 0 {
        return 0;
    }
    (done.min(total) * 5 / total) as u8
}

static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
static TASKS: Mutex<Vec<TaskInfo>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// The coalescing of `tasks://changed` ([`emit`]).
static EMITS: Coalescer = Coalescer::new(EMIT_EVERY_MS);

pub fn init(app: tauri::AppHandle) {
    let _ = APP.set(app);
}

/// The running app's handle (None before startup, and in a test): a row that sets a task going and must emit events needs it, and one that must ask the
/// render thread something (`develop.colormix.shares.get`) does too.
pub(crate) fn app() -> Option<&'static tauri::AppHandle> {
    APP.get()
}

/// [`app`] under the name the Color Mixer's row (#1081) was written with.
pub fn app_handle() -> Option<&'static tauri::AppHandle> {
    APP.get()
}

fn now_ms() -> u64 {
    crate::coalesce::now_ms()
}

pub fn list() -> Vec<TaskInfo> {
    TASKS.lock().map(|v| v.clone()).unwrap_or_default()
}

fn emit(force: bool) {
    // Every emit sends the whole task list, so however many tasks change at once the screen hears at most one every EMIT_EVERY_MS
    // (about 4 a second in all): a forced change (start, finish, fail, waiting) inside the window is not dropped but sent by a
    // trailing emit at its end; a progress tick inside the window is simply dropped.
    // JW's log, 2026-11-15: 57,793 pause/resume flips in 3.7 minutes, each a forced emit of a thousand tasks.
    match EMITS.step(now_ms(), force) {
        Step::Send => send_changed(),
        Step::Trail(wait) => {
            let _ = crate::spawn::spawn_named("tasks-emit", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
                std::thread::sleep(Duration::from_millis(wait));
                EMITS.trail_done(now_ms()); // stamps the time first, so an emit arriving now is inside the window, and only then lets another trailing one be asked for
                send_list();
            });
        }
        Step::Drop => {}
    }
}

fn send_changed() {
    EMITS.sent_at(now_ms());
    send_list();
}

fn send_list() {
    if let Some(app) = APP.get() {
        let _ = app.emit("tasks://changed", list());
    }
}

/// Register a task as running. Returns its id for progress/finish calls.
fn start(spec: &Spec) -> u64 {
    let id = NEXT_ID.fetch_add(1, Relaxed);
    if let Ok(mut v) = TASKS.lock() {
        v.push(TaskInfo {
            id,
            kind: spec.kind.into(),
            label: spec.label.clone(),
            resource: spec.resource,
            class: spec.class,
            state: "running".into(),
            waiting: false,
            cancellable: false,
            done: 0,
            total: spec.total,
            started_ms: now_ms(),
            finished_ms: None,
            detail: String::new(),
            announced_step: 0,
        });
        // Cap history: drop the oldest finished tasks first, never a running one.
        while v.len() > KEEP {
            match v.iter().position(|t| t.state != "running") {
                Some(i) => {
                    v.remove(i);
                }
                None => break,
            }
        }
    }
    // Announce it on the bus too (design §3). Milestone-shaped, so this is a
    // lifecycle event, not the paced progress the `tasks://changed` event carries
    // for the panel.
    crate::bus_bridge::publish(
        "task/started",
        serde_json::json!({ "id": id, "kind": spec.kind, "label": spec.label, "total": spec.total }),
    );
    // the event log (#818): each background pass and import step starts here, with the click that caused it when one is live
    crate::page_events::event(
        crate::applog::Event::new("task.start").n(spec.total as u64).extra(serde_json::json!({ "kind": spec.kind, "task": id, "class": format!("{:?}", spec.class).to_lowercase() })),
    );
    emit(true);
    id
}

/// Record a task's progress. The panel hears it paced (`tasks://changed`); the
/// bus hears `task/progress` at most once per 20 % step (a jump past two steps
/// announces the higher one), never at 100 %, since
/// `task/done` says that.
pub fn progress(id: u64, done: usize) {
    let mut announce = None;
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            t.done = done;
            let step = progress_step(done, t.total);
            if step > t.announced_step && step < 5 && t.state == "running" {
                t.announced_step = step;
                announce = Some(serde_json::json!({
                    "id": id,
                    "kind": t.kind,
                    "done": done,
                    "total": t.total,
                    "percent": u32::from(step) * 20,
                }));
            }
        }
    }
    if let Some(payload) = announce {
        crate::bus_bridge::publish("task/progress", payload);
    }
    emit(false);
}

/// Set a running task's denominator once its pass has counted its frames
/// (inside the job's closure, off the async runtime). The panel hears it at once.
pub fn set_total(id: u64, total: usize) {
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            t.total = total;
        }
    }
    emit(true);
}

/// The health pauses going on now (#976): the task, since when, why, and whether its collection was on screen when it began. A pause is
/// written as one `sched.wait` line when it ends (it replaces the `health.pause.start` / `health.pause.end` pair).
static PAUSES: Mutex<Vec<(u64, Instant, &'static str, Option<bool>)>> = Mutex::new(Vec::new());
/// The collection a task works on, where it says (#976: for "on screen" at a pause).
static SUBJECTS: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

/// Say which collection a task works on, so its health pauses know whether the user was looking at it.
pub fn set_subject(task: u64, collection_path: &str) {
    if let Ok(mut v) = SUBJECTS.lock() {
        v.retain(|(t, _)| *t != task);
        v.push((task, collection_path.to_string()));
    }
}

/// Mark a running task as held by the throttle (or released from it). `reason` names what holds it (`health:red`, `disk-full`) when
/// this is the throttle's own pause, which is measured (#976); the work queue's hold, which its jobs measure themselves, passes `None`.
fn set_waiting(id: u64, waiting: bool, reason: Option<&'static str>) {
    let mut kind = None;
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            if t.waiting != waiting {
                kind = Some(t.kind.clone());
            }
            t.waiting = waiting;
        }
    }
    // the event log (#976): a health pause is one `sched.wait` line, written when the throttle lets the task go
    if let Some(kind) = kind {
        let subject = SUBJECTS.lock().ok().and_then(|v| v.iter().find(|(t, _)| *t == id).map(|(_, s)| s.clone()));
        let on_screen = || subject.as_deref().and_then(crate::work::collection_on_screen);
        if waiting {
            if let (Some(reason), Ok(mut p)) = (reason, PAUSES.lock()) {
                p.retain(|x| x.0 != id);
                p.push((id, Instant::now(), reason, on_screen()));
            }
        } else if let Some((_, since, why, started_on_screen)) = PAUSES.lock().ok().and_then(|mut p| p.iter().position(|x| x.0 == id).map(|i| p.remove(i))) {
            crate::sched_wait::record(&crate::sched_wait::Wait {
                kind: &kind,
                subject_kind: if subject.is_some() { "collection" } else { "none" },
                subject: subject.as_deref().unwrap_or(""),
                collection: "",
                place: "none",
                reason: why,
                on_screen_start: started_on_screen,
                on_screen_end: on_screen(),
                place_at_push: 0,
                waited_ms: since.elapsed().as_secs_f64() * 1000.0,
                ran_ms: None,
            });
        }
    }
    emit(true);
}

pub fn finish(id: u64, detail: &str) {
    end(id, "done", detail);
}

pub fn fail(id: u64, err: &str) {
    end(id, "error", err);
}

fn end(id: u64, state: &str, detail: &str) {
    if let Ok(mut v) = SUBJECTS.lock() {
        v.retain(|(t, _)| *t != id);
    }
    if let Ok(mut p) = PAUSES.lock() {
        p.retain(|x| x.0 != id);
    }
    let mut line = None;
    let mut label = None;
    let mut ended: Option<(String, f64, usize, usize)> = None;
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            // A task reaches a terminal state exactly once. `Active`'s Drop is a
            // safety net (below); if the task already finished explicitly, the
            // Drop-triggered "error" must not overwrite the real outcome.
            if t.state != "running" {
                return;
            }
            t.state = state.into();
            t.finished_ms = Some(now_ms());
            t.detail = detail.into();
            if t.total > 0 && state == "done" {
                t.done = t.total;
            }
            label = Some(t.label.clone());
            ended = Some((t.kind.clone(), now_ms().saturating_sub(t.started_ms) as f64, t.done, t.total));
            line = Some(format!("task {state}: {} — {detail}", t.label));
        }
    }
    if let Some((kind, ms, done, total)) = ended {
        // the event log (#818): how long the task took, how far it got, and how it ended
        crate::page_events::event(
            crate::applog::Event::new("task.end").ms(ms).n(done as u64).extra(serde_json::json!({ "kind": kind, "task": id, "state": state, "total": total })),
        );
    }
    if let Some(l) = line {
        if state == "error" {
            applog::warn("proc", &l);
        } else {
            applog::proc(&l);
        }
    }
    // A terminal outcome on the bus — this is the message other backend
    // subscribers (a future re-cluster reactor; the Tasks presence row) will act
    // on. Only published when this call actually settled the task (an already-
    // settled task returned above), so it fires exactly once per task.
    // A task that ended has nothing left to cancel.
    forget_cancel(id);
    if let Some(label) = label {
        crate::bus_bridge::publish(
            &format!("task/{state}"),
            serde_json::json!({ "id": id, "label": label, "detail": detail }),
        );
    }
    emit(true);
}

// ---------------------------------------------------------- the standard interface
//
// One way to run background work, replacing the five ad-hoc spawns the codebase
// grew (`index_pool`, global rayon, `spawn_blocking`, bare `thread::spawn`, one
// semaphore). A caller declares *what the work needs* (a `Spec`) and hands over a
// closure; this module registers the task, runs it, and records its terminal
// outcome — success, failure, or a panic/cancel — exactly once.
//
// What this module does with them: `Resource` picks the health score a chore is held
// on and `Class` decides whether it is held at all (see the throttle below: a chore
// waits at red and trickles at orange, an action never waits). Per-photo work has its
// own queue (`work.rs`); the AIMD cap of design §7 is not built. Every unit here
// still runs on the blocking pool.

/// Which scarce thing a unit of work leans on: it picks the health score the throttle
/// holds a chore on (`score_for`), and `GpuDecode` is also capped by a semaphore
/// (`acquire`).
///
/// The taxonomy is complete on purpose: `CatalogWrite` has no producer yet — it
/// arrives when the mutations refactor wraps catalog writes as serialized tasks
/// — but the model reads clearly with it present.
#[allow(dead_code)]
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    /// CPU-bound indexing and analysis (fingerprint, sharpness): the grouping scan on `library::index_pool`, the
    /// analysis chores on `chore_pool` or the work queue (#263).
    IndexCpu,
    /// GPU / raw decode (thumbnail generation, demosaic).
    GpuDecode,
    /// A catalog write — must serialize (the depth-1 write lane).
    CatalogWrite,
    /// Plain blocking disk/network I/O.
    Io,
}

/// Priority class. An action is something the user is waiting on right now; a
/// chore is background upkeep. An action is never held by the throttle; a chore
/// waits at red and trickles at orange. Actions today are the user-started jobs
/// (move photos to a new collection, bracket detection, an import's copy).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Action,
    Chore,
}

/// What a unit of work declares about itself.
pub struct Spec {
    /// Machine-readable kind for the Tasks panel: "stacking", "sharpness", …
    pub kind: &'static str,
    /// Human label: "Sharpness Maple Morning 25".
    pub label: String,
    pub resource: Resource,
    pub class: Class,
    /// Progress denominator, or 0 when there isn't a meaningful one.
    pub total: usize,
    /// The work writes the catalog or the disk's caches (thumbnails, records). A chore that does is held while the disk is nearly full,
    /// whatever its own resource's band says, and counts as a disk waiter so the banner says so (#382; JW: "a full disk stops tasks").
    /// An action is never held.
    pub writes_disk: bool,
}

/// A registered, running task. Holds the guarantee that a terminal outcome is
/// recorded exactly once: call `finish`/`fail` explicitly, or let `Drop` record
/// an error. The Drop path is what covers `?`-early-return, cancellation, and —
/// the one that matters here — a `rawler` panic, which unwinds past any explicit
/// cleanup but still runs Drop (design §4/§5).
pub struct Active {
    id: u64,
    settled: bool,
}

impl Active {
    /// Register a task as running and take its handle.
    pub fn start(spec: &Spec) -> Active {
        Active {
            id: start(spec),
            settled: false,
        }
    }

    /// This task's registry id, for reporting progress from a concurrent ticker
    /// (see the grouping scan) via `tasks::progress`.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Record success and consume the handle.
    pub fn finish(mut self, detail: &str) {
        self.settled = true;
        finish(self.id, detail);
    }

    /// Record failure and consume the handle.
    pub fn fail(mut self, err: &str) {
        self.settled = true;
        fail(self.id, err);
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        if !self.settled {
            // Dropped without an explicit outcome: an early return or a cancel, or a
            // panic unwinding through it, which is its own outcome (MSG-26). `end` no-ops
            // if the task already settled, so this only fires for a genuine loose end.
            end(self.id, "error", if std::thread::panicking() { "panicked" } else { "cancelled" });
        }
    }
}

// ---------------------------------------------------------- resource admission
//
// A cap on how many units of a scarce resource run at once — distinct from the
// milestone registry above, which is for named, screen-worthy tasks. This lane
// bounds high-frequency work (thumbnail decodes) that must never spam the
// registry. Only GpuDecode is capped today, at the value the old `THUMB_GEN_SEM`
// used; the rest are uncapped until the scheduler adds per-resource queues
// (design §7 / TODO #45).

/// A decode permit from a ranked gate (#987). Held for the decode and dropped; nothing reads inside it.
#[allow(dead_code)]
pub enum Admission {
    Ranked(crate::ranked_gate::RankedPermit),
    /// A deep-denoise strip: its place in the one-at-a-time deep line, and the graphics permit it holds while it runs (#987 B4).
    Deep(crate::ranked_gate::RankedPermit, crate::ranked_gate::RankedPermit),
}

/// Cold GPU/raw decodes in flight at once: four permits (the floor), handed to the best-placed waiter, not the first in line (#987). Four keeps a
/// first-scroll burst of ~40 tiles from saturating disk and CPU; cache hits acquire nothing.
static GPU_RANKED: crate::ranked_gate::RankedGate =
    crate::ranked_gate::RankedGate::new_with(DECODE_FLOOR, crate::work::permit_rank, storylight_metrics::place::PASS_OVER_CAP, Some(decode_limit_now)).counted_in(&PROCESSOR);

/// The one budget of running work on the processor (#983 S3): every pool that is wired counts what it runs here, and the permits above a pool's
/// floor are given only while the others leave room under the cap. The cap starts unbounded (today's behaviour) until the first health sample sets
/// it from the machine and what other programs use ([`note_processor_share`]).
pub static PROCESSOR: storylight_metrics::budget::Budget = storylight_metrics::budget::Budget::new(usize::MAX / 2);

/// How often a background batch asks again whether the processor budget has room, and the longest it waits before it runs anyway (#983 S3).
pub const ROOM_POLL: std::time::Duration = std::time::Duration::from_millis(100);
pub const ROOM_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(5);

/// Wait, on a thread that is already background, until the processor budget has room, for at most `cap`; then go on anyway (never starve a batch).
/// Returns how long it waited when it had to run anyway (the baseline run reads this), None when there was room. NEVER call this on the command
/// lane, a Tauri command thread, or the window or render thread.
fn wait_for_room_in(budget: &storylight_metrics::budget::Budget, counted_self: bool, poll: std::time::Duration, cap: std::time::Duration) -> Option<std::time::Duration> {
    let t = Instant::now();
    // a caller that already counts itself (a sl-work worker, inside its job) must not wait on its own unit
    while budget.used().saturating_sub(counted_self as usize) >= budget.cap() {
        if t.elapsed() >= cap {
            return Some(t.elapsed());
        }
        std::thread::sleep(poll);
    }
    None
}

/// [`wait_for_room_in`] on the one processor budget, logging when the cap expired ("ran anyway after N s").
pub fn wait_for_room(what: &str, counted_self: bool) {
    if let Some(waited) = wait_for_room_in(&PROCESSOR, counted_self, ROOM_POLL, ROOM_WAIT_CAP) {
        applog::sys(&format!("{what}: ran anyway after {:.1} s, the processor budget stayed full", waited.as_secs_f32()));
    }
}

/// The health sample says other programs use `others_percent` of the processor: set the cap, and serve waiters when it rose.
pub fn note_processor_share(others_percent: f32) {
    static COUNTER: std::sync::Once = std::sync::Once::new();
    // the index pool's running tasks count in the same budget (the library has no dependency on the metrics crate, so it asks through a hook)
    COUNTER.call_once(|| storylight_library::set_index_counter(|up| if up { PROCESSOR.add(1) } else { PROCESSOR.release(1) }));
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let was = PROCESSOR.cap();
    let now = storylight_metrics::budget::processor_cap(cores, others_percent / 100.0);
    PROCESSOR.set_cap(now);
    if now > was {
        GPU_RANKED.nudge();
    }
    // every sample, not only when the cap moves: the decode gate's permits count in the same budget and do not wake the queue themselves
    crate::work::recheck_budget();
}

/// How many graphics jobs (the render fill, `rendered://`, deep denoise) run at once when ranked permits are on (#987 B4). Slice 5 of #980
/// measured one render fill as HEAVY on the frame stand-in, so more than a couple only fights the frame; a thumbnail is FREE up to four.
/// One number, set by the Tech Lead's budget; the decode gate keeps today's four.
pub const GRAPHICS_PERMITS: usize = 2;

/// The graphics gate: its own permits, so a run of fills and renders never holds the ones thumbnails wait for (and the other way round).
static GRAPHICS_RANKED: crate::ranked_gate::RankedGate = crate::ranked_gate::RankedGate::new(GRAPHICS_PERMITS, crate::work::permit_rank, storylight_metrics::place::PASS_OVER_CAP);

/// How many deep-denoise strips hold graphics permits at once. A strip holds its permit for a long time, so two of them would leave the
/// on-screen renders and fills none; one leaves them the other (#987 B4, Code Reviewer).
pub const DEEP_PERMITS: usize = 1;

/// The deep-denoise line: a strip takes a place here BEFORE it asks the graphics gate, so at most [`DEEP_PERMITS`] of the graphics permits are ever held by strips.
static DEEP_RANKED: crate::ranked_gate::RankedGate = crate::ranked_gate::RankedGate::new(DEEP_PERMITS, crate::work::permit_rank, storylight_metrics::place::PASS_OVER_CAP);

/// A permit from the ranked gates for `kind`: deep denoise through its own line first, everything else through its gate.
async fn acquire_ranked(kind: &str, photo: Option<&str>) -> Admission {
    if kind == "deep-denoise" {
        let deep = DEEP_RANKED.acquire(photo).await;
        Admission::Deep(deep, GRAPHICS_RANKED.acquire(photo).await)
    } else {
        Admission::Ranked(ranked_gate_for(kind).acquire(photo).await)
    }
}

/// Work that draws on the graphics card, by what is waiting: the rendered picture, the render fill, the deep denoise. A thumbnail miss (and
/// anything else) is a decode.
fn is_graphics(kind: &str) -> bool {
    matches!(kind, "rendered" | "fill" | "deep-denoise")
}

/// The decode gate's own number of permits, and the most a thumbnail request may use while the machine can spare them (#983 D1). Slice 5 of
/// #980 measured the frame stand-in as FREE up to four thumbnail workers and LIGHT at six (idle; FREE under a build), HEAVY from eight.
pub const DECODE_FLOOR: usize = 4;
pub const DECODE_CEILING: usize = 6;

/// The drives the cost harness has measured thumbnails on (slice 5 ran on E: only, and on a hot cache). A thumbnail on any other drive keeps the
/// floor until a cold per-drive run says otherwise; the Tech Lead adds a drive here when it has been measured.
pub const MEASURED_DRIVES: [&str; 1] = ["E:"];

/// Whether the processor is healthy enough (Teal or Green) for thumbnail requests to use the ceiling. Written from the health sample.
static DECODE_HEALTHY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Is this photo's path on a drive thumbnails have been measured on?
fn drive_measured(photo: &str) -> bool {
    // an extended-length path (\\?\E:\...) names the drive after its prefix; a network path (\\server\..., \\?\UNC\...) names none
    let p = photo.strip_prefix("\\\\?\\").unwrap_or(photo);
    let b = p.as_bytes();
    // "X:" followed by a separator: "E:a.arw" is relative to a drive's current folder, which we do not read as a place on the drive
    if b.len() < 3 || b[1] != b':' || !(b[2] == b'\\' || b[2] == b'/') || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let drive = format!("{}:", b[0] as char);
    MEASURED_DRIVES.iter().any(|d| d.eq_ignore_ascii_case(&drive))
}

/// How many permits a thumbnail of `photo` may use on the decode gate: the ceiling on a measured drive while the machine is healthy, the floor
/// otherwise (and at yellow, orange, red or unknown: red behaves as today).
fn decode_limit(photo: Option<&str>, healthy: bool) -> usize {
    decode_limit_in(photo, healthy, usize::MAX)
}

/// [`decode_limit`] with `room` units of the processor budget left for the decode gate (the cap less what the OTHER pools run). The floor is never
/// cut by the budget (red behaves as today, JW 211); permits above it are given only while there is room.
fn decode_limit_in(photo: Option<&str>, healthy: bool, room: usize) -> usize {
    // The per-drive table (#983 S2). The drive's kind comes from a cached probe that never blocks (Unknown until it answers), so this is safe on
    // the permit's hot path; today's numbers are unchanged: the ceiling only on a measured drive, the floor everywhere else.
    let Some(photo) = photo else { return DECODE_FLOOR };
    let c = storylight_metrics::drive::counts(storylight_metrics::drive::kind_of(photo), drive_measured(photo));
    if healthy {
        c.ceiling.min(room).max(c.floor).max(DECODE_FLOOR)
    } else {
        c.floor.max(DECODE_FLOOR)
    }
}

/// The decode gate's limit for a request, from the live health.
fn decode_limit_now(photo: Option<&str>) -> usize {
    let others = PROCESSOR.used().saturating_sub(GPU_RANKED.in_flight());
    decode_limit_in(photo, DECODE_HEALTHY.load(std::sync::atomic::Ordering::SeqCst), PROCESSOR.cap().saturating_sub(others))
}

/// The health sample says the processor is in `band`: record whether thumbnails may use the ceiling, and serve waiters at once when it rose.
pub fn note_decode_band(band: Band) {
    let healthy = matches!(band, Band::Teal | Band::Green);
    let was = DECODE_HEALTHY.swap(healthy, std::sync::atomic::Ordering::SeqCst);
    if let Some(line) = decode_limit_note(was, healthy) {
        applog::sys(&line); // once per band change, so the log shows when the ceiling was in use
    }
    if healthy && !was {
        GPU_RANKED.nudge();
    }
}

/// The log line for a change of the decode limit's state (none when nothing changed).
fn decode_limit_note(was: bool, now: bool) -> Option<String> {
    match (was, now) {
        (false, true) => Some(format!("decode limit {DECODE_CEILING} (floor {DECODE_FLOOR}, ceiling {DECODE_CEILING} on measured drives): processor healthy")),
        (true, false) => Some(format!("decode limit {DECODE_FLOOR}: processor no longer healthy")),
        _ => None,
    }
}

/// A startup wait that is a condition, not a guess (#983 D2c): wait for the splash to be gone, then while the processor is at red. What
/// used to be a fixed "sleep 90 seconds and hope the app has settled". `pause` is one poll's rest. Call it only on a thread that may sleep.
pub fn settle(splash_wait: impl Fn(), band: impl Fn() -> Band, pause: impl Fn()) {
    splash_wait();
    while band() == Band::Red {
        pause();
    }
}

/// [`settle`] with the app's own splash, health and a 5 s poll.
pub fn wait_after_splash_unless_red() {
    settle(crate::splash::wait, || band_for(Resource::IndexCpu), || std::thread::sleep(Duration::from_secs(5)));
}

/// The ranked gate a waiter of this kind joins.
fn ranked_gate_for(kind: &str) -> &'static crate::ranked_gate::RankedGate {
    if is_graphics(kind) {
        &GRAPHICS_RANKED
    } else {
        &GPU_RANKED
    }
}

/// Acquire an admission permit for `resource`, held for as long as the returned
/// guard lives. Uncapped resources return `None` immediately (nothing to hold).
pub async fn acquire(resource: Resource) -> Option<Admission> {
    acquire_as(resource, "other", None).await
}

/// [`acquire`] that also counts how long the permit took (#976): `kind` is what is waiting (`thumb`, `rendered`, `fill`) and `photo`
/// its photo, so the roll-up can say whether the tile was on screen when it asked and when it was served. The wait is counted apart
/// from the decode that follows. Cost per wait: two on-screen lookups (no allocation after a thread's first), two clock reads and
/// four atomic adds.
pub async fn acquire_as(resource: Resource, kind: &'static str, photo: Option<&str>) -> Option<Admission> {
    match resource {
        Resource::GpuDecode => {
            let queued = storylight_flight::now_us();
            let began = Instant::now();
            let on_screen_start = photo.and_then(crate::work::photo_on_screen);
            if let Some(p) = photo {
                crate::sched_wait::note_run(kind, p); // #985: a cold decode of this kind for this photo, and was it done before
            }
            let permit = Some(acquire_ranked(kind, photo).await);
            storylight_flight::record_over("queue.gpu-decode", "wait", queued, QUEUE_SPAN_MIN_US); // the timeline's Waiting lane (#817)
            let waited_ms = began.elapsed().as_secs_f64() * 1000.0;
            let on_screen_end = photo.and_then(crate::work::photo_on_screen);
            if waited_ms > crate::sched_wait::LINE_OVER_MS && !crate::sched_wait::ROLLED_ONLY.contains(&kind) {
                // a kind that gets its own line (the path is hashed, not logged); the rare long wait, so building it is fine
                crate::sched_wait::record(&crate::sched_wait::Wait {
                    kind,
                    subject_kind: "photo",
                    subject: &storylight_ingest::pathkey::canon(photo.unwrap_or("")),
                    collection: "",
                    place: "permit",
                    reason: "permit-busy",
                    on_screen_start,
                    on_screen_end,
                    place_at_push: 0,
                    waited_ms,
                    ran_ms: None,
                });
            } else {
                crate::sched_wait::count_at(kind, on_screen_start, on_screen_end, waited_ms, crate::work::photo_place_number(photo)); // with its place (#1016)
            }
            permit
        }
        Resource::IndexCpu | Resource::CatalogWrite | Resource::Io => None,
    }
}

// ---------------------------------------------------- throttling chores on machine health
//
// Throttling (design §7): decide whether a unit of work may run *now*,
// given machine health. This is the first actuation on top of the `metrics`
// sensor + the `health` monitor service — the AIMD cap is not built, and per-photo
// work has its own queue (`work.rs`); this is the admission decision for the jobs
// and chores started through `run_job`.
//
// Ordered by the priority order, exactly as the design states it: an **action**
// never waits (principle 3 sits above principle 2), so it returns immediately;
// a **chore** consults the health score for the resource it needs and yields
// when the machine is under pressure (principle 2 — be a good neighbour).

/// The score that throttles a chore on a resource: the worse of that resource's
/// own subsystem and memory, which is always global (design §7, review O1).
/// Strictly **per resource**: a GPU at F must not throttle a catalog write that
/// touches no GPU. `Unknown` is excluded by `worst`, so a subsystem we cannot
/// read never throttles (review O5). A method on `Health` (JW's name), through a
/// trait because `Resource` lives in this file, not in the metrics crate.
trait ScoreFor {
    fn score_for(&self, resource: Resource) -> Score;
}

impl ScoreFor for Health {
    fn score_for(&self, resource: Resource) -> Score {
        let own = match resource {
            Resource::IndexCpu => self.holds_processor_score(), // the machine less our own share (#1008)
            Resource::GpuDecode => self.vram_pressure.score,
            // A catalog write and plain I/O are bounded by the disk, not the CPU/GPU.
            Resource::CatalogWrite | Resource::Io => self.disk_free.score,
        };
        storylight_metrics::worst([own, self.memory.score])
    }
}

/// What a chore should do for a given health band — factored out of [`throttle_for_job`] so
/// the stop/resume decision is unit-testable without the health service or the
/// sleeps. `Execute` at green/yellow/teal (and on `Unknown` — never throttle on missing
/// data); `Trickle` at orange; `Wait` at red, **however long the chore has
/// already waited**. There is no time-based escape: JW 2026-08-23, "No chores
/// when red." (This replaced the review's forward-progress floor, §15 C5+O4,
/// which admitted a chore after 20 s at red.) The **resume** is exactly this:
/// the first call after the band clears red returns `Execute` (or `Trickle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThrottleStrategy {
    Execute,
    Trickle,
    Wait,
}

fn throttle_strategy(band: Band) -> ThrottleStrategy {
    match band {
        Band::Red => ThrottleStrategy::Wait,
        Band::Orange => ThrottleStrategy::Trickle,
        _ => ThrottleStrategy::Execute, // green / yellow / teal / unknown
    }
}

/// How long the band a waiting chore is throttled on must have been red,
/// continuously, before the UI tells the user background work is on hold
/// (JW 2026-08-23: "FYI: machine has been low on resources for 15 minutes...").
pub const RED_NOTICE_AFTER: Duration = Duration::from_secs(15 * 60);

const RESOURCES: [Resource; 4] = [Resource::IndexCpu, Resource::GpuDecode, Resource::CatalogWrite, Resource::Io];

fn slot(r: Resource) -> usize {
    match r {
        Resource::IndexCpu => 0,
        Resource::GpuDecode => 1,
        Resource::CatalogWrite => 2,
        Resource::Io => 3,
    }
}

/// Chores currently parked at red, per resource. Incremented when a chore
/// starts waiting at red, decremented when it is admitted (see [`RedWaiter`]).
static RED_WAITERS: [std::sync::atomic::AtomicUsize; 4] = [
    std::sync::atomic::AtomicUsize::new(0),
    std::sync::atomic::AtomicUsize::new(0),
    std::sync::atomic::AtomicUsize::new(0),
    std::sync::atomic::AtomicUsize::new(0),
];

/// The same waiters as [`RED_WAITERS`], counted with a peak for the Efficiency tab's "Waiting in line" (#765).
fn red_lines() -> &'static [Arc<storylight_bus::Gauge>; 4] {
    static LINES: OnceLock<[Arc<storylight_bus::Gauge>; 4]> = OnceLock::new();
    LINES.get_or_init(|| std::array::from_fn(|_| Arc::new(storylight_bus::Gauge::default())))
}

/// Let the bus report how many chores wait at red for each resource, with its own queues (#765). Call once at startup.
pub fn adopt_throttle_gauges() {
    for r in RESOURCES {
        storylight_bus::bus().adopt_gauge(&format!("throttle:{}", resource_name(r)), red_lines()[slot(r)].clone());
    }
}

fn resource_name(r: Resource) -> &'static str {
    match r {
        Resource::IndexCpu => "indexing",
        Resource::GpuDecode => "decode",
        Resource::CatalogWrite => "catalog writes",
        Resource::Io => "disk",
    }
}

/// A wait in a queue shorter than this is not a bar on the timeline's Waiting lane (#817).
const QUEUE_SPAN_MIN_US: u64 = 50_000;

/// Holds a slot in [`RED_WAITERS`] while a chore waits at red; Drop releases it
/// (including on a panic unwinding through the throttle).
struct RedWaiter(usize);
impl RedWaiter {
    fn new(r: Resource) -> Self {
        let i = slot(r);
        RED_WAITERS[i].fetch_add(1, Relaxed);
        red_lines()[i].join();
        RedWaiter(i)
    }
}
impl Drop for RedWaiter {
    fn drop(&mut self) {
        RED_WAITERS[self.0].fetch_sub(1, Relaxed);
        red_lines()[self.0].leave();
    }
}

/// Why background work is on hold, for the banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedNotice {
    /// The machine has been low on resources for [`RED_NOTICE_AFTER`].
    Busy,
    /// The disk is nearly full. A disk or catalog-write chore is waiting, and
    /// the storage score (which is free space) is red. Shown at once, since a
    /// full disk doesn't recover by itself (JW 2026-08-23: "a full disk stops
    /// tasks: I'm fine with this").
    DiskFull,
}

impl RedNotice {
    /// The word the `health://tick` payload carries as `redReason`.
    pub fn as_str(self) -> &'static str {
        match self {
            RedNotice::Busy => "busy",
            RedNotice::DiskFull => "disk",
        }
    }
}

/// Since when each resource's `score_for` has been red, continuously — fed one
/// health sample at a time. Pure (no globals, the clock is passed in) so the
/// 15-minute rule is unit-testable.
#[derive(Default)]
struct RedClock {
    since: [Option<Instant>; 4],
    /// The disk is nearly full: the storage score went red and hasn't yet
    /// climbed back to [`DISK_FULL_CLEARS_AT`].
    disk_full: bool,
}

impl RedClock {
    /// Record one sample: a resource whose `score_for` band is red keeps (or starts)
    /// its clock; any other band, `Unknown` included, resets it.
    fn observe(&mut self, health: &Health, now: Instant) {
        for r in RESOURCES {
            let i = slot(r);
            self.since[i] = if health.score_for(r).band() == Band::Red {
                self.since[i].or(Some(now))
            } else {
                None
            };
        }
        // Hysteresis: a score hovering at the red line would otherwise flip the
        // banner on and off with every sample.
        self.disk_full = match health.disk_free.score.points() {
            None => false,
            Some(_) if health.disk_free.score.band() == Band::Red => true,
            Some(p) => self.disk_full && p < DISK_FULL_CLEARS_AT,
        };
    }

    /// What the banner should say, if anything. A full disk with a disk or
    /// catalog-write chore waiting comes first, at once. Otherwise: some
    /// resource has a chore waiting on it AND its band has been red for at
    /// least [`RED_NOTICE_AFTER`].
    fn notice(&self, waiting: [usize; 4], now: Instant) -> Option<RedNotice> {
        let disk_waiting = waiting[slot(Resource::Io)] > 0 || waiting[slot(Resource::CatalogWrite)] > 0;
        if self.disk_full && disk_waiting {
            return Some(RedNotice::DiskFull);
        }
        (0..4)
            .any(|i| {
                waiting[i] > 0 && self.since[i].is_some_and(|s| now.duration_since(s) >= RED_NOTICE_AFTER)
            })
            .then_some(RedNotice::Busy)
    }
}

/// The storage score a full disk must climb back to before the disk-full
/// notice clears. Red starts below 0.7, so this is a clear margin into orange.
const DISK_FULL_CLEARS_AT: f32 = 1.0;

static RED_CLOCK: Mutex<RedClock> = Mutex::new(RedClock { since: [None; 4], disk_full: false });

/// The disk is nearly full, as the last sample left [`RedClock`]: what holds a chore with `writes_disk`.
static DISK_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the disk is nearly full now (the storage score went red and has not climbed back to [`DISK_FULL_CLEARS_AT`]).
pub fn disk_full() -> bool {
    DISK_FULL.load(Relaxed)
}

/// Take one health sample into the red clocks and the disk-full state. The health monitor calls this first in each sample, so the
/// work queue and the chores read the same answer the banner is about to give.
pub fn observe_health(health: &Health) {
    if let Ok(mut clock) = RED_CLOCK.lock() {
        clock.observe(health, Instant::now());
        DISK_FULL.store(clock.disk_full, Relaxed);
    }
}

/// Called by the health monitor on every sample (`health.rs`): advances the
/// per-resource red clocks and answers "should the UI show the on-hold banner
/// right now, and why?". Rides the existing `health://tick` payload as
/// `redNotice` / `redReason`, so the banner clears on the first sample after
/// the band leaves red or the last waiting chore is admitted.
pub fn red_notice(health: &Health) -> Option<RedNotice> {
    let now = Instant::now();
    let waiting = std::array::from_fn(|i| RED_WAITERS[i].load(Relaxed));
    match RED_CLOCK.lock() {
        Ok(mut clock) => {
            clock.observe(health, now);
            clock.notice(waiting, now)
        }
        Err(_) => None,
    }
}

/// Block until a unit of `class`/`resource` may run. Actions return at once.
/// Chores run at green/yellow, **trickle** at orange (a brief spacing so they
/// don't flood but still make progress), and **wait** at red for as long as it
/// stays red — no time limit (JW 2026-08-23). If it stays red for
/// [`RED_NOTICE_AFTER`] while a chore waits, the UI shows a banner saying so
/// ([`red_notice`]). Runs on the caller's blocking thread (it sleeps); never
/// call it on the async runtime.
fn throttle_for_job(resource: Resource, class: Class, task: u64, writes_disk: bool) {
    // No chore while the splash is up (splash.rs): it would compete with the splash's animation for the processor, the GPU
    // and the disks (the 12-11 launch read the spinning M: drive at once). The user's own work is not held.
    if class == Class::Chore {
        crate::splash::wait();
    }
    throttle_with(
        resource,
        class,
        task,
        writes_disk,
        &disk_full,
        &|| match crate::health::latest() {
            Some(h) => h.score_for(resource).band(),
            // No sample yet (startup) — don't throttle on missing data (review O5).
            None => Band::Unknown,
        },
        THROTTLE_STEP,
        THROTTLE_TRICKLE,
        RESUME_HOLD,
    );
}

/// The same throttle, **per item**: call it before each frame of a long chore
/// pass so a pass admitted at green parks when the machine goes red (and
/// trickles at orange), instead of being checked only once when it starts
/// (#381). `task` is the pass's task id, so the Tasks panel shows it waiting; a
/// parked item counts as a red waiter, so the 15-minute on-hold banner still
/// appears. Runs on the pass's own worker thread (it sleeps): safe on the chore
/// pool, whose threads nothing else waits on, and not on a pool a grouping scan
/// shares.
///
/// `writes_disk`: the pass writes the catalog or the caches item by item, so a disk that fills while it runs holds it at its next item
/// (#382); a pass that only reads passes `false`.
pub fn throttle_for_item(resource: Resource, task: u64, writes_disk: bool) {
    throttle_for_job(resource, Class::Chore, task, writes_disk);
}

/// The health band `resource` is in now; `Unknown` before the first sample.
pub fn band_for(resource: Resource) -> Band {
    match crate::health::latest() {
        Some(h) => band_in(&h, resource),
        None => Band::Unknown,
    }
}

/// The band `resource` is in within one health sample.
pub fn band_in(health: &Health, resource: Resource) -> Band {
    health.score_for(resource).band()
}

/// The orange half of [`throttle_for_item`], for the work queue's workers: a brief
/// spacing at orange, nothing at any other band, **never a wait**. At red the
/// queue keeps chores back by its lane limit ([`hold_at_red`]), so no worker
/// sleeps holding a job and an `Open` job always finds one free.
pub fn trickle_for_item(resource: Resource) {
    if throttle_strategy(band_for(resource)) == ThrottleStrategy::Trickle {
        std::thread::sleep(THROTTLE_TRICKLE);
    }
}

/// Held while queued chores are kept back at red: it counts as a chore waiting at
/// red, so the 15-minute on-hold banner still appears ([`red_notice`]). Dropped
/// when the hold lifts.
pub struct RedHold {
    _waiter: RedWaiter,
    resource: Resource,
    since: Instant,
    since_us: u64, // the recorder's clock, for the timeline's Waiting lane (#817)
}

/// Start a [`RedHold`] for `resource`.
pub fn hold_at_red(resource: Resource) -> RedHold {
    crate::bus_bridge::publish("job.throttle.waiting", serde_json::json!({ "resource": resource, "band": "red" }));
    RedHold { _waiter: RedWaiter::new(resource), resource, since: Instant::now(), since_us: storylight_flight::now_us() }
}

impl Drop for RedHold {
    fn drop(&mut self) {
        storylight_flight::record_over("health.pause", "wait", self.since_us, 0); // a health pause, start to resume (#817)
        crate::bus_bridge::publish(
            "job.throttle.started",
            serde_json::json!({ "resource": self.resource, "waitedMs": self.since.elapsed().as_millis() as u64 }),
        );
    }
}

/// Mark a running task as held by the throttle (or released from it), for the
/// Tasks panel.
pub fn mark_waiting(id: u64, waiting: bool) {
    set_waiting(id, waiting, None);
}

/// How long to sleep between health re-checks while red.
const THROTTLE_STEP: Duration = Duration::from_millis(250);
/// Orange spacing — the "slow trickle" that keeps scans converging (design §7).
const THROTTLE_TRICKLE: Duration = Duration::from_millis(200);
/// A held chore goes on only after the band has stayed clear this long: a short burst of on-screen work that dips the band and lifts it
/// again must not pause and resume every chore with it (JW's log, 2026-11-15: 24,647 pause/resume flips in two minutes, a thousand
/// stats tasks each flipping with every dip).
const RESUME_HOLD: Duration = Duration::from_secs(2);

/// [`throttle_for_job`] with the health band and the two sleeps passed in, so a
/// test can drive it with a band it controls.
#[allow(clippy::too_many_arguments)]
fn throttle_with(
    resource: Resource,
    class: Class,
    task: u64,
    writes_disk: bool,
    disk_full_now: &dyn Fn() -> bool,
    band_now: &dyn Fn() -> Band,
    step: Duration,
    trickle: Duration,
    hold: Duration,
) {
    if matches!(class, Class::Action) {
        return; // actions jump ahead of the health check — principle 3 over 2
    }
    let start = Instant::now();
    // The waiter and the resource it is counted on: a chore held for a full disk is a catalog-write waiter, which is what the banner
    // looks for (#382), whatever resource the chore itself leans on.
    let mut waiter: Option<(RedWaiter, Resource)> = None;
    let mut paused_at_us = 0u64; // when the pause began, on the recorder's clock (the timeline's Waiting lane, #817)
    let mut clear_since: Option<Instant> = None; // since when the band has let the chore go, while it is held (`hold`)
    loop {
        let band = band_now();
        let held_for_disk = writes_disk && disk_full_now();
        let strategy = if held_for_disk { ThrottleStrategy::Wait } else { throttle_strategy(band) };
        if matches!(strategy, ThrottleStrategy::Wait) {
            clear_since = None;
        } else if waiter.is_some() && !hold.is_zero() {
            // held, and the band is clear for now: go on only once it has stayed clear for `hold`
            if clear_since.get_or_insert_with(Instant::now).elapsed() < hold {
                std::thread::sleep(step);
                continue;
            }
        }
        match strategy {
            ThrottleStrategy::Wait => {
                let counted_on = if held_for_disk { Resource::CatalogWrite } else { resource };
                if waiter.as_ref().map(|w| w.1) != Some(counted_on) {
                    let first = waiter.is_none();
                    if first {
                        paused_at_us = storylight_flight::now_us();
                    }
                    waiter = Some((RedWaiter::new(counted_on), counted_on));
                    set_waiting(task, true, Some(if held_for_disk { "disk-full" } else { "health:red" }));
                    if first {
                        crate::bus_bridge::publish(
                            "job.throttle.waiting",
                            serde_json::json!({ "resource": counted_on, "band": "red" }),
                        );
                    }
                }
                std::thread::sleep(step);
                // Re-check: capacity may have returned.
            }
            ThrottleStrategy::Trickle => {
                std::thread::sleep(trickle);
                break;
            }
            ThrottleStrategy::Execute => break,
        }
    }
    // Leaving the throttle releases the waiter slot (its Drop) before the work runs.
    if waiter.take().is_some() {
        storylight_flight::record_over("health.pause", "wait", paused_at_us, 0);
        set_waiting(task, false, None);
        crate::bus_bridge::publish(
            "job.throttle.started",
            serde_json::json!({ "resource": resource, "waitedMs": start.elapsed().as_millis() as u64 }),
        );
    }
}

/// The pause a heavy **action** takes between its units of work (one file of an
/// import) for a given health band. An action is never held back the way the
/// [`throttle_for_job`] holds a chore, because the user asked for it. Under pressure it
/// gives up speed instead (JW 2026-08-23: "Better do it slowly but not as a
/// chore"). Nothing at green/yellow/teal/unknown, a short pause at orange, and
/// a longer one at red, so it always finishes, just slower.
fn pace_for(band: Band) -> Duration {
    match band {
        Band::Red => Duration::from_millis(500),
        Band::Orange => Duration::from_millis(200),
        _ => Duration::ZERO,
    }
}

/// Pause a heavy action as the machine's current pressure calls for (see
/// [`pace_for`]). Call it between units of work, on a blocking thread.
///
/// Pressure means CPU and memory here, not `score_for`'s storage score. That
/// score is free space, and pausing can't make a full disk emptier. It would
/// only slow an import onto a nearly-full drive for the whole run (ui-lhf
/// review of b874a48). An import hashes every file, so CPU is a real
/// pressure for it, and so is memory.
pub fn pace() {
    let band = match crate::health::latest() {
        Some(h) => storylight_metrics::worst([h.processor.score, h.memory.score]).band(),
        None => Band::Unknown,
    };
    let d = pace_for(band);
    if !d.is_zero() {
        std::thread::sleep(d);
    }
}

/// Run a blocking body off the async workers (#260): a command that reads a folder or the catalog is an `async fn` that
/// hands its body to this. `#[tauri::command(async)]` on a plain `fn` would run the body ON an async worker, and a few
/// slow ones (a folder scan, the Home screen) starve every other command waiting for a worker. Not a task: nothing shows
/// in the panel; use [`run_job`] for work the user should see.
pub async fn blocking<T, F>(f: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Run a blocking unit of work on the standard executor and register it.
///
/// The closure returns `anyhow::Result<T>` — every task is fallible, and its
/// terminal outcome is Ok → done, Err → error, panic → error (via `Active`'s
/// Drop inside the worker thread). Returns the value, or a display string on
/// failure/panic for a `#[tauri::command]` to surface.
///
/// A chore passes through the health [`throttle_for_job`] before its closure runs (an action
/// does not) — so a background pass yields when the machine is red and trickles
/// when it's orange, without the call site knowing anything about health.
pub async fn run_job<T, F>(spec: Spec, f: F) -> Result<T, String>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    run_job_task(spec, move |_| f()).await
}

/// Run `f` on this thread as a registered task: the Tasks panel shows it while it runs and how it ended. For work that already
/// has a thread of its own and is not throttled (an action the user is waiting on), like Reset to drafts' re-cluster (#458);
/// [`run_job`] is the one for work started from async code. A panic in `f` is recorded by the task's drop.
pub fn run_registered<T>(spec: &Spec, f: impl FnOnce(u64) -> Result<T, String>, note: impl FnOnce(&T) -> String) -> Result<T, String> {
    let active = Active::start(spec);
    match f(active.id()) {
        Ok(v) => {
            active.finish(&note(&v));
            Ok(v)
        }
        Err(e) => {
            active.fail(&e);
            Err(e)
        }
    }
}

/// As [`run_job`], handing the closure the task's id, so a long pass can report
/// [`progress`] and call [`throttle_for_item`] per item.
pub async fn run_job_task<T, F>(spec: Spec, f: F) -> Result<T, String>
where
    F: FnOnce(u64) -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    run_job_task_noting(spec, f, |_| "done".to_string()).await
}

/// As [`run_job_task`], and `note` turns the result into the detail the finished task shows ("paused after 12 files…").
pub async fn run_job_task_noting<T, F, N>(spec: Spec, f: F, note: N) -> Result<T, String>
where
    F: FnOnce(u64) -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
    N: FnOnce(&T) -> String,
{
    let (resource, class, writes_disk) = (spec.resource, spec.class, spec.writes_disk);
    let active = Active::start(&spec);
    let task = active.id();
    // Move `active` into the worker so that a panic there drops it mid-unwind and
    // records the terminal outcome; on the normal paths it rides back out.
    let joined = tauri::async_runtime::spawn_blocking(move || {
        // The throttle runs on the blocking thread (it may sleep), not the
        // async runtime. The task is already registered above; while the throttle
        // holds it at red it is marked `waiting`, so the panel says so.
        throttle_for_job(resource, class, task, writes_disk);
        let _span = storylight_flight::span(spec.kind, "task"); // the flight recorder (#763): the pass's own run, not its wait
        // A panic in the work is an error that says what panicked (#760: "panicked" alone hid why every model download failed)
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(task))).unwrap_or_else(|p| Err(panicked(&spec.label, &*p)));
        (active, r)
    })
    .await;
    match joined {
        Ok((active, Ok(value))) => {
            active.finish(&note(&value));
            Ok(value)
        }
        Ok((active, Err(e))) => {
            let msg = e.to_string();
            active.fail(&msg);
            Err(msg)
        }
        // The worker panicked: `active` was already dropped there and recorded
        // the error. Surface a message for the caller.
        Err(join) => Err(join.to_string()),
    }
}

// ---------------------------------------------------------- cancelling a task
//
// A task that can be stopped hands its [`CancelFlag`] to [`register_cancel`]; whoever wants it
// stopped (the `task.cancel` command, behind a Cancel button) calls [`cancel`] with the task's
// id. The flag is the pipeline's, the one a decode checks at its stop points; the work checks it
// where it can stop cleanly and returns `Cancelled`, and the task ends as `error: cancelled` on
// the bus (`task/error`), like any early return. A task that never registered a flag cannot be
// cancelled, and says so.

static CANCELS: Mutex<Vec<(u64, storylight_pipeline::CancelFlag)>> = Mutex::new(Vec::new());

/// Make task `id` cancellable with `flag`.
pub fn register_cancel(id: u64, flag: storylight_pipeline::CancelFlag) {
    if let Ok(mut v) = CANCELS.lock() {
        v.retain(|(i, _)| *i != id);
        v.push((id, flag));
    }
    // The panel offers Cancel on a task that has a flag to set.
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id && t.state == "running") {
            t.cancellable = true;
        }
    }
    emit(true);
}

/// Ask task `id` to stop. `false` when there is no such running task that can be cancelled.
pub fn cancel(id: u64) -> bool {
    let flag = CANCELS.lock().ok().and_then(|v| v.iter().find(|(i, _)| *i == id).map(|(_, f)| f.clone()));
    match flag {
        Some(f) => {
            f.set();
            true
        }
        None => false,
    }
}

/// The tasks Claude started (a command it sent with `actor: assistant` answered with a task id), newest last. Claude may
/// cancel these and no others (#55): a task the user started is theirs to stop.
static ASSISTANT_TASKS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Remember that Claude started task `id`.
pub fn mark_assistant(id: u64) {
    if let Ok(mut v) = ASSISTANT_TASKS.lock() {
        v.push(id);
        let excess = v.len().saturating_sub(256);
        v.drain(..excess);
    }
}

/// Did Claude start task `id`?
pub fn started_by_assistant(id: u64) -> bool {
    ASSISTANT_TASKS.lock().map(|v| v.contains(&id)).unwrap_or(false)
}

fn forget_cancel(id: u64) {
    if let Ok(mut v) = CANCELS.lock() {
        v.retain(|(i, _)| *i != id);
    }
}

/// Start a user task on the blocking pool and return its id at once, for a command that must not
/// hold its caller (the merge: `hdr.merge.run`). The closure gets the task id (for [`progress`]
/// and [`register_cancel`]) and answers with the detail the task is `done` with (the bus's
/// `task/done` carries it), or fails the task; a [`storylight_pipeline::Cancelled`] fails it as
/// `cancelled`. The task is registered before this returns, so its id is already real.
pub fn spawn_job_task<F>(spec: Spec, f: F) -> u64
where
    F: FnOnce(u64) -> anyhow::Result<String> + Send + 'static,
{
    let (resource, class, writes_disk) = (spec.resource, spec.class, spec.writes_disk);
    spawn_job_task_gated(spec, move |task| throttle_for_job(resource, class, task, writes_disk), f)
}

/// [`spawn_job_task`] with the health gate passed in, which the job waits at before it runs (the real one is [`throttle_for_job`]),
/// so a test can hold it shut and see the work wait.
pub(crate) fn spawn_job_task_gated<G, F>(spec: Spec, gate: G, f: F) -> u64
where
    G: FnOnce(u64) + Send + 'static,
    F: FnOnce(u64) -> anyhow::Result<String> + Send + 'static,
{
    let active = Active::start(&spec);
    let task = active.id();
    let label = spec.label.clone();
    tauri::async_runtime::spawn_blocking(move || {
        gate(task);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(task))) {
            Ok(Ok(detail)) => active.finish(&detail),
            Ok(Err(e)) if e.downcast_ref::<storylight_pipeline::Cancelled>().is_some() => active.fail("cancelled"),
            Ok(Err(e)) => active.fail(&e.to_string()),
            // the task's detail and the log say what panicked (#760)
            Err(p) => active.fail(&panicked(&label, &*p).to_string()),
        }
    });
    task
}

/// What a panic in a task's work says: its message, in the task's error and in the log. Before this the task showed only "panicked"
/// and the message went nowhere, which hid why every model download failed (#760).
fn panicked(label: &str, payload: &(dyn std::any::Any + Send)) -> anyhow::Error {
    let text = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_string());
    applog::warn("tasks", &format!("{label} panicked: {text}"));
    anyhow::anyhow!("panicked: {text}")
}

#[cfg(test)]
mod cancel_tests {
    use super::*;

    /// The panel offers Cancel on a task that registered a flag (#588 4b), and on no other.
    #[test]
    fn a_task_with_a_flag_is_listed_as_cancellable_and_a_plain_one_is_not() {
        let plain = start(&Spec { kind: "test", label: "plain".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, });
        let stoppable = start(&Spec { kind: "test", label: "stoppable".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, });
        register_cancel(stoppable, storylight_pipeline::CancelFlag::default());
        let flag_of = |id: u64| list().into_iter().find(|t| t.id == id).map(|t| t.cancellable);
        assert_eq!((flag_of(plain), flag_of(stoppable)), (Some(false), Some(true)));
        finish(plain, "done");
        finish(stoppable, "done");
    }

    /// #55: Claude may cancel the tasks it started and no others; the user may cancel any.
    #[test]
    fn claude_cancels_only_the_tasks_it_started() {
        use crate::commands::{execute, find};
        let d = std::env::temp_dir().join(format!("sl-taskcancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let spec = Spec { kind: "test", label: "t".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, };
        let (mine, users) = (start(&spec), start(&spec));
        let (flag_mine, flag_users) = (storylight_pipeline::CancelFlag::default(), storylight_pipeline::CancelFlag::default());
        register_cancel(mine, flag_mine.clone());
        register_cancel(users, flag_users.clone());
        mark_assistant(mine);
        let cancel = |task: u64, actor: &str| {
            execute(find("task.cancel").unwrap(), &cat, storylight_bus::bus(), &storylight_bus::Message::backend("task.cancel", serde_json::json!({ "task": task, "actor": actor })))
        };
        let err = cancel(users, "assistant").unwrap_err();
        assert!(err.contains("not started by Claude"), "{err}");
        assert!(!flag_users.is_set(), "the user's task was not touched");
        assert_eq!(cancel(mine, "assistant").unwrap()["cancelled"], true);
        assert!(flag_mine.is_set());
        assert_eq!(cancel(users, "user").unwrap()["cancelled"], true, "the user may cancel any task");
        assert!(flag_users.is_set());
        finish(mine, "done");
        finish(users, "done");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The registry the `task.cancel` command is backed by: a registered flag is set by `cancel`,
    /// an unknown id is `false`, and a task that ended is forgotten.
    #[test]
    fn cancel_sets_a_registered_flag_and_a_finished_task_is_forgotten() {
        let id = start(&Spec { kind: "test", label: "cancellable".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, });
        let flag = storylight_pipeline::CancelFlag::default();
        register_cancel(id, flag.clone());
        assert!(!cancel(id + 1_000_000), "an id nobody registered");
        assert!(!flag.is_set());
        assert!(cancel(id));
        assert!(flag.is_set(), "the work sees it");
        finish(id, "done");
        assert!(!cancel(id), "a task that ended has nothing to cancel");
    }

    /// A job started with `spawn_job_task` has its id before it runs, ends as `cancelled` when its
    /// flag stops it, and as `done` with its detail otherwise.
    #[test]
    fn a_spawned_job_returns_its_id_at_once_and_ends_as_cancelled_when_stopped() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (id_tx, id_rx) = std::sync::mpsc::channel::<u64>();
        let id = spawn_job_task(
            Spec { kind: "test", label: "spawned".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, },
            move |task| {
                let flag = storylight_pipeline::CancelFlag::default();
                register_cancel(task, flag.clone());
                id_tx.send(task).unwrap();
                rx.recv().unwrap(); // held until the test cancels it
                flag.check()?;
                Ok("done".into())
            },
        );
        assert_eq!(id_rx.recv().unwrap(), id, "the closure is handed the id the caller got");
        assert!(cancel(id));
        tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let (state, detail) = TASKS.lock().unwrap().iter().find(|t| t.id == id).map(|t| (t.state.clone(), t.detail.clone())).unwrap();
            if state != "running" {
                assert_eq!((state.as_str(), detail.as_str()), ("error", "cancelled"));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the job did not end");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod throttle_tests {
    use super::*;

    /// Held by every test that parks a chore at red, since they all count on the
    /// process-wide [`RED_WAITERS`]: two such tests running side by side would
    /// each see the other's waiter. (Today only the test below does; a new one
    /// takes this lock too.)
    static RED_WAITERS_TEST: Mutex<()> = Mutex::new(());

    /// #381: the throttle is asked before every item, so a pass admitted at
    /// green parks between two items when the machine goes red and resumes when
    /// it clears; an action never waits. The waiter count is read as a change
    /// from the reading at the start, under [`RED_WAITERS_TEST`].
    #[test]
    fn throttle_for_item_parks_between_items_at_red_and_resumes() {
        use std::sync::atomic::{AtomicU8, AtomicUsize};
        let _only_one = RED_WAITERS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let waiters = || RED_WAITERS[slot(Resource::Io)].load(Relaxed);
        let waiting_at_start = waiters();
        const GREEN: u8 = 0;
        const RED: u8 = 1;
        let band = std::sync::Arc::new(AtomicU8::new(GREEN));
        let items = std::sync::Arc::new(AtomicUsize::new(0));
        let (b, n) = (band.clone(), items.clone());
        let worker = std::thread::spawn(move || {
            let now = || if b.load(Relaxed) == RED { Band::Red } else { Band::Green };
            for _ in 0..6 {
                throttle_with(Resource::Io, Class::Chore, u64::MAX, false, &|| false, &now, Duration::from_millis(5), Duration::from_millis(1), Duration::ZERO);
                n.fetch_add(1, Relaxed);
                std::thread::sleep(Duration::from_millis(10)); // the item's work
            }
        });
        let wait_until = |f: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !f() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(f(), "timed out");
        };
        wait_until(&|| items.load(Relaxed) >= 3);
        band.store(RED, Relaxed);
        // Let any item already past the throttle finish, then the worker must
        // stop starting new ones and sit there as a red waiter.
        wait_until(&|| waiters() == waiting_at_start + 1);
        let parked_at = items.load(Relaxed);
        assert!((3..=4).contains(&parked_at), "parked after item 3 or the one in flight: {parked_at}");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(items.load(Relaxed), parked_at, "no item starts while the band is red");
        // An action is never held.
        let t = Instant::now();
        throttle_with(Resource::Io, Class::Action, u64::MAX, true, &|| true, &|| Band::Red, Duration::from_millis(5), Duration::from_millis(1), Duration::ZERO);
        assert!(t.elapsed() < Duration::from_millis(100));
        // Green again: the rest of the items run.
        band.store(GREEN, Relaxed);
        worker.join().unwrap();
        assert_eq!(items.load(Relaxed), 6);
        assert_eq!(waiters(), waiting_at_start, "the waiter slot is released");
    }
    use storylight_metrics::{Band, Health, Metric, Score};

    fn metric(kind: &'static str, p: f32) -> Metric {
        Metric { kind, score: Score::from_points(p), detail: String::new() }
    }
    fn health(cpu: f32, mem: f32) -> Health {
        Health {
            processor: metric("processor", cpu),
            memory: metric("memory", mem),
            disk_free: metric("disk_free", 4.0),
            vram_pressure: metric("vram_pressure", 4.0),
            available_memory: 0,
            cpu: Default::default(),
        }
    }
    /// #1008: the holds' processor band is the machine less our own share; the whole machine's band is unchanged.
    #[test]
    fn the_chores_band_leaves_out_our_own_processor_share() {
        let mut h = health(0.0, 3.65); // the machine alone is red
        h.cpu = storylight_metrics::CpuShares { busy: 90.0, own: 40.0, own_page: 0.0, holds_read_others: true };
        assert_ne!(band_in(&h, Resource::IndexCpu), Band::Red);
        assert_eq!(h.processor.score.band(), Band::Red);
        h.cpu.holds_read_others = false;
        assert_eq!(band_in(&h, Resource::IndexCpu), Band::Red, "switch off: today's gate");
    }
    #[test]
    fn admits_when_healthy() {
        for b in [Band::Teal, Band::Green, Band::Yellow, Band::Unknown] {
            assert_eq!(throttle_strategy(b), ThrottleStrategy::Execute, "band {b:?} should admit at once");
        }
    }

    #[test]
    fn trickles_at_orange() {
        assert_eq!(throttle_strategy(Band::Orange), ThrottleStrategy::Trickle);
    }

    #[test]
    fn a_chore_at_red_is_never_admitted_however_long_it_waits() {
        // JW 2026-08-23: "No chores when red." No time-based escape hatch: the
        // decision no longer takes the elapsed wait as an input at all. (Against
        // the old floor this test failed: "admitted after waiting 20 s".)
        for _ in [0u64, 19, 20, 21, 60, 15 * 60, 24 * 3600, 365 * 24 * 3600] {
            assert_eq!(throttle_strategy(Band::Red), ThrottleStrategy::Wait, "a chore at red was admitted");
        }
    }

    #[test]
    fn a_paced_action_slows_under_pressure_but_never_stops() {
        // JW 2026-08-23: an import is user-initiated, so red slows it, never holds it.
        for b in [Band::Teal, Band::Green, Band::Yellow, Band::Unknown] {
            assert_eq!(pace_for(b), Duration::ZERO, "band {b:?} runs at full speed");
        }
        assert!(pace_for(Band::Orange) > Duration::ZERO);
        assert!(pace_for(Band::Red) > pace_for(Band::Orange), "red slows more than orange");
        assert!(pace_for(Band::Red) <= Duration::from_secs(1), "a pause, not a wait");
    }

    #[test]
    fn stops_then_resumes_when_health_recovers() {
        // The exact scenario: pinned (red), still pinned, then recovers. The chore
        // must WAIT, WAIT, then ADMIT — it RESUMES the instant the band clears.
        let acts: Vec<_> = [Band::Red, Band::Red, Band::Yellow].iter().map(|&b| throttle_strategy(b)).collect();
        assert_eq!(acts, vec![ThrottleStrategy::Wait, ThrottleStrategy::Wait, ThrottleStrategy::Execute]);
    }

    #[test]
    fn cpu_pinned_throttles_and_a_yellow_score_resumes() {
        // CPU 0 (a runaway build) with memory fine -> the CPU-resource `score_for`
        // is red -> WAIT.
        let pinned = health(0.0, 3.65).score_for(Resource::IndexCpu);
        assert_eq!(pinned.band(), Band::Red);
        assert_eq!(throttle_strategy(pinned.band()), ThrottleStrategy::Wait);

        // CPU recovered to 1.94 -> yellow -> ADMIT. So by this logic, work resumes
        // at 1.94; if the app did NOT resume there, the health SAMPLE was stale (the
        // monitor hadn't re-read the freed CPU yet), not the throttle.
        let recovered = health(1.94, 3.65).score_for(Resource::IndexCpu);
        assert_eq!(recovered.band(), Band::Yellow, "1.94 is the yellow band");
        assert_eq!(throttle_strategy(recovered.band()), ThrottleStrategy::Execute);
    }

    // ---- the red-for-15-minutes notice (RedClock) ----

    const CPU: usize = 0; // slot(Resource::IndexCpu)
    fn waiting_on_cpu(n: usize) -> [usize; 4] {
        let mut w = [0; 4];
        w[CPU] = n;
        w
    }
    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn red_notice_needs_15_continuous_minutes_and_a_waiter() {
        let t0 = Instant::now();
        let mut clock = RedClock::default();
        let red = health(0.0, 3.65); // CPU pinned -> IndexCpu red
        clock.observe(&red, t0);
        clock.observe(&red, t0 + 14 * MIN);
        assert_eq!(clock.notice(waiting_on_cpu(1), t0 + 14 * MIN), None, "14 min is not 15");
        clock.observe(&red, t0 + 15 * MIN);
        assert_eq!(clock.notice(waiting_on_cpu(1), t0 + 15 * MIN), Some(RedNotice::Busy), "15 min red + a waiter -> notice");
        assert_eq!(clock.notice(waiting_on_cpu(0), t0 + 15 * MIN), None, "nobody waiting -> no notice");
    }

    #[test]
    fn red_notice_clears_when_the_band_leaves_red_and_the_clock_restarts() {
        let t0 = Instant::now();
        let mut clock = RedClock::default();
        let red = health(0.0, 3.65);
        clock.observe(&red, t0);
        clock.observe(&red, t0 + 20 * MIN);
        assert_eq!(clock.notice(waiting_on_cpu(1), t0 + 20 * MIN), Some(RedNotice::Busy));
        // One non-red sample resets it: the notice goes away...
        clock.observe(&health(1.0, 3.65), t0 + 20 * MIN + Duration::from_secs(2)); // orange
        assert_eq!(clock.notice(waiting_on_cpu(1), t0 + 20 * MIN + Duration::from_secs(2)), None);
        // ...and red again must last a fresh 15 minutes ("continuously").
        let t1 = t0 + 21 * MIN;
        clock.observe(&red, t1);
        clock.observe(&red, t1 + 10 * MIN);
        assert_eq!(clock.notice(waiting_on_cpu(1), t1 + 10 * MIN), None);
    }

    #[test]
    fn red_notice_is_per_resource() {
        // CPU red for an hour, but the waiting chore is on the GPU (healthy): no
        // notice — it is the band *the waiting chore is throttled on* that counts.
        let t0 = Instant::now();
        let mut clock = RedClock::default();
        let red = health(0.0, 3.65);
        clock.observe(&red, t0);
        clock.observe(&red, t0 + 60 * MIN);
        let mut gpu_waiter = [0; 4];
        gpu_waiter[slot(Resource::GpuDecode)] = 1;
        assert_eq!(clock.notice(gpu_waiter, t0 + 60 * MIN), None);
    }

    #[test]
    fn a_full_disk_says_so_at_once_when_disk_work_waits() {
        // JW 2026-08-23: "Disk is nearly full, can't continue". Waiting won't
        // fix a full disk, so there is no 15-minute delay for this one.
        let t0 = Instant::now();
        let mut full = health(4.0, 4.0);
        full.disk_free = metric("disk_free", 0.0); // nearly full -> red
        let mut clock = RedClock::default();
        clock.observe(&full, t0);
        let mut io = [0; 4];
        io[slot(Resource::Io)] = 1;
        assert_eq!(clock.notice(io, t0), Some(RedNotice::DiskFull));
        let mut write = [0; 4];
        write[slot(Resource::CatalogWrite)] = 1;
        assert_eq!(clock.notice(write, t0), Some(RedNotice::DiskFull));
        // A full disk doesn't explain a CPU chore's wait, and with nothing
        // waiting there is nothing to say.
        assert_eq!(clock.notice(waiting_on_cpu(1), t0), None);
        assert_eq!(clock.notice([0; 4], t0), None);
        // Space freed: the next sample clears it.
        clock.observe(&health(4.0, 4.0), t0 + MIN);
        assert_eq!(clock.notice(io, t0 + MIN), None);
    }

    /// #382 (Tech Lead's ruling): a chore that writes the disk is held while the disk is nearly full, whatever its own resource's band says, and
    /// counts as a catalog-write waiter, so the banner says "disk"; a chore that does not write is not held; and a disk that is only low
    /// on space (orange) is not "full", so it holds nothing. An action is never held.
    #[test]
    fn a_writing_chore_is_held_on_a_full_disk_and_counted_so_the_banner_says_so() {
        use std::sync::atomic::AtomicBool;
        let _only_one = RED_WAITERS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let waiters = || RED_WAITERS[slot(Resource::CatalogWrite)].load(Relaxed);
        let at_start = waiters();
        let step = Duration::from_millis(5);
        let trickle = Duration::from_millis(1);
        let run = |writes: bool, class: Class, full: &dyn Fn() -> bool| throttle_with(Resource::IndexCpu, class, u64::MAX, writes, full, &|| Band::Green, step, trickle, Duration::ZERO);

        // The disk is not full: a writing chore, a plain chore and an action all pass at once, with the processor green.
        let t = Instant::now();
        run(true, Class::Chore, &|| false);
        run(false, Class::Chore, &|| false);
        assert!(t.elapsed() < Duration::from_millis(200) && waiters() == at_start, "nothing is held while the disk is not full");

        // The disk is full: a chore that does not write, and an action, still pass.
        run(false, Class::Chore, &|| true);
        run(true, Class::Action, &|| true);
        assert_eq!(waiters(), at_start, "a chore that writes nothing, and an action, are not held on a full disk");

        // A writing chore is held, counted as a catalog-write waiter, until space is freed.
        let full = std::sync::Arc::new(AtomicBool::new(true));
        let f = full.clone();
        let worker = std::thread::spawn(move || throttle_with(Resource::IndexCpu, Class::Chore, u64::MAX, true, &|| f.load(Relaxed), &|| Band::Green, step, trickle, Duration::ZERO));
        let t = Instant::now();
        while waiters() == at_start && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(waiters(), at_start + 1, "held for the full disk, and counted where the banner looks");
        assert!(!worker.is_finished(), "still waiting while the disk is full");
        // ...which is what makes the banner say "disk"
        let mut clock = RedClock::default();
        let mut sample = health(4.0, 4.0);
        sample.disk_free = metric("disk_free", 0.2);
        clock.observe(&sample, Instant::now());
        let mut counted = [0; 4];
        counted[slot(Resource::CatalogWrite)] = waiters();
        assert_eq!(clock.notice(counted, Instant::now()), Some(RedNotice::DiskFull));
        full.store(false, Relaxed);
        worker.join().unwrap();
        assert_eq!(waiters(), at_start, "space freed: it runs, and is no longer a waiter");
    }

    /// #382 (Code Reviewer, 1335): a writing pass that was running when the disk went full holds at its next item, and goes on when space
    /// returns; the same pass flagged as only reading does not stop.
    #[test]
    fn a_writing_pass_running_when_the_disk_goes_full_holds_at_its_next_item() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        let _only_one = RED_WAITERS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let waiters = || RED_WAITERS[slot(Resource::CatalogWrite)].load(Relaxed);
        let at_start = waiters();
        let full = std::sync::Arc::new(AtomicBool::new(false));
        let items = std::sync::Arc::new(AtomicUsize::new(0));
        // `fill_at`: the pass itself fills the disk once that many items are done. The test thread cannot do it in time on a loaded machine: it
        // is descheduled while the whole pass (8 x 10 ms) runs to its end, nothing ever waits, and the wait below ends only at its 60 s cap.
        let pass = |writes: bool, fill_at: usize| {
            let (f, n) = (full.clone(), items.clone());
            std::thread::spawn(move || {
                for _ in 0..8 {
                    throttle_with(Resource::IndexCpu, Class::Chore, u64::MAX, writes, &|| f.load(Relaxed), &|| Band::Green, Duration::from_millis(5), Duration::from_millis(1), Duration::ZERO);
                    if n.fetch_add(1, Relaxed) + 1 == fill_at {
                        f.store(true, Relaxed);
                    }
                    std::thread::sleep(Duration::from_millis(10)); // the item's work
                }
            })
        };
        let wait_until = |f: &dyn Fn() -> bool| {
            let t = Instant::now();
            // only ends a hung test (#763 loaded run: 1 of 24 copies at once timed out at 5 s; a loaded machine is slow, not hung)
            while !f() && t.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(f(), "timed out");
        };
        // a pass that only reads is not stopped by a full disk
        full.store(true, Relaxed);
        pass(false, usize::MAX).join().unwrap();
        assert_eq!(items.load(Relaxed), 8, "a reading pass ran to the end on a full disk");
        // a writing pass: admitted with room, stops at its next item when the disk fills
        items.store(0, Relaxed);
        full.store(false, Relaxed);
        let worker = pass(true, 3);
        wait_until(&|| items.load(Relaxed) >= 3);
        std::thread::sleep(Duration::from_millis(300)); // the test thread descheduled for 300 ms: the pass is parked all the same
        wait_until(&|| waiters() == at_start + 1);
        std::thread::sleep(Duration::from_millis(60)); // let any item already past the check finish
        let parked_at = items.load(Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(items.load(Relaxed), parked_at, "no new item starts while the disk is full");
        assert!(parked_at < 8 && !worker.is_finished(), "it stopped part-way ({parked_at} of 8)");
        full.store(false, Relaxed);
        worker.join().unwrap();
        assert_eq!(items.load(Relaxed), 8, "space returned: it went on to the end");
        assert_eq!(waiters(), at_start, "and is no longer a waiter");
    }

    /// #382: the full-disk state follows the storage score only. A disk that is low on space (orange) or busy is not "full".
    #[test]
    fn only_a_red_storage_score_makes_the_disk_full() {
        let t0 = Instant::now();
        let mut clock = RedClock::default();
        for points in [4.0f32, 2.5, 1.5, 0.9] {
            let mut h = health(4.0, 4.0);
            h.disk_free = metric("disk_free", points);
            clock.observe(&h, t0);
            assert!(!clock.disk_full, "storage at {points} is not a full disk");
        }
        let mut h = health(4.0, 4.0);
        h.disk_free = metric("disk_free", 0.2);
        clock.observe(&h, t0);
        assert!(clock.disk_full, "a red storage score is");
    }

    #[test]
    fn a_disk_hovering_at_the_red_line_does_not_flicker_the_notice() {
        let t0 = Instant::now();
        let mut io = [0; 4];
        io[slot(Resource::Io)] = 1;
        let disk = |points: f32| {
            let mut h = health(4.0, 4.0);
            h.disk_free = metric("disk_free", points);
            h
        };
        let mut clock = RedClock::default();
        clock.observe(&disk(0.6), t0);
        assert_eq!(clock.notice(io, t0), Some(RedNotice::DiskFull));
        // Just over the red line (orange) is not enough to clear it...
        clock.observe(&disk(0.8), t0 + MIN);
        assert_eq!(clock.notice(io, t0 + MIN), Some(RedNotice::DiskFull));
        // ...a clear margin is.
        clock.observe(&disk(DISK_FULL_CLEARS_AT), t0 + 2 * MIN);
        assert_eq!(clock.notice(io, t0 + 2 * MIN), None);
        // Starting from clear, orange alone never raises it.
        clock.observe(&disk(0.8), t0 + 3 * MIN);
        assert_eq!(clock.notice(io, t0 + 3 * MIN), None);
    }

    #[test]
    fn score_for_is_the_worse_of_resource_and_memory() {
        // Memory can throttle even when the CPU is idle (a RAM-tight machine).
        let s = health(4.0, 0.5).score_for(Resource::IndexCpu);
        assert_eq!(s.band(), Band::Red, "low memory drags the CPU score to red");
    }
}

#[cfg(test)]
mod settle_tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// #983 D2c: it waits for the splash first, then rests only while the band is red, and never sleeps a fixed time.
    #[test]
    fn it_waits_for_the_splash_then_only_while_red() {
        let log = RefCell::new(Vec::<&str>::new());
        let bands = RefCell::new(vec![Band::Red, Band::Red, Band::Green]);
        settle(|| log.borrow_mut().push("splash"), || { let b = bands.borrow_mut().remove(0); log.borrow_mut().push("band"); b }, || log.borrow_mut().push("rest"));
        assert_eq!(*log.borrow(), vec!["splash", "band", "rest", "band", "rest", "band"], "splash, then a rest per red sample, then on");
    }

    #[test]
    fn at_once_when_the_splash_is_gone_and_the_processor_is_not_red() {
        let rests = Cell::new(0);
        for band in [Band::Teal, Band::Green, Band::Yellow, Band::Orange, Band::Unknown] {
            settle(|| {}, || band, || rests.set(rests.get() + 1));
        }
        assert_eq!(rests.get(), 0, "only red makes it wait");
    }
}

#[cfg(test)]
mod decode_limit_tests {
    use super::*;

    /// #983 D1: the ceiling only for a thumbnail on a measured drive while healthy; red (and every unmeasured case) is today's four.
    /// #983 S3: a background batch waits while the budget is full, goes at once when there is room, and goes anyway at the cap of the wait.
    #[test]
    fn waiting_for_room_ends_when_room_appears_and_never_past_the_cap() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        let free = storylight_metrics::budget::Budget::new(2);
        assert_eq!(wait_for_room_in(&free, false, ms(10), ms(500)), None, "room: no wait");
        let full: &'static storylight_metrics::budget::Budget = Box::leak(Box::new(storylight_metrics::budget::Budget::new(1)));
        full.add(1);
        std::thread::spawn(move || {
            std::thread::sleep(ms(150));
            full.release(1);
        });
        let t = Instant::now();
        assert_eq!(wait_for_room_in(full, false, ms(10), ms(3000)), None, "the budget freed up");
        assert!(t.elapsed() >= ms(100) && t.elapsed() < ms(2000), "{:?}", t.elapsed());
        full.add(1);
        let waited = wait_for_room_in(full, false, ms(10), ms(200)).expect("still full: runs anyway");
        assert!(waited >= ms(200) && waited < ms(1500), "{waited:?}");
        // a worker that counts itself, alone in a cap-1 budget, does not wait on its own unit
        let t = Instant::now();
        assert_eq!(wait_for_room_in(full, true, ms(10), ms(3000)), None);
        assert!(t.elapsed() < ms(100), "{:?}", t.elapsed());
        full.add(1);
        assert!(wait_for_room_in(full, true, ms(10), ms(100)).is_some(), "another unit besides itself: it waits");
    }

    /// #983 S3: the permits above the floor are given only while the other pools leave room under the processor cap; the floor is never cut.
    #[test]
    fn the_budget_limits_the_permits_above_the_floor_and_never_the_floor() {
        let e = Some("E:\\Photography\\a.arw");
        assert_eq!(decode_limit_in(e, true, usize::MAX), DECODE_CEILING);
        assert_eq!(decode_limit_in(e, true, 5), 5, "room for five: five");
        assert_eq!(decode_limit_in(e, true, 0), DECODE_FLOOR, "no room: the floor, as today");
        assert_eq!(decode_limit_in(e, false, usize::MAX), DECODE_FLOOR);
        assert_eq!(decode_limit_in(None, true, usize::MAX), DECODE_FLOOR);
    }

    #[test]
    fn the_ceiling_is_for_a_thumbnail_on_a_measured_drive_while_healthy() {
        assert_eq!(decode_limit(Some("E:\\Photography\\a.arw"), true), DECODE_CEILING);
        assert_eq!(decode_limit(Some("e:/Photography/a.arw"), true), DECODE_CEILING, "any spelling of the drive");
        assert_eq!(decode_limit(Some("M:\\media\\a.arw"), true), DECODE_FLOOR, "M: is unmeasured");
        assert_eq!(decode_limit(Some("G:\\a.arw"), true), DECODE_FLOOR);
        assert_eq!(decode_limit(Some("E:\\a.arw"), false), DECODE_FLOOR, "not healthy: today's four");
        assert_eq!(decode_limit(None, true), DECODE_FLOOR);
        assert_eq!((DECODE_FLOOR, DECODE_CEILING), (4, 6));
    }

    /// The drive check on odd paths: anything it does not recognise as a measured drive is the floor.
    #[test]
    fn odd_paths_are_recognised_or_get_the_floor() {
        let at = |p: &str| decode_limit(Some(p), true);
        assert_eq!(at("\\\\server\\share\\a.arw"), DECODE_FLOOR, "a network path (UNC)");
        assert_eq!(at("\\\\?\\UNC\\server\\share\\a.arw"), DECODE_FLOOR, "an extended-length network path");
        assert_eq!(at("\\\\?\\E:\\Photography\\a.arw"), DECODE_CEILING, "an extended-length path on E:");
        assert_eq!(at("\\\\?\\M:\\a.arw"), DECODE_FLOOR, "an extended-length path on M:");
        assert_eq!(at("Photography\\a.arw"), DECODE_FLOOR, "a relative path");
        assert_eq!(at("E:a.arw"), DECODE_FLOOR, "a path relative to the drive's current folder");
        assert_eq!(at("E:"), DECODE_FLOOR);
        assert_eq!(at(""), DECODE_FLOOR);
        assert_eq!(at("E"), DECODE_FLOOR);
        assert_eq!(at("é:\\a.arw"), DECODE_FLOOR, "no panic on a multi-byte start");
    }

    /// The limit decision is logged once per band change, not per request.
    #[test]
    fn the_limit_decision_is_logged_on_a_band_change_only() {
        assert_eq!(decode_limit_note(false, true), Some("decode limit 6 (floor 4, ceiling 6 on measured drives): processor healthy".to_string()));
        assert_eq!(decode_limit_note(true, false), Some("decode limit 4: processor no longer healthy".to_string()));
        assert_eq!(decode_limit_note(true, true), None, "no change, no line");
        assert_eq!(decode_limit_note(false, false), None);
    }
}

#[cfg(test)]
mod graphics_gate_tests {
    use super::*;
    use std::time::Duration;

    /// The tests share the gates (statics), so they take turns.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// #987 B4: the render fill, rendered:// and deep denoise are graphics; a thumbnail miss and anything unnamed are decodes.
    #[test]
    fn kinds_are_sorted_into_the_decode_and_the_graphics_gate() {
        for k in ["rendered", "fill", "deep-denoise"] {
            assert!(std::ptr::eq(ranked_gate_for(k), &GRAPHICS_RANKED), "{k} is graphics");
        }
        for k in ["thumb", "other", ""] {
            assert!(std::ptr::eq(ranked_gate_for(k), &GPU_RANKED), "{k} is decode");
        }
        assert!(!std::ptr::eq(&GPU_RANKED, &GRAPHICS_RANKED));
    }

    /// Deep denoise holds at most one of the graphics permits: with a strip running and a second strip waiting, an on-screen render still gets a
    /// permit at once.
    #[test]
    fn a_deep_denoise_strip_leaves_the_on_screen_render_a_graphics_permit() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let strip = acquire_ranked("deep-denoise", Some("a")).await;
            let second = tokio::time::timeout(Duration::from_millis(100), acquire_ranked("deep-denoise", Some("b"))).await;
            assert!(second.is_err(), "a second strip waits its turn");
            assert_eq!(GRAPHICS_RANKED.in_flight(), 1, "so the strips hold one of the graphics permits");
            let render = tokio::time::timeout(Duration::from_millis(1000), acquire_ranked("rendered", Some("c"))).await;
            assert!(render.is_ok(), "and the render gets the other one at once");
            drop(render);
            drop(strip);
        });
    }

    /// #1016: with the ranked permits on, a thumbnail the user is looking at gets the next freed decode permit ahead of an off-screen one that asked
    /// first (the wiring from the photo to its place: tasks -> ranked gate -> work::permit_rank).
    #[test]
    fn an_on_screen_thumbnail_is_served_before_an_off_screen_one_that_asked_first() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _focus = crate::work::FOCUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        crate::work::set_focus_for_test(&serde_json::json!({ "screen": "library", "collection": "C:/t1016", "open": ["C:/t1016/on.cr3"] }));
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_time().build().unwrap();
        rt.block_on(async {
            let mut held = Vec::new();
            for _ in 0..DECODE_FLOOR {
                held.push(acquire_ranked("thumb", None).await);
            }
            let off = tokio::spawn(acquire_ranked("thumb", Some("C:/elsewhere1016/off.cr3")));
            tokio::time::sleep(Duration::from_millis(50)).await; // the off-screen one is in the line first
            let on = tokio::spawn(acquire_ranked("thumb", Some("C:\\t1016\\on.cr3")));
            tokio::time::sleep(Duration::from_millis(50)).await;
            held.pop(); // one permit frees
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(on.is_finished() && !off.is_finished(), "the one on screen got it, the one that asked first still waits");
            drop(on.await);
            held.pop(); // another frees: now the off-screen one is served
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(off.is_finished(), "and the other follows when the next permit frees");
            drop(off.await);
            drop(held);
        });
    }

    /// A flood of fills fills only the graphics gate: a thumbnail still gets a permit at once, and graphics never runs more than its number.
    #[test]
    fn a_flood_of_fills_never_holds_a_thumbnails_permit() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let decode_before = GPU_RANKED.in_flight();
            let mut held = Vec::new();
            for _ in 0..GRAPHICS_PERMITS {
                held.push(ranked_gate_for("fill").acquire(None).await);
            }
            assert_eq!(GRAPHICS_RANKED.in_flight(), GRAPHICS_PERMITS, "graphics is full");
            assert_eq!(GPU_RANKED.in_flight(), decode_before, "and decode has not lost a permit");
            let more_fill = tokio::time::timeout(Duration::from_millis(100), ranked_gate_for("rendered").acquire(None)).await;
            assert!(more_fill.is_err(), "a further graphics job waits");
            let thumb = tokio::time::timeout(Duration::from_millis(1000), ranked_gate_for("thumb").acquire(None)).await;
            assert!(thumb.is_ok(), "a thumbnail does not");
            drop(held);
        });
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;
    use std::sync::mpsc::channel;
    use storylight_bus::{bus, Filter};

    #[test]
    fn progress_steps_are_fifths() {
        assert_eq!(progress_step(0, 0), 0, "no total, no steps");
        assert_eq!(progress_step(19, 100), 0);
        assert_eq!(progress_step(20, 100), 1);
        assert_eq!(progress_step(99, 100), 4);
        assert_eq!(progress_step(100, 100), 5);
        assert_eq!(progress_step(500, 100), 5, "overshoot clamps");
        assert_eq!(progress_step(1, 3), 1);
    }

    #[test]
    fn the_bus_hears_each_20_percent_once_and_not_100() {
        let (tx, rx) = channel::<(u64, u64)>();
        let _sub = bus().subscribe(Filter::exact("task/progress"), move |m| {
            let id = m.payload["id"].as_u64().unwrap_or(0);
            let _ = tx.send((id, m.payload["percent"].as_u64().unwrap_or(0)));
        });
        let task = Active::start(&Spec {
            kind: "test",
            label: "progress test".into(),
            resource: Resource::Io,
            class: Class::Chore,
            total: 10,
            writes_disk: false,
        });
        let id = task.id();
        for done in [1, 2, 2, 3, 5, 9, 10] {
            progress(id, done);
        }
        task.finish("ok");
        progress(id, 4); // after the end: ignored

        // The dispatcher delivers off-thread; collect this task's messages.
        let mut got = Vec::new();
        while let Ok((who, pct)) = rx.recv_timeout(Duration::from_millis(300)) {
            if who == id {
                got.push(pct);
            }
        }
        assert_eq!(got, vec![20, 40, 80], "one message per fifth crossed, none at 100");
    }

    /// #223: a pass that counts its own frames sets the denominator after it
    /// started with none, and progress steps then follow it.
    /// MSG-26: a task whose work panics is recorded as panicked, not as cancelled.
    #[test]
    fn a_task_that_panics_is_recorded_as_panicked_not_cancelled() {
        let spec = |label: &str| Spec { kind: "test", label: label.into(), resource: Resource::Io, class: Class::Chore, total: 0, writes_disk: false, };
        let panicking = Active::start(&spec("panics"));
        let id = panicking.id();
        let _quiet = storylight_ingest::PanicQuiet::new();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _held = panicking;
            panic!("a decoder blew up");
        }));
        assert!(r.is_err());
        let detail = |id: u64| list().into_iter().find(|t| t.id == id).map(|t| (t.state, t.detail)).unwrap();
        assert_eq!(detail(id), ("error".to_string(), "panicked".to_string()));
        let early = Active::start(&spec("returns early"));
        let id = early.id();
        drop(early);
        assert_eq!(detail(id), ("error".to_string(), "cancelled".to_string()), "a plain drop is still a cancel");
    }

    /// #458: a re-cluster run through `run_registered` is a task in the panel while it runs, and ends done or failed with its
    /// detail.
    #[test]
    fn a_registered_run_shows_in_the_task_list_while_it_runs_and_records_how_it_ended() {
        let spec = Spec { kind: "stacking", label: "Re-stacking a registered run".into(), resource: Resource::IndexCpu, class: Class::Action, total: 0, writes_disk: true, };
        let state_of = |id: u64| list().into_iter().find(|t| t.id == id).map(|t| (t.state, t.detail));
        let mut seen = None;
        let r = run_registered(&spec, |id| {
            seen = state_of(id);
            Ok(7)
        }, |n| format!("{n} groups"));
        assert_eq!(r, Ok(7));
        assert_eq!(seen.map(|s| s.0), Some("running".to_string()), "it is in the list while it runs");
        let done = list().into_iter().rev().find(|t| t.label == "Re-stacking a registered run").unwrap();
        assert_eq!((done.state.as_str(), done.detail.as_str()), ("done", "7 groups"));

        let failing = Spec { label: "Re-stacking a failing run".into(), ..spec };
        let r: Result<u8, String> = run_registered(&failing, |_| Err("the folder is gone".to_string()), |_| String::new());
        assert_eq!(r, Err("the folder is gone".to_string()));
        let failed = list().into_iter().rev().find(|t| t.label == "Re-stacking a failing run").unwrap();
        assert_eq!((failed.state.as_str(), failed.detail.as_str()), ("error", "the folder is gone"));
    }

    /// #760: a job that panics fails its task with the panic's message (and logs it), not with a bare "panicked".
    #[test]
    fn a_job_task_that_panics_says_what_panicked() {
        let spec = Spec { kind: "test", label: "a job that blows up".into(), resource: Resource::Io, class: Class::Action, total: 0, writes_disk: false, };
        let _quiet = storylight_ingest::PanicQuiet::new();
        let id = spawn_job_task(spec, |_| -> anyhow::Result<String> { panic!("the TLS provider is not there") });
        let mut detail = String::new();
        for _ in 0..200 {
            if let Some(t) = list().into_iter().find(|t| t.id == id).filter(|t| t.state == "error") {
                detail = t.detail;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(detail, "panicked: the TLS provider is not there");
    }

    /// #817 S6: a chore held at red is a Waiting span on the timeline, from the pause to the resume.
    #[test]
    fn a_health_pause_is_a_waiting_span_on_the_timeline() {
        let _lock = storylight_flight::test_lock();
        let was = storylight_flight::enabled();
        storylight_flight::set_enabled(true);
        let me = storylight_flight::this_thread();
        let t0 = storylight_flight::now_us();
        let red = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let r = red.clone();
        let lifter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            r.store(false, Relaxed);
        });
        let now = || if red.load(Relaxed) { Band::Red } else { Band::Green };
        throttle_with(Resource::Io, Class::Chore, u64::MAX, false, &|| false, &now, Duration::from_millis(5), Duration::from_millis(1), Duration::ZERO);
        lifter.join().unwrap();
        let spans: Vec<_> = storylight_flight::between(t0, storylight_flight::now_us()).into_iter().filter(|s| s.tid == me && s.cat == "wait").collect();
        storylight_flight::set_enabled(was);
        assert_eq!(spans.len(), 1, "one pause, one span: {spans:?}");
        assert!(spans[0].dur_us >= 30_000, "it lasts from the pause to the resume: {} us", spans[0].dur_us);
    }

    /// A held chore does not flip with every dip of the band: red, a short clear, red again, then clear for good: it goes on only
    /// after the band has stayed clear for the hold, once, however many dips came before (JW's log, 2026-11-15: 24,647 flips).
    #[test]
    fn a_held_chore_goes_on_only_after_the_band_stays_clear_for_the_hold() {
        let t0 = Instant::now();
        let ms = || t0.elapsed().as_millis() as u64;
        // red until 60 ms, clear 60 to 100 (a blip, shorter than the hold), red 100 to 140, clear from then on
        let band = || {
            let t = ms();
            if t < 60 || (100..140).contains(&t) { Band::Red } else { Band::Green }
        };
        let hold = Duration::from_millis(120);
        throttle_with(Resource::Io, Class::Chore, u64::MAX, false, &|| false, &band, Duration::from_millis(5), Duration::from_millis(1), hold);
        let went_on_at = ms();
        assert!(went_on_at >= 140 + 100, "it waited for 120 ms of clear after the last dip (went on at {went_on_at} ms)");
        assert!(went_on_at < 140 + 400, "...and no longer than that (went on at {went_on_at} ms)");
        // with no hold it is let go at the first clear moment, as before
        let t1 = Instant::now();
        let first_clear = || if t1.elapsed() < Duration::from_millis(30) { Band::Red } else { Band::Green };
        throttle_with(Resource::Io, Class::Chore, u64::MAX, false, &|| false, &first_clear, Duration::from_millis(5), Duration::from_millis(1), Duration::ZERO);
        assert!(t1.elapsed() < Duration::from_millis(100), "no hold, no extra wait: {:?}", t1.elapsed());
    }

    /// However many tasks change state, the screen hears at most about 4 `tasks://changed` a second, and the last change is not lost
    /// (a trailing emit): 58,000 in 3.7 minutes must be impossible (JW's log, 2026-11-15). A clock of its own (#921): the time is a number
    /// the test moves, a thousand forced changes a millisecond for five seconds, so a loaded machine cannot change what it measures.
    #[test]
    fn task_emits_are_coalesced_to_a_few_a_second() {
        let c = Coalescer::new(EMIT_EVERY_MS);
        let (start, secs) = (10_000u64, 5u64);
        let mut sent: Vec<u64> = Vec::new();
        let mut due: Option<u64> = None;
        let mut last_change = 0;
        for t in start..start + secs * 1000 {
            if due.is_some_and(|d| d <= t) {
                c.trail_done(t);
                sent.push(t);
                due = None;
            }
            for _ in 0..200 {
                last_change = t;
                match c.step(t, true) {
                    Step::Send => {
                        c.sent_at(t);
                        sent.push(t);
                    }
                    Step::Trail(wait) => due = Some(t + wait),
                    Step::Drop => {}
                }
            }
        }
        // the storm over, the trailing emit goes out
        let end = start + secs * 1000 + EMIT_EVERY_MS;
        if let Some(d) = due.filter(|&d| d <= end) {
            c.trail_done(d);
            sent.push(d);
        }
        assert!(sent.windows(2).all(|w| w[1] - w[0] >= EMIT_EVERY_MS), "two emits closer than {EMIT_EVERY_MS} ms: {sent:?}");
        assert!(sent.len() as u64 <= secs * 1000 / EMIT_EVERY_MS + 1, "{} emits in {secs} s: at most one per {EMIT_EVERY_MS} ms", sent.len());
        assert!(sent.last().is_some_and(|&l| l >= last_change), "the last change was not sent: last emit {:?}, last change {last_change}", sent.last());
        assert_eq!(c.sent.load(Relaxed), sent.len() as u64);
    }

    /// A progress tick (not forced) inside the window is dropped, not queued; after a quiet spell it goes out at once.
    #[test]
    fn a_progress_tick_inside_the_window_is_dropped() {
        let c = Coalescer::new(EMIT_EVERY_MS);
        assert_eq!(c.step(10_000, false), Step::Send);
        assert_eq!(c.step(10_100, false), Step::Drop);
        assert_eq!(c.step(10_100, true), Step::Trail(EMIT_EVERY_MS - 100));
        assert_eq!(c.step(10_120, true), Step::Drop, "one trailing emit at a time");
        c.trail_done(10_250);
        assert_eq!(c.step(10_300, false), Step::Drop);
        assert_eq!(c.step(10_500, false), Step::Send);
    }

    #[test]
    fn a_pass_sets_its_total_after_the_task_started() {
        let task = Active::start(&Spec {
            kind: "test",
            label: "set_total test".into(),
            resource: Resource::Io,
            class: Class::Chore,
            total: 0,
            writes_disk: false,
        });
        let id = task.id();
        let total_of = || list().into_iter().find(|t| t.id == id).map(|t| t.total);
        assert_eq!(total_of(), Some(0));
        set_total(id, 7);
        assert_eq!(total_of(), Some(7));
        task.finish("ok");
    }

    /// #976: a health pause is one measured wait: the pause's length goes into the roll-up under the task's kind when the throttle lets it
    /// go; the work queue's own hold (`mark_waiting`) is not counted here (its jobs measure themselves).
    #[test]
    fn a_health_pause_is_counted_as_a_wait_of_the_tasks_kind_when_it_ends() {
        let id = start(&Spec { kind: "tags", label: "t".into(), resource: Resource::Io, class: Class::Chore, total: 0, writes_disk: false });
        mark_waiting(id, true);
        mark_waiting(id, false);
        assert!(crate::sched_wait::rollup_lines_of(Duration::from_secs(1), Some("tags")).is_empty(), "the queue's hold is not a throttle pause");
        set_waiting(id, true, Some("health:red"));
        std::thread::sleep(Duration::from_millis(30));
        set_waiting(id, false, None);
        let lines = crate::sched_wait::rollup_lines_of(Duration::from_secs(1), Some("tags"));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["count"].as_u64(), Some(1));
        assert!(lines[0]["max_ms"].as_u64().unwrap() >= 30, "{}", lines[0]);
        set_waiting(id, false, None); // nothing pending: no second count
        assert!(crate::sched_wait::rollup_lines_of(Duration::from_secs(1), Some("tags")).is_empty());
        finish(id, "done");
    }
}

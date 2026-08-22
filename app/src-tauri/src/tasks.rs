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
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use storylight_metrics::{Band, Health, Score};
use tauri::Emitter;

use crate::applog;

/// Finished tasks kept around for the panel's recent-history section.
const KEEP: usize = 24;
/// Progress events are paced: at most one `tasks://changed` per this interval,
/// except state changes (start/finish/fail) which always emit.
const EMIT_EVERY_MS: u64 = 250;

#[derive(Serialize, Clone)]
pub struct TaskInfo {
    pub id: u64,
    /// Machine-readable kind: "grouping", "sharpness", …
    pub kind: String,
    /// Human label: "Grouping Maple Morning 25".
    pub label: String,
    /// The scarce resource this work leans on, and its priority class. Recorded
    /// at the call site; shown in the panel and read by the (deferred) scheduler
    /// gate — the task record is where those fields live.
    pub resource: Resource,
    pub class: Class,
    /// "running" | "done" | "error".
    pub state: String,
    pub done: usize,
    pub total: usize,
    /// Epoch milliseconds.
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    /// Result note ("87 groupings in 12.3 s") or the error message.
    pub detail: String,
}

static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
static TASKS: Mutex<Vec<TaskInfo>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static LAST_EMIT_MS: AtomicU64 = AtomicU64::new(0);

pub fn init(app: tauri::AppHandle) {
    let _ = APP.set(app);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn list() -> Vec<TaskInfo> {
    TASKS.lock().map(|v| v.clone()).unwrap_or_default()
}

fn emit(force: bool) {
    let now = now_ms();
    if !force && now.saturating_sub(LAST_EMIT_MS.load(Relaxed)) < EMIT_EVERY_MS {
        return;
    }
    LAST_EMIT_MS.store(now, Relaxed);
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
            done: 0,
            total: spec.total,
            started_ms: now_ms(),
            finished_ms: None,
            detail: String::new(),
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
    emit(true);
    id
}

pub fn progress(id: u64, done: usize) {
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            t.done = done;
        }
    }
    emit(false);
}

pub fn finish(id: u64, detail: &str) {
    end(id, "done", detail);
}

pub fn fail(id: u64, err: &str) {
    end(id, "error", err);
}

fn end(id: u64, state: &str, detail: &str) {
    let mut line = None;
    let mut label = None;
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
            line = Some(format!("task {state}: {} — {detail}", t.label));
        }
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
// Deliberately NOT here yet (the scheduler pass, design §7 / TODO #45–#46, held
// until a real collection cycle): health-gating, the AIMD cap, and per-resource
// queues. `Resource`/`Class` are declared now so callers commit to them at the
// call site; today every unit runs on the blocking pool regardless. When the
// gate lands it reads these fields — no call site changes.

/// Which scarce thing a unit of work leans on. The scheduler will route and cap
/// per resource; today it only annotates the call site.
///
/// The taxonomy is complete on purpose: `CatalogWrite` has no producer yet — it
/// arrives when the mutations refactor wraps catalog writes as serialized tasks
/// — but the model reads clearly with it present.
#[allow(dead_code)]
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    /// CPU-bound indexing (fingerprint, sharpness) — runs on `library::index_pool`.
    IndexCpu,
    /// GPU / raw decode (thumbnail generation, demosaic).
    GpuDecode,
    /// A catalog write — must serialize (the depth-1 write lane).
    CatalogWrite,
    /// Plain blocking disk/network I/O.
    Io,
}

/// Priority class. An action is something the user is waiting on right now; a
/// chore is background upkeep. Actions jump the queue ahead of chores (design
/// §7); today this only annotates the call site.
///
/// `Action` has no producer yet — every background job today is a chore; the
/// first actions are user mutations (flag/merge) once they run as tasks.
#[allow(dead_code)]
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Action,
    Chore,
}

/// What a unit of work declares about itself.
pub struct Spec {
    /// Machine-readable kind for the Tasks panel: "grouping", "sharpness", …
    pub kind: &'static str,
    /// Human label: "Sharpness Maple Morning 25".
    pub label: String,
    pub resource: Resource,
    pub class: Class,
    /// Progress denominator, or 0 when there isn't a meaningful one.
    pub total: usize,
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
            // Dropped without an explicit outcome: an early return, a cancel, or
            // a panic unwinding through it. `end` no-ops if the task already
            // settled, so this only fires for a genuine loose end.
            end(self.id, "error", "cancelled");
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

/// Cold GPU/raw decodes in flight at once. 4 keeps a first-scroll burst of ~40
/// tiles from saturating disk and CPU; cache hits acquire nothing.
static GPU_DECODE_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Acquire an admission permit for `resource`, held for as long as the returned
/// guard lives. Uncapped resources return `None` immediately (nothing to hold).
pub async fn acquire(resource: Resource) -> Option<tokio::sync::SemaphorePermit<'static>> {
    match resource {
        Resource::GpuDecode => GPU_DECODE_SEM.acquire().await.ok(),
        Resource::IndexCpu | Resource::CatalogWrite | Resource::Io => None,
    }
}

// ---------------------------------------------------------- the health gate
//
// The dispatch gate (design §7): decide whether a unit of work may run *now*,
// given machine health. This is the first actuation on top of the `metrics`
// sensor + the `health` monitor service — the AIMD cap and per-resource *queues*
// are still the deferred scheduler pass (#46); this is the admission decision,
// which is the load-bearing half.
//
// Ordered by the priority order, exactly as the design states it: an **action**
// never waits (principle 3 sits above principle 2), so it returns immediately;
// a **chore** consults the health score for the resource it needs and yields
// when the machine is under pressure (principle 2 — be a good neighbour).

/// The score that gates a chore on `resource`: the worse of that resource's own
/// subsystem and memory, which is always global (design §7, review O1). Strictly
/// **per resource** — a GPU at F must not throttle a catalog write that touches
/// no GPU. `Unknown` is excluded by `worst`, so a subsystem we cannot read never
/// throttles (review O5).
fn gate_score(health: &Health, resource: Resource) -> Score {
    let own = match resource {
        Resource::IndexCpu => health.processor.score,
        Resource::GpuDecode => health.gpu.score,
        // A catalog write and plain I/O are bounded by the disk, not the CPU/GPU.
        Resource::CatalogWrite | Resource::Io => health.storage.score,
    };
    storylight_metrics::worst([own, health.memory.score])
}

/// What a chore should do for a given health band — factored out of [`gate`] so
/// the stop/resume decision is unit-testable without the health service or the
/// sleeps. `Admit` at green/yellow/teal (and on `Unknown` — never gate on missing
/// data); `Trickle` at orange; `WaitRed` at red until `elapsed` reaches
/// `max_red_wait`, after which it `Admit`s anyway (the forward-progress floor, so
/// a pinned machine can't starve a chore forever). The **resume** is exactly
/// this: the first call after the band clears red/orange returns `Admit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateAction {
    Admit,
    Trickle,
    WaitRed,
}

fn gate_action(band: Band, elapsed: Duration, max_red_wait: Duration) -> GateAction {
    match band {
        Band::Red if elapsed < max_red_wait => GateAction::WaitRed,
        Band::Orange => GateAction::Trickle,
        _ => GateAction::Admit, // green / yellow / teal / unknown / red past the floor
    }
}

/// Block until a unit of `class`/`resource` may run. Actions return at once.
/// Chores run at green/yellow, **trickle** at orange (a brief spacing so they
/// don't flood but still make progress), and **wait** at red — with a
/// forward-progress floor (review C5/O4): after a bounded wait a chore is
/// admitted anyway, so background work "always finishes once capacity returns"
/// and an unrelated app pinning the machine can never starve it forever. Runs on
/// the caller's blocking thread (it sleeps); never call it on the async runtime.
fn gate(resource: Resource, class: Class) {
    if matches!(class, Class::Action) {
        return; // actions jump ahead of the health check — principle 3 over 2
    }
    /// How long to sleep between health re-checks while red.
    const STEP: Duration = Duration::from_millis(250);
    /// Forward-progress floor: admit a waiting chore after this even if still
    /// red, so it converges rather than starving.
    const MAX_RED_WAIT: Duration = Duration::from_secs(20);
    /// Orange spacing — the "slow trickle" that keeps scans converging (design §7).
    const TRICKLE: Duration = Duration::from_millis(200);

    let start = Instant::now();
    let mut waited = false;
    loop {
        let band = match crate::health::latest() {
            Some(h) => gate_score(&h, resource).band(),
            // No sample yet (startup) — don't gate on missing data (review O5).
            None => Band::Unknown,
        };
        match gate_action(band, start.elapsed(), MAX_RED_WAIT) {
            GateAction::WaitRed => {
                if !waited {
                    waited = true;
                    crate::bus_bridge::publish(
                        "gate/wait",
                        serde_json::json!({ "resource": resource, "band": "red" }),
                    );
                }
                std::thread::sleep(STEP);
                // Re-check: capacity may have returned, or the floor may expire.
            }
            GateAction::Trickle => {
                std::thread::sleep(TRICKLE);
                break;
            }
            GateAction::Admit => break,
        }
    }
    if waited {
        crate::bus_bridge::publish(
            "gate/admit",
            serde_json::json!({ "resource": resource, "waitedMs": start.elapsed().as_millis() as u64 }),
        );
    }
}

/// Run a blocking unit of work on the standard executor and register it.
///
/// The closure returns `anyhow::Result<T>` — every task is fallible, and its
/// terminal outcome is Ok → done, Err → error, panic → error (via `Active`'s
/// Drop inside the worker thread). Returns the value, or a display string on
/// failure/panic for a `#[tauri::command]` to surface.
///
/// A chore passes through the health [`gate`] before its closure runs (an action
/// does not) — so a background pass yields when the machine is red and trickles
/// when it's orange, without the call site knowing anything about health.
pub async fn run_blocking<T, F>(spec: Spec, f: F) -> Result<T, String>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    let (resource, class) = (spec.resource, spec.class);
    let active = Active::start(&spec);
    // Move `active` into the worker so that a panic there drops it mid-unwind and
    // records the terminal outcome; on the normal paths it rides back out.
    let joined = tauri::async_runtime::spawn_blocking(move || {
        // Admission gate runs on the blocking thread (it may sleep), not the
        // async runtime. The task is already registered "running" above, so a
        // gated chore shows honestly in the Tasks panel as running-but-waiting.
        gate(resource, class);
        let r = f();
        (active, r)
    })
    .await;
    match joined {
        Ok((active, Ok(value))) => {
            active.finish("done");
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

#[cfg(test)]
mod gate_tests {
    use super::*;
    use storylight_metrics::{Band, Health, Metric, Score};

    fn metric(kind: &'static str, p: f32) -> Metric {
        Metric { kind, score: Score::from_points(p), detail: String::new() }
    }
    fn health(cpu: f32, mem: f32) -> Health {
        Health {
            processor: metric("processor", cpu),
            memory: metric("memory", mem),
            storage: metric("storage", 4.0),
            gpu: metric("gpu", 4.0),
        }
    }
    const FLOOR: Duration = Duration::from_secs(20);
    const UNDER: Duration = Duration::from_secs(1);
    const OVER: Duration = Duration::from_secs(21);

    #[test]
    fn admits_when_healthy() {
        for b in [Band::Teal, Band::Green, Band::Yellow, Band::Unknown] {
            assert_eq!(gate_action(b, UNDER, FLOOR), GateAction::Admit, "band {b:?} should admit at once");
        }
    }

    #[test]
    fn trickles_at_orange() {
        assert_eq!(gate_action(Band::Orange, UNDER, FLOOR), GateAction::Trickle);
    }

    #[test]
    fn waits_at_red_but_the_floor_admits() {
        assert_eq!(gate_action(Band::Red, UNDER, FLOOR), GateAction::WaitRed);
        // Forward-progress floor: admitted after MAX_RED_WAIT so a pinned machine
        // can never starve a chore forever.
        assert_eq!(gate_action(Band::Red, OVER, FLOOR), GateAction::Admit);
    }

    #[test]
    fn stops_then_resumes_when_health_recovers() {
        // The exact scenario: pinned (red), still pinned, then recovers. The chore
        // must WAIT, WAIT, then ADMIT — it RESUMES the instant the band clears.
        let acts: Vec<_> = [Band::Red, Band::Red, Band::Yellow]
            .iter()
            .map(|&b| gate_action(b, UNDER, FLOOR))
            .collect();
        assert_eq!(acts, vec![GateAction::WaitRed, GateAction::WaitRed, GateAction::Admit]);
    }

    #[test]
    fn cpu_pinned_gates_and_a_yellow_score_resumes() {
        // CPU 0 (a runaway build) with memory fine -> the CPU-resource gate score
        // is red -> WAIT.
        let pinned = gate_score(&health(0.0, 3.65), Resource::IndexCpu);
        assert_eq!(pinned.band(), Band::Red);
        assert_eq!(gate_action(pinned.band(), UNDER, FLOOR), GateAction::WaitRed);

        // CPU recovered to 1.94 -> yellow -> ADMIT. So by this logic, work resumes
        // at 1.94; if the app did NOT resume there, the health SAMPLE was stale (the
        // monitor hadn't re-read the freed CPU yet), not this gate.
        let recovered = gate_score(&health(1.94, 3.65), Resource::IndexCpu);
        assert_eq!(recovered.band(), Band::Yellow, "1.94 is the yellow band");
        assert_eq!(gate_action(recovered.band(), UNDER, FLOOR), GateAction::Admit);
    }

    #[test]
    fn gate_score_is_the_worse_of_resource_and_memory() {
        // Memory can gate even when the CPU is idle (a RAM-tight machine).
        let s = gate_score(&health(4.0, 0.5), Resource::IndexCpu);
        assert_eq!(s.band(), Band::Red, "low memory drags the CPU gate to red");
    }
}

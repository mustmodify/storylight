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

use serde::Serialize;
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

/// Run a blocking unit of work on the standard executor and register it.
///
/// The closure returns `anyhow::Result<T>` — every task is fallible, and its
/// terminal outcome is Ok → done, Err → error, panic → error (via `Active`'s
/// Drop inside the worker thread). Returns the value, or a display string on
/// failure/panic for a `#[tauri::command]` to surface.
pub async fn run_blocking<T, F>(spec: Spec, f: F) -> Result<T, String>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    let active = Active::start(&spec);
    // Move `active` into the worker so that a panic there drops it mid-unwind and
    // records the terminal outcome; on the normal paths it rides back out.
    let joined = tauri::async_runtime::spawn_blocking(move || {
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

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
pub fn start(kind: &str, label: &str, total: usize) -> u64 {
    let id = NEXT_ID.fetch_add(1, Relaxed);
    if let Ok(mut v) = TASKS.lock() {
        v.push(TaskInfo {
            id,
            kind: kind.into(),
            label: label.into(),
            state: "running".into(),
            done: 0,
            total,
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
    if let Ok(mut v) = TASKS.lock() {
        if let Some(t) = v.iter_mut().find(|t| t.id == id) {
            t.state = state.into();
            t.finished_ms = Some(now_ms());
            t.detail = detail.into();
            if t.total > 0 && state == "done" {
                t.done = t.total;
            }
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
    emit(true);
}

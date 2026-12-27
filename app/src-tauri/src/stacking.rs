//! Grouping's one owner (#168): a folder's grouping is started, joined and finished here, never by two callers at once.
//!
//! `ensure` is the one request: "make sure this folder is grouped". If grouping is complete for the folder (every photo has an
//! entry) it answers at once (`stacking/done`, `skipped: true`); if a job is already running for the folder it joins that job
//! (one scan, however many askers); otherwise it starts one. The facts a job sends, all keyed by the folder's `path` and the
//! folder's job number `job`:
//!
//! - `stacking/phase` `{path, job, phase, total}` when the job starts;
//! - `stacking/progress` `{path, job, done, total}` for the bar. REPLACEABLE per folder: a batch for the window keeps the newest;
//! - `stacking/partial` `{path, job, groupings, done, total}`: the stacks so far, a WHOLE snapshot, never a delta. REPLACEABLE per
//!   folder, which is safe only because it is a snapshot; if it ever becomes a delta, take it off `bus_bridge`'s list;
//! - `stacking/alive` `{path, job, done, total}` every [`ALIVE_EVERY`] while the job runs, paused or not: a screen that has heard
//!   nothing for a while can tell a quiet job from a dead one;
//! - `stacking/done` `{path, job, stacks, skipped}` and `stacking/failed` `{path, job, error}`: the end. Never dropped or merged.
//!
//! The request (`stacking.ensure` `{path, params?}`) is received here, off the command lane: a scan of minutes would hold every
//! flag and undo behind it. The Library, a reset, an import and MCP send the same request, and the screen hears the facts above.
//! There is no command that returns the stacks, and no `Bus.request` for it either: it gives up at 60 s and a scan can take minutes.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use storylight_catalog::Catalog;
use storylight_library as lib;

use crate::applog;

/// How often a running job says it is alive.
pub const ALIVE_EVERY: Duration = Duration::from_secs(2);

pub const ENSURE: &str = "stacking.ensure";

type Outcome = Result<Vec<lib::Grouping>, String>;

struct Running {
    job: u64,
    waiters: Vec<tokio::sync::oneshot::Sender<Outcome>>,
}

#[derive(Default)]
struct Registry {
    running: HashMap<String, Running>,
    /// The last job number given to each folder; the next job is one more.
    last_job: HashMap<String, u64>,
}

fn registry() -> &'static (Mutex<Registry>, Condvar) {
    static REG: OnceLock<(Mutex<Registry>, Condvar)> = OnceLock::new();
    REG.get_or_init(|| (Mutex::new(Registry::default()), Condvar::new()))
}

fn lock() -> std::sync::MutexGuard<'static, Registry> {
    registry().0.lock().unwrap_or_else(|p| p.into_inner())
}

enum Begin {
    /// Another job for the folder is running: wait for it.
    Joined(u64, tokio::sync::oneshot::Receiver<Outcome>),
    /// This caller owns the job.
    Started(u64),
}

/// Join the folder's running job, or become its owner, in one step.
fn begin(key: &str) -> Begin {
    let mut r = lock();
    if let Some(run) = r.running.get_mut(key) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        run.waiters.push(tx);
        return Begin::Joined(run.job, rx);
    }
    let job = r.last_job.entry(key.to_string()).or_insert(0);
    *job += 1;
    let job = *job;
    r.running.insert(key.to_string(), Running { job, waiters: Vec::new() });
    Begin::Started(job)
}

/// The owner's end of a job: gives the outcome to everyone who joined and lets a waiting reset go. Dropped without `finish` (the
/// job panicked), it tells them so rather than leave them waiting for ever.
struct Owned {
    key: String,
    finished: bool,
}

impl Owned {
    fn finish(mut self, outcome: &Outcome) {
        self.release(outcome.clone());
    }

    fn release(&mut self, outcome: Outcome) {
        self.finished = true;
        let waiters = lock().running.remove(&self.key).map(|r| r.waiters).unwrap_or_default();
        registry().1.notify_all();
        for w in waiters {
            let _ = w.send(outcome.clone());
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.finished {
            self.release(Err("the grouping job ended without a result".to_string()));
        }
    }
}

/// Whether a job for `path` is running now.
pub fn is_running(path: &str) -> bool {
    lock().running.contains_key(&crate::library_cmds::pathkey_of(path))
}

/// Block until no job for `path` is running (a reset must not re-cluster over a scan in flight). Returns at once when none is.
/// Blocking: call it from a thread of its own, never from async code.
pub fn wait_idle(path: &str) {
    let key = crate::library_cmds::pathkey_of(path);
    let (_, cv) = registry();
    let mut r = lock();
    while r.running.contains_key(&key) {
        r = cv.wait(r).unwrap_or_else(|p| p.into_inner());
    }
}

/// Make sure `path` is grouped. See the module doc.
pub async fn ensure(cat: Arc<Catalog>, path: String, params: Option<lib::StackingParams>) -> Outcome {
    let done_cat = cat.clone();
    let done_path = path.clone();
    let at = path.clone();
    ensure_core(
        &at,
        {
            let cat = done_cat.clone();
            move || {
                let (complete, _carrying) = completed_and_carry(done_cat.clone(), &done_path);
                // a folder that is already grouped is looked at once per version of the subject rule (#1031)
                if complete.is_some() {
                    crate::library_cmds::subject_merge_on_open(cat, done_path);
                }
                complete
            }
        },
        move |job| crate::library_cmds::scan_job(cat, path, params, job),
    )
    .await
}

/// The "is grouping complete" check of a folder being opened, and when it is, what moved photos keep (#1157): the listing just
/// taken may say where they went. That runs on a worker of its own, so the folder opens now. Blocking.
pub(crate) fn completed_and_carry(
    cat: std::sync::Arc<storylight_catalog::Catalog>,
    path: &str,
) -> (Option<Vec<lib::Grouping>>, Option<tauri::async_runtime::JoinHandle<crate::carry::Carried>>) {
    let complete = crate::library_cmds::completed_stacking(&cat, path);
    let carrying = complete.is_some().then(|| tauri::async_runtime::spawn_blocking(move || crate::carry::run(&cat)));
    (complete, carrying)
}

/// `ensure` with the two things that touch disk handed in, so the joining, the numbering and the facts can be tested alone:
/// `completed` is the blocking check "is grouping complete for the folder" (its stacks if so), `run` the job itself.
pub(crate) async fn ensure_core<C, R, Fut>(path: &str, completed: C, run: R) -> Outcome
where
    C: FnOnce() -> Option<Vec<lib::Grouping>> + Send + 'static,
    R: FnOnce(u64) -> Fut,
    Fut: Future<Output = Outcome>,
{
    let key = crate::library_cmds::pathkey_of(path);
    let base = applog::base(path).to_string();
    // A job already running for the folder: join it.
    if let Some(outcome) = join(&key, &base).await {
        return outcome;
    }
    // Grouping is complete for this folder when every photo in it has an entry (JW, 2026-08-29): reply with the stored stacks and run
    // no scan. Entries are written only when a scan has finished, so a scan that is abandoned or fails leaves its photos without, and
    // the next visit scans.
    if let Some(stacks) = tauri::async_runtime::spawn_blocking(completed).await.map_err(|e| e.to_string())? {
        applog::proc(&format!("grouping complete, no scan: {base}"));
        let job = lock().last_job.get(&key).copied().unwrap_or(0);
        crate::bus_bridge::publish("stacking/done", json!({ "path": path, "job": job, "stacks": stacks, "skipped": true }));
        return Ok(stacks);
    }
    // Another ask may have started the job while the check ran: the registry settles it.
    let job = match begin(&key) {
        Begin::Joined(job, rx) => return wait_for(rx, job, &base).await,
        Begin::Started(job) => job,
    };
    let owned = Owned { key, finished: false };
    let outcome = run(job).await;
    match &outcome {
        Ok(stacks) => crate::bus_bridge::publish("stacking/done", json!({ "path": path, "job": job, "stacks": stacks, "skipped": false })),
        Err(e) => crate::bus_bridge::publish("stacking/failed", json!({ "path": path, "job": job, "error": e })),
    }
    owned.finish(&outcome);
    outcome
}

async fn join(key: &str, base: &str) -> Option<Outcome> {
    let (job, rx) = {
        let mut r = lock();
        let run = r.running.get_mut(key)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        run.waiters.push(tx);
        (run.job, rx)
    };
    Some(wait_for(rx, job, base).await)
}

async fn wait_for(rx: tokio::sync::oneshot::Receiver<Outcome>, job: u64, base: &str) -> Outcome {
    applog::proc(&format!("grouping already running, joined: {base} (job {job})"));
    rx.await.unwrap_or_else(|_| Err("the grouping job ended without a result".to_string()))
}

/// The `stacking.ensure` receiver: `{path, params?}`. Answers at once (`{path, accepted}`); the job's facts follow on the bus.
/// Runs on its own thread, off the command lane.
pub fn init(bus: &'static storylight_bus::Bus, cat: Arc<Catalog>) -> storylight_bus::Receiver {
    bus.receive(ENSURE, move |m| {
        let path = m.payload.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()).ok_or("stacking.ensure needs a path")?.to_string();
        let params: Option<lib::StackingParams> = match m.payload.get("params") {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| format!("stacking.ensure: bad params: {e}"))?),
        };
        let cat = cat.clone();
        let p = path.clone();
        tauri::async_runtime::spawn(async move {
            let _ = ensure(cat, p, params).await;
        });
        Ok(json!({ "path": path, "accepted": true }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// Collects every `grouping/*` fact for one folder.
    fn watch(path: &str) -> (storylight_bus::Subscription, Arc<Mutex<Vec<(String, Value)>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (s, p) = (seen.clone(), path.to_string());
        let sub = storylight_bus::bus().subscribe(storylight_bus::Filter::prefix("stacking/"), move |m| {
            if m.payload.get("path").and_then(Value::as_str) == Some(p.as_str()) {
                s.lock().unwrap().push((m.topic.clone(), m.payload.clone()));
            }
        });
        (sub, seen)
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let t = std::time::Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(10), "waited for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn block<T>(f: impl Future<Output = T>) -> T {
        tauri::async_runtime::block_on(f)
    }

    /// #168 (Tech Lead 1488): a folder's grouping entries are written by the owner's job (`scan_job`) and by the synchronous re-cluster
    /// that waits for it (`scan_now`), and by nothing else. `persist_and_read` is the one writer, private to library_cmds.rs: this fails
    /// if another file names it, or another function there calls it, so a third path to a folder's entries has to come through here.
    #[test]
    fn only_the_owners_job_and_the_waiting_reset_write_a_folders_entries() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut others = Vec::new();
        for e in std::fs::read_dir(&src).unwrap().chain(std::fs::read_dir(src.join("commands")).unwrap()) {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("library_cmds.rs") && !p.ends_with("stacking.rs") && std::fs::read_to_string(&p).unwrap().contains("persist_and_read") {
                others.push(p.display().to_string());
            }
        }
        assert!(others.is_empty(), "persist_and_read is named outside library_cmds.rs: {others:?}");
        let lib_src = std::fs::read_to_string(src.join("library_cmds.rs")).unwrap();
        let code = lib_src.split("#[cfg(test)]").next().unwrap();
        let mut callers = std::collections::BTreeSet::new();
        let mut current = String::new();
        for line in code.lines() {
            // a top-level fn (no indent), so a nested one inside a function does not take the name
            let head = line.strip_prefix("pub(crate) ").or_else(|| line.strip_prefix("pub ")).unwrap_or(line);
            let head = head.strip_prefix("async ").unwrap_or(head);
            if let Some(rest) = head.strip_prefix("fn ") {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                if !name.is_empty() {
                    current = name;
                }
            }
            if line.contains("persist_and_read(") && !line.contains("fn persist_and_read(") {
                callers.insert(current.clone());
            }
        }
        assert_eq!(callers.into_iter().collect::<Vec<_>>(), ["scan_job", "scan_now"], "a third function writes a folder's entries");
    }

    /// Two asks for one folder while a job runs make one job; both get its result, and the facts name one job number.
    #[test]
    fn a_second_ensure_for_a_running_folder_joins_the_job_and_no_second_scan_runs() {
        let path = "c:/grouping-test/merge";
        let (_sub, seen) = watch(path);
        let runs = Arc::new(AtomicUsize::new(0));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let r1 = runs.clone();
        let first = tauri::async_runtime::spawn(async move {
            ensure_core(path, || None, move |_job| async move {
                r1.fetch_add(1, SeqCst);
                let _ = release_rx.await;
                Ok(Vec::new())
            })
            .await
        });
        wait_until("the first job to start", || runs.load(SeqCst) == 1);
        let r2 = runs.clone();
        let second_done = Arc::new(AtomicUsize::new(0));
        let sd = second_done.clone();
        let second = tauri::async_runtime::spawn(async move {
            let out = ensure_core(path, || None, move |_job| async move {
                r2.fetch_add(1, SeqCst);
                Ok(Vec::new())
            })
            .await;
            sd.fetch_add(1, SeqCst);
            out
        });
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(second_done.load(SeqCst), 0, "the second ask waits for the job");
        release_tx.send(()).unwrap();
        assert!(block(first).unwrap().is_ok() && block(second).unwrap().is_ok());
        assert_eq!(runs.load(SeqCst), 1, "one scan");
        wait_until("the done fact", || seen.lock().unwrap().iter().any(|(t, _)| t == "stacking/done"));
        let seen = seen.lock().unwrap();
        let dones: Vec<_> = seen.iter().filter(|(t, _)| t == "stacking/done").collect();
        assert_eq!(dones.len(), 1, "one done, however many asked: {seen:?}");
        assert_eq!(dones[0].1["skipped"], false);
        assert!(!is_running(path));
    }

    /// A folder whose grouping is complete is answered at once with `skipped`; no job runs.
    #[test]
    fn a_complete_folder_answers_done_at_once_and_runs_no_job() {
        let path = "c:/grouping-test/complete";
        let (_sub, seen) = watch(path);
        let out = block(ensure_core(path, || Some(Vec::new()), |_job| async { panic!("no scan for a complete folder") }));
        assert!(out.is_ok());
        wait_until("the done fact", || !seen.lock().unwrap().is_empty());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!((seen[0].0.as_str(), &seen[0].1["skipped"]), ("stacking/done", &json!(true)));
    }

    /// Job numbers count up per folder, and a failed job says so with `stacking/failed`.
    #[test]
    fn job_numbers_count_up_per_folder_and_a_failure_is_a_fact() {
        let path = "c:/grouping-test/numbers";
        let (_sub, seen) = watch(path);
        assert!(block(ensure_core(path, || None, |_| async { Ok(Vec::new()) })).is_ok());
        assert!(block(ensure_core(path, || None, |_| async { Err("no disk".to_string()) })).is_err());
        wait_until("both ends", || seen.lock().unwrap().len() == 2);
        let seen = seen.lock().unwrap();
        assert_eq!((seen[0].0.as_str(), seen[0].1["job"].as_u64()), ("stacking/done", Some(1)));
        assert_eq!((seen[1].0.as_str(), seen[1].1["job"].as_u64(), seen[1].1["error"].as_str()), ("stacking/failed", Some(2), Some("no disk")));
    }

    /// A reset waits for a job in flight, and goes on when it ends (a panic included).
    #[test]
    fn a_reset_waits_for_a_running_job() {
        let path = "c:/grouping-test/reset";
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let started = Arc::new(AtomicUsize::new(0));
        let s = started.clone();
        let job = tauri::async_runtime::spawn(async move {
            ensure_core(path, || None, move |_| async move {
                s.fetch_add(1, SeqCst);
                let _ = release_rx.await;
                Ok(Vec::new())
            })
            .await
        });
        wait_until("the job", || started.load(SeqCst) == 1 && is_running(path));
        let waited = Arc::new(AtomicUsize::new(0));
        let w = waited.clone();
        let reset = std::thread::spawn(move || {
            wait_idle(path);
            w.fetch_add(1, SeqCst);
        });
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(waited.load(SeqCst), 0, "the reset is still waiting");
        release_tx.send(()).unwrap();
        reset.join().unwrap();
        assert_eq!(waited.load(SeqCst), 1);
        assert!(block(job).unwrap().is_ok());
        wait_idle(path); // none running: returns at once
    }

    /// A job that panics does not leave its folder "running" for ever, and the ones waiting on it hear.
    #[test]
    fn a_job_that_panics_frees_the_folder_and_tells_those_waiting() {
        let path = "c:/grouping-test/panic";
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let started = Arc::new(AtomicUsize::new(0));
        let s = started.clone();
        let owner = tauri::async_runtime::spawn(async move {
            ensure_core(path, || None, move |_| async move {
                s.fetch_add(1, SeqCst);
                let _ = release_rx.await;
                panic!("the scan blew up");
                #[allow(unreachable_code)]
                Ok(Vec::new())
            })
            .await
        });
        wait_until("the job", || started.load(SeqCst) == 1 && is_running(path));
        let joiner = tauri::async_runtime::spawn(async move { ensure_core(path, || None, |_| async { Ok(Vec::new()) }).await });
        std::thread::sleep(Duration::from_millis(50));
        release_tx.send(()).unwrap();
        assert!(block(owner).is_err(), "the owner's task panicked");
        let heard = block(joiner).unwrap();
        assert!(heard.unwrap_err().contains("without a result"));
        assert!(!is_running(path));
    }
}

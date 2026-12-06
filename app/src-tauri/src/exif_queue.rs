//! Which collection's camera-info (EXIF) pass runs next (#692, #724).
//!
//! A pass is the work queue's per-photo jobs for one collection (#1004), ranked by place: the photos of the collection on screen go first and a
//! collection that is not on screen waits behind it in the `Background` lane (`work::rank_in`), so nothing here has to stop one pass for another.
//! What is left for this file is the list of collections whose pass nobody asked for (#724: collections nobody opens still get their camera info,
//! seeded at startup and after an import), run one at a time, a collection an assistant's outstanding call names first (#986), and the guard that
//! an open of a collection whose pass is already running starts no second one (#994).
//!
//! [`Queue`] is the state and its rules, pure and tested alone; the functions below it hold one in a lock and start the resumed passes.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use storylight_catalog::Catalog;

fn key(path: &str) -> String {
    storylight_ingest::pathkey::canon(path)
}

#[derive(Default)]
pub struct Queue {
    /// The keys of the passes that are running.
    running: Vec<String>,
    /// Paths of the collections whose pass has not run, in the order they go.
    paused: Vec<String>,
    /// The key of the paused pass now being resumed (one at a time).
    resuming: Option<String>,
    /// When each paused collection went on the list (by key), so a resumed pass can say how long it waited (#976).
    paused_at: Vec<(String, Instant)>,
}

impl Queue {
    /// `path` is opened and runs its own pass: `false` when a pass of this collection is already running (JW's 12-11 log: two opens 0.4 s apart ran two
    /// passes, the second 11 s for 0 new, #994). The collection leaves the list of waiting ones: it is running.
    pub fn opened_once(&mut self, path: &str) -> bool {
        let k = key(path);
        if self.running.contains(&k) {
            return false;
        }
        self.paused.retain(|x| key(x) != k);
        if self.resuming.as_deref() == Some(k.as_str()) {
            self.resuming = None;
        }
        self.running.push(k);
        true
    }

    /// A pass ended (read what it had, or failed: either way it is not tried again from the list).
    pub fn finished(&mut self, path: &str) {
        let k = key(path);
        self.running.retain(|x| *x != k);
        if self.resuming.as_deref() == Some(k.as_str()) {
            self.resuming = None;
        }
        self.paused.retain(|x| key(x) != k);
    }

    /// The next waiting pass to run, if now is the time: no other pass is running or finishing its last file, and none is already being resumed. A
    /// collection that an assistant's outstanding call names (`named`, place 4, #986) goes before the others, which stay in their order. The open
    /// collection is never kept waiting by it: its jobs rank ahead of this one's in the lanes (`work::rank_in`).
    pub fn next_resume_by(&mut self, named: &dyn Fn(&str) -> bool) -> Option<String> {
        if self.resuming.is_some() || self.paused.is_empty() || !self.running.is_empty() {
            return None;
        }
        let first = self.paused.iter().position(|p| named(p)).unwrap_or(0);
        let path = self.paused.remove(first);
        let k = key(&path);
        self.resuming = Some(k.clone());
        self.running.push(k);
        Some(path)
    }

    /// `path` went on the paused list at `now` (kept from the first time it did, until it is resumed).
    fn note_paused(&mut self, path: &str, now: Instant) {
        let k = key(path);
        if !self.paused_at.iter().any(|(x, _)| *x == k) {
            self.paused_at.push((k, now));
        }
    }

    /// How long `path` sat on the paused list before it was resumed at `now` (#976), once.
    pub fn take_paused_wait(&mut self, path: &str, now: Instant) -> Option<std::time::Duration> {
        let k = key(path);
        let i = self.paused_at.iter().position(|(x, _)| *x == k)?;
        Some(now.saturating_duration_since(self.paused_at.remove(i).1))
    }

    pub fn paused(&self) -> Vec<String> {
        self.paused.clone()
    }

    /// Collections that have raws without camera info and nobody has opened (#724): put them LAST on the list. A collection that is running or
    /// already listed is left as it is.
    pub fn seed(&mut self, paths: &[String]) {
        for p in paths {
            let k = key(p);
            if self.running.contains(&k) || self.resuming.as_deref() == Some(k.as_str()) || self.paused.iter().any(|x| key(x) == k) {
                continue;
            }
            self.note_paused(p, Instant::now());
            self.paused.push(p.clone());
        }
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    running: Vec::new(),
    paused: Vec::new(),
    resuming: None,
    paused_at: Vec::new(),
});
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

fn with<R>(f: impl FnOnce(&mut Queue) -> R) -> R {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut q)
}

/// Queue the passes of every collection with raws that have no camera info (#724), then run them when it is time: at
/// startup, and after an import. Without this a collection nobody opens never gets its camera info (no lens correction, no
/// capture times, no brackets): 5,023 of JW's raws were in that state. Reads the catalog off the caller's thread.
pub fn seed_from_catalog() {
    let Some(cat) = CATALOG.get().cloned() else { return };
    let _ = crate::spawn::spawn_named("exif-reader", crate::spawn::Kind::Place(crate::spawn::Place::Elsewhere), crate::spawn::Prio::Normal, move || {
        // Not while the splash is up (splash.rs): at the 12-11 launch this pass read raws on the spinning M: drive at once. And not
        // while the processor is red: it is Elsewhere work (#983 D2c).
        let waiting_since = Instant::now();
        crate::tasks::wait_after_splash_unless_red();
        let waited_ms = waiting_since.elapsed().as_secs_f64() * 1000.0;
        crate::sched_wait::record(&crate::sched_wait::Wait { kind: "exif", subject_kind: "none", subject: "", collection: "", place: "none", reason: "splash", on_screen_start: None, on_screen_end: None, place_at_push: 0, waited_ms, ran_ms: None }); // #976
        match cat.collections_lacking_camera_info() {
        Ok(paths) => {
            if !paths.is_empty() {
                crate::applog::proc(&format!("exif pass queue: {} collection(s) have raws without camera info", paths.len()));
            }
            with(|q| q.seed(&paths));
            resume_next();
        }
        Err(e) => crate::applog::warn("proc", &format!("exif pass queue: could not list the collections: {e:#}")),
        }
    });
}

/// The collection at `path` is opened and starts its camera-data pass: `pass` runs it (the work queue's per-photo jobs, #1004), and the
/// queue is told when it ends, so the waiting collections go on (one at a time). A pass of this collection already running (a quick second open,
/// #994) means no second one: `Ok(0)`. The one runner of `library_exif`; the resumed passes of [`resume_next`] end the same way.
pub async fn run_one<F, Fut>(path: &str, pass: F) -> Result<usize, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<usize, String>>,
{
    if !with(|q| q.opened_once(path)) {
        return Ok(0);
    }
    let r = pass().await;
    // The queue's jobs are never stopped part way (a collection left behind just waits in its lane), so a pass that ends has read what it had.
    finished(path);
    r
}

/// A pass ended; start the next waiting one if it is time.
pub fn finished(path: &str) {
    with(|q| q.finished(path));
    resume_next();
}

/// Run the next paused pass, if it is time. Each resumed pass asks again when it ends, so they run one at a time.
fn resume_next() {
    let Some(path) = with(|q| q.next_resume_by(&|p| crate::mcp_calls::names_collection(p))) else { return };
    // how long this collection's pass sat on the paused list (#976); not on screen when it was paused, perhaps by now
    if let Some(waited) = with(|q| q.take_paused_wait(&path, Instant::now())) {
        crate::sched_wait::record(&crate::sched_wait::Wait {
            kind: "exif",
            subject_kind: "collection",
            subject: &key(&path),
            collection: "",
            place: "none",
            reason: "paused-behind-open",
            on_screen_start: Some(false),
            on_screen_end: crate::work::collection_on_screen(&path),
            place_at_push: 0,
            waited_ms: waited.as_secs_f64() * 1000.0,
            ran_ms: None,
        });
    }
    let Some(cat) = CATALOG.get().cloned() else {
        with(|q| q.finished(&path));
        return;
    };
    tauri::async_runtime::spawn(async move {
        crate::applog::proc(&format!("exif pass RESUMED: {}", crate::applog::base(&path)));
        // On the work queue like the open collection's own pass (#1004): per photo, in the lane of its place (a collection that is not open waits
        // behind the one that is), not a whole-folder pass on the index pool.
        if let Err(e) = crate::library_cmds::exif_ranked(cat, path.clone()).await {
            crate::applog::warn("proc", &format!("resumed exif pass failed for {path}: {e}"));
        }
        finished(&path); // done either way: do not loop on a failing pass
    });
}

#[cfg(test)]
mod startup_wait_tests {
    /// #983 D2c: the exif reader is Elsewhere work: it waits for the splash and rests while the processor is red, as one condition.
    #[test]
    fn the_reader_settles_on_the_splash_and_the_band() {
        let src = include_str!("exif_queue.rs");
        let body = src.split("pub fn seed_from_catalog(").nth(1).unwrap().split("\n}\n").next().unwrap();
        assert!(body.contains("wait_after_splash_unless_red()"), "it waits for the splash and not red");
        assert!(!body.contains("splash::wait()"), "not for the splash alone");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(q: &mut Queue, paths: &[&str]) {
        q.seed(&paths.iter().map(|p| p.to_string()).collect::<Vec<_>>());
    }

    /// #986 A3-3: a waiting collection an assistant's call names runs first; the rest keep their order; with nothing named it is the list's order.
    #[test]
    fn a_waiting_collection_an_assistant_names_is_resumed_first() {
        let mut q = Queue::default();
        seeded(&mut q, &["E:/Photography/2025/B", "E:/Photography/2025/A", "E:/Photography/2025/D"]);
        let named_d = |p: &str| p.ends_with("/D");
        let first = q.next_resume_by(&named_d).expect("it is time");
        assert_eq!(first, "E:/Photography/2025/D", "the one a call names goes before B and A");
        q.finished(&first);
        let second = q.next_resume_by(&|_| false).expect("next");
        assert_eq!(second, "E:/Photography/2025/B", "the others keep the list's order");
        q.finished(&second);
        assert_eq!(q.paused(), vec!["E:/Photography/2025/A"]);
    }

    /// The waiting passes run one at a time, and not while the open collection's own pass is still running (it ends, then the list goes on).
    #[test]
    fn waiting_passes_run_one_at_a_time_and_after_a_running_pass_ends() {
        let mut q = Queue::default();
        seeded(&mut q, &["E:/x/B", "E:/x/A"]);
        assert!(q.opened_once("E:/x/C"), "the open collection's pass starts");
        assert!(q.next_resume_by(&|_| false).is_none(), "C is still reading");
        q.finished("E:/x/C");
        let p = q.next_resume_by(&|_| false).expect("now");
        assert_eq!(p, "E:/x/B");
        assert!(q.next_resume_by(&|_| false).is_none(), "one at a time");
        q.finished(&p);
        let p2 = q.next_resume_by(&|_| false).expect("then A");
        assert_eq!(p2, "E:/x/A");
        q.finished(&p2);
        assert!(q.next_resume_by(&|_| false).is_none() && q.paused().is_empty());
    }

    /// A waiting collection that is opened runs as the open one and leaves the list (it is not read twice).
    #[test]
    fn opening_a_waiting_collection_takes_it_off_the_list() {
        let mut q = Queue::default();
        seeded(&mut q, &["E:/x/A", "E:/x/B"]);
        assert!(q.opened_once("e:/x/a"));
        assert_eq!(q.paused(), vec!["E:/x/B"]);
        q.finished("E:/x/A");
        assert_eq!(q.next_resume_by(&|_| false), Some("E:/x/B".to_string()));
    }

    /// #994: a collection opened twice in quick succession (JW's 12-11 log, 0.4 s apart) runs one pass, not two.
    #[test]
    fn opening_a_collection_twice_runs_one_pass() {
        let mut q = Queue::default();
        assert!(q.opened_once("E:/x/A"), "the first open starts its pass");
        assert!(!q.opened_once("E:/x/a"), "the second open of the same collection starts none while that one runs");
        q.finished("E:/x/A");
        assert!(q.opened_once("E:/x/A"), "after it ended, an open starts a pass again");
    }

    /// #1047: an open of a collection whose camera-data pass is still running starts no second one (#994), through the one runner both `library_exif`
    /// and the resumed passes use; the pass that ran is finished in the queue so the next waiting one can go, and a pass that failed is too (it must
    /// not block the list).
    #[test]
    fn the_runner_starts_one_pass_per_collection_and_finishes_it_in_the_queue() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let path = "E:/runner-test/A";
            let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
            let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let r1 = ran.clone();
            let first = tokio::spawn(async move {
                run_one(path, || async move {
                    r1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = go_rx.await;
                    Ok(5)
                })
                .await
            });
            while ran.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            let r2 = ran.clone();
            let second = run_one("e:/runner-test/a", || async move {
                r2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(9)
            })
            .await;
            assert_eq!(second, Ok(0), "the second open of the same collection starts none while that one runs");
            assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 1);
            go_tx.send(()).unwrap();
            assert_eq!(first.await.unwrap(), Ok(5));
            assert!(with(|q| !q.running.contains(&key(path))), "it is finished in the queue when it ends");
            let again = run_one(path, || async { Ok(2) }).await;
            assert_eq!(again, Ok(2), "after it ended, an open starts a pass again");
            let failed = run_one(path, || async { Err("no drive".to_string()) }).await;
            assert_eq!(failed, Err("no drive".to_string()));
            assert!(with(|q| !q.running.contains(&key(path))), "a failed pass does not stay in the queue's running list");
        });
    }

    /// Collections nobody opened are queued once each, in order, and run one at a time; one that is running or already listed is not added again.
    #[test]
    fn collections_nobody_opened_are_queued_once_and_run_in_order() {
        let mut q = Queue::default();
        assert!(q.opened_once("E:/x/Open"));
        seeded(&mut q, &["E:/x/Never1", "E:/x/Open", "E:/x/Never1", "e:/x/never1", "E:/x/Never2"]);
        assert_eq!(q.paused(), vec!["E:/x/Never1", "E:/x/Never2"], "the running one is not added, each new one once, at the end");
        q.finished("E:/x/Open");
        let first = q.next_resume_by(&|_| false).expect("the seeded ones, in order");
        assert_eq!(first, "E:/x/Never1");
        q.finished(&first);
        assert_eq!(q.next_resume_by(&|_| false), Some("E:/x/Never2".to_string()));
    }

    /// #976: a collection's wait on the list runs from the first time it went on it to its resume, and is told once.
    #[test]
    fn a_paused_collection_says_how_long_it_waited_once() {
        use std::time::Duration;
        let mut q = Queue::default();
        let t0 = Instant::now();
        q.note_paused("E:/Photos/A", t0);
        q.note_paused("e:/photos/a/", t0 + Duration::from_secs(5)); // the same collection: the first time stands
        assert_eq!(q.take_paused_wait("e:/photos/a", t0 + Duration::from_secs(9)), Some(Duration::from_secs(9)));
        assert_eq!(q.take_paused_wait("e:/photos/a", t0 + Duration::from_secs(10)), None, "told once");
        assert_eq!(q.take_paused_wait("e:/photos/never", t0), None);
    }
}

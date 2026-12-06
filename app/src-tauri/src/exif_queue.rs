//! Which collection's camera-info (EXIF) pass runs now (#692).
//!
//! Opening a collection starts its EXIF pass (`library_exif`). JW clicked through three first-opened folders in a row and the
//! three passes, each reading cold raw headers, held the index pool for 16-42 s while the folder on screen counted nothing.
//!
//! So: opening a collection stops the passes of the others between files. A stopped pass loses nothing (what it read is stored,
//! and the next pass skips those files), and it is not forgotten: its collection goes on a list of paused passes, newest left
//! first. When the collection on screen has finished its own EXIF pass and its grouping scan, or nothing is open, the list is
//! run one pass at a time. Opening another collection stops the resumed pass again and puts it back on the list. Background
//! work still always finishes (docs/async.md); it only gives way to what the user is looking at.
//!
//! [`Queue`] is the state and its rules, pure and tested alone; the functions below it hold one in a lock and start the
//! resumed passes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use storylight_catalog::Catalog;

fn key(path: &str) -> String {
    storylight_ingest::pathkey::canon(path)
}

/// A pass that is running: its collection's key and path, and the flag that stops it.
struct Pass {
    key: String,
    path: String,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Queue {
    /// The key of the collection on screen, if one is.
    open: Option<String>,
    open_exif_done: bool,
    open_scan_done: bool,
    running: Vec<Pass>,
    /// Paths of collections whose pass was stopped, the one left last first.
    paused: Vec<String>,
    /// The key of the paused pass now being resumed (one at a time).
    resuming: Option<String>,
    /// When each paused collection went on the list (by key), so a resumed pass can say how long it waited (#976).
    paused_at: Vec<(String, Instant)>,
}

impl Queue {
    /// `path` is now the collection on screen and is about to run its own pass: stop every other running pass and put its
    /// collection on the paused list, newest first. Returns the flag that stops this pass.
    pub fn opened(&mut self, path: &str) -> Arc<AtomicBool> {
        let k = self.open_state(path);
        self.start(k, path)
    }

    /// [`Queue::opened`] for a collection that opens again while its own pass is still running (JW's 12-11 log: two opens 0.4 s apart ran two
    /// passes, the second 11 s for 0 new, #994): the screen state is the same, but no second pass starts; `None` then.
    pub fn opened_once(&mut self, path: &str) -> Option<Arc<AtomicBool>> {
        let k = key(path);
        let running = self.running.iter().any(|p| p.key == k);
        let k = self.open_state(path);
        (!running).then(|| self.start(k, path))
    }

    fn open_state(&mut self, path: &str) -> String {
        let k = key(path);
        let left: Vec<(String, String)> = self.running.iter().filter(|p| p.key != k).map(|p| (p.key.clone(), p.path.clone())).collect();
        for p in self.running.iter().filter(|p| p.key != k) {
            p.stop.store(true, Ordering::Relaxed);
        }
        for (lk, lp) in left {
            self.paused.retain(|x| key(x) != lk);
            self.note_paused(&lp, Instant::now());
            self.paused.insert(0, lp);
        }
        self.paused.retain(|x| key(x) != k);
        if self.resuming.as_deref() == Some(k.as_str()) {
            self.resuming = None;
        }
        self.open = Some(k.clone());
        self.open_exif_done = false;
        self.open_scan_done = false;
        k
    }

    fn start(&mut self, k: String, path: &str) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        self.running.push(Pass { key: k, path: path.to_string(), stop: stop.clone() });
        stop
    }

    /// A pass ended. `complete`: it read every file it had; if not, it was stopped, and its collection stays (or goes back)
    /// on the paused list unless it is the one on screen.
    pub fn finished(&mut self, path: &str, stop: &Arc<AtomicBool>, complete: bool) {
        let k = key(path);
        self.running.retain(|p| !Arc::ptr_eq(&p.stop, stop));
        if self.resuming.as_deref() == Some(k.as_str()) {
            self.resuming = None;
        }
        if complete {
            self.paused.retain(|x| key(x) != k);
            if self.open.as_deref() == Some(k.as_str()) {
                self.open_exif_done = true;
            }
        } else if self.open.as_deref() != Some(k.as_str()) && !self.paused.iter().any(|x| key(x) == k) {
            self.note_paused(path, Instant::now());
            self.paused.insert(0, path.to_string());
        }
    }

    /// The grouping scan of `path` ended (or had nothing to do).
    pub fn scan_done(&mut self, path: &str) {
        if self.open.as_deref() == Some(key(path).as_str()) {
            self.open_scan_done = true;
        }
    }

    /// No collection is on screen (Home, Develop, Settings).
    pub fn idle(&mut self) {
        self.open = None;
    }

    /// The next paused pass to run, if now is the time: the collection on screen has finished its pass and its scan (or none
    /// is open), no other pass is still running or finishing its last file, and no paused pass is already being resumed.
    pub fn next_resume(&mut self) -> Option<(String, Arc<AtomicBool>)> {
        self.next_resume_by(&|_| false)
    }

    /// [`Queue::next_resume`] with the place function's say (#986 A3-3): a paused collection that an assistant's outstanding call names (`named`,
    /// place 4) goes before the others, which stay in their order (this collection first, then newest left first). When it is time is unchanged:
    /// the collection on screen and any running pass are never kept waiting by it, and one pass runs at a time.
    pub fn next_resume_by(&mut self, named: &dyn Fn(&str) -> bool) -> Option<(String, Arc<AtomicBool>)> {
        let ready = match &self.open {
            None => true,
            Some(_) => self.open_exif_done && self.open_scan_done,
        };
        if !ready || self.resuming.is_some() || self.paused.is_empty() || !self.running.is_empty() {
            return None;
        }
        let first = self.paused.iter().position(|p| named(p)).unwrap_or(0);
        let path = self.paused.remove(first);
        let k = key(&path);
        self.resuming = Some(k.clone());
        let stop = self.start(k, &path);
        Some((path, stop))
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

    /// Collections that have raws without camera info and nobody has opened (#724): put them LAST on the paused list, behind
    /// every pass that was stopped for the one on screen, so they run when nothing else wants the pool. A collection that is
    /// running, on screen or already listed is left as it is.
    pub fn seed(&mut self, paths: &[String]) {
        for p in paths {
            let k = key(p);
            if self.running.iter().any(|r| r.key == k) || self.open.as_deref() == Some(k.as_str()) || self.resuming.as_deref() == Some(k.as_str()) || self.paused.iter().any(|x| key(x) == k) {
                continue;
            }
            self.note_paused(p, Instant::now());
            self.paused.push(p.clone());
        }
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    open: None,
    open_exif_done: false,
    open_scan_done: false,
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

/// The collection at `path` is on screen and starts its camera-data pass: `pass` runs it (the work queue's per-photo jobs, #1004), and the
/// queue is told when it ends, so the paused collections go on (one at a time). A pass of this collection already running (a quick second open,
/// #994) means no second one: `Ok(0)`. The one runner of `library_exif`; the resumed passes of [`resume_next`] end the same way.
pub async fn run_one<F, Fut>(path: &str, pass: F) -> Result<usize, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<usize, String>>,
{
    let Some(stop) = with(|q| q.opened_once(path)) else { return Ok(0) };
    let r = pass().await;
    // The queue's jobs are never stopped part way (a collection left behind just waits in its lane), so a pass that ends has read what it had.
    finished(path, &stop, true);
    r
}

/// A pass ended; start the next paused one if it is time.
pub fn finished(path: &str, stop: &Arc<AtomicBool>, complete: bool) {
    with(|q| q.finished(path, stop, complete));
    resume_next();
}

/// The grouping scan of `path` ended.
pub fn scan_done(path: &str) {
    with(|q| q.scan_done(path));
    resume_next();
}

/// Nothing is on screen any more.
pub fn idle() {
    with(|q| q.idle());
    resume_next();
}

/// Run the next paused pass, if it is time. Each resumed pass asks again when it ends, so they run one at a time.
fn resume_next() {
    let Some((path, stop)) = with(|q| q.next_resume_by(&|p| crate::mcp_calls::names_collection(p))) else { return };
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
        with(|q| q.finished(&path, &stop, true));
        return;
    };
    tauri::async_runtime::spawn(async move {
        crate::applog::proc(&format!("exif pass RESUMED: {}", crate::applog::base(&path)));
        // On the work queue like the open collection's own pass (#1004): per photo, in the lane of its place (a collection that is not open waits
        // behind the one that is), not a whole-folder pass on the index pool.
        if let Err(e) = crate::library_cmds::exif_ranked(cat, path.clone()).await {
            crate::applog::warn("proc", &format!("resumed exif pass failed for {path}: {e}"));
        }
        finished(&path, &stop, true); // complete either way: do not loop on a failing pass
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

    fn stopped(f: &Arc<AtomicBool>) -> bool {
        f.load(Ordering::Relaxed)
    }

    /// #986 A3-3: a paused collection an assistant's call names runs first; the rest keep their order; with nothing named it is today's order; and
    /// it is never resumed before it is time (the open collection's pass and scan come first).
    #[test]
    fn a_paused_collection_an_assistant_names_is_resumed_first() {
        let mut q = Queue::default();
        let a = q.opened("E:/Photography/2025/A");
        let b = q.opened("E:/Photography/2025/B");
        let c = q.opened("E:/Photography/2025/C"); // paused: B, A (newest left first)
        q.finished("E:/Photography/2025/A", &a, false); // the stopped passes end between files
        q.finished("E:/Photography/2025/B", &b, false);
        q.seed(&["E:/Photography/2025/D".to_string()]); // paused: B, A, D
        let named_d = |p: &str| p.ends_with("/D");
        assert!(q.next_resume_by(&named_d).is_none(), "the open collection is still reading: nothing resumes, named or not");
        q.finished("E:/Photography/2025/C", &c, true);
        q.scan_done("E:/Photography/2025/C");
        let (first, stop) = q.next_resume_by(&named_d).expect("it is time");
        assert_eq!(first, "E:/Photography/2025/D", "the one a call names goes before B and A");
        q.finished(&first, &stop, true);
        let (second, stop) = q.next_resume_by(&|_| false).expect("next");
        assert_eq!(second, "E:/Photography/2025/B", "the others keep today's order");
        q.finished(&second, &stop, true);
        assert_eq!(q.paused(), vec!["E:/Photography/2025/A"]);
    }

    /// Opening a collection stops the other passes and lists their collections, the one left last first, once each.
    #[test]
    fn opening_a_collection_stops_the_other_passes_and_lists_them_newest_first() {
        let mut q = Queue::default();
        let a = q.opened("E:/Photography/2025/A");
        let b = q.opened("E:/Photography/2025/B");
        assert!(stopped(&a), "A was left for B");
        assert!(!stopped(&b));
        let c = q.opened("E:/Photography/2025/C");
        assert!(stopped(&b) && !stopped(&c));
        assert_eq!(q.paused(), vec!["E:/Photography/2025/B", "E:/Photography/2025/A"], "newest left first");
        // A comes back while it is still stopped-but-listed: it is the open one now and leaves the list
        let a2 = q.opened("e:/photography/2025/a");
        assert!(stopped(&c) && !stopped(&a2));
        assert_eq!(q.paused(), vec!["E:/Photography/2025/C", "E:/Photography/2025/B"], "no duplicates, A is off the list");
    }

    /// The paused passes wait for the open collection's own pass and scan, then run one at a time, newest first.
    #[test]
    fn paused_passes_resume_after_the_open_collections_pass_and_scan_one_at_a_time() {
        let mut q = Queue::default();
        let a = q.opened("E:/x/A");
        let b = q.opened("E:/x/B");
        let c = q.opened("E:/x/C");
        q.finished("E:/x/A", &a, false);
        q.finished("E:/x/B", &b, false);
        assert!(q.next_resume().is_none(), "C is still reading");
        q.finished("E:/x/C", &c, true);
        assert!(q.next_resume().is_none(), "C's scan is not done");
        q.scan_done("E:/x/C");
        let (p, fb) = q.next_resume().expect("now");
        assert_eq!(p, "E:/x/B", "the one left last goes first");
        assert!(q.next_resume().is_none(), "one at a time");
        q.finished(&p, &fb, true);
        let (p2, fa) = q.next_resume().expect("then A");
        assert_eq!(p2, "E:/x/A");
        q.finished(&p2, &fa, true);
        assert!(q.next_resume().is_none() && q.paused().is_empty());
    }

    /// A resumed pass is stopped again by the next open and goes back on the list; its collection is not lost.
    #[test]
    fn a_resumed_pass_is_stopped_by_the_next_open_and_goes_back_on_the_list() {
        let mut q = Queue::default();
        let a = q.opened("E:/x/A");
        let b = q.opened("E:/x/B");
        q.finished("E:/x/A", &a, false);
        q.finished("E:/x/B", &b, true);
        q.scan_done("E:/x/B");
        let (p, fa) = q.next_resume().expect("A resumes");
        assert_eq!(p, "E:/x/A");
        let d = q.opened("E:/x/D");
        assert!(stopped(&fa), "D stops the resumed pass");
        assert_eq!(q.paused(), vec!["E:/x/A"]);
        q.finished("E:/x/A", &fa, false);
        assert_eq!(q.paused(), vec!["E:/x/A"], "still once");
        q.finished("E:/x/D", &d, true);
        q.scan_done("E:/x/D");
        assert_eq!(q.next_resume().map(|r| r.0), Some("E:/x/A".to_string()), "and it resumes again after D");
    }

    /// #994: a collection opened twice in quick succession (JW's 12-11 log, 0.4 s apart) runs one pass, not two.
    #[test]
    fn opening_a_collection_twice_runs_one_pass() {
        let mut q = Queue::default();
        let first = q.opened_once("E:/x/A");
        assert!(first.is_some(), "the first open starts its pass");
        assert!(q.opened_once("E:/x/a").is_none(), "the second open of the same collection starts none while that one runs");
        let stop = first.unwrap();
        q.finished("E:/x/A", &stop, true);
        assert!(q.opened_once("E:/x/A").is_some(), "after it ended, an open starts a pass again");
    }

    /// #1047 (the ranked switch's off-branch went, and with it the only caller of `opened_once`): an open of a collection whose camera-data pass is
    /// still running starts no second one (#994), through the one runner both `library_exif` and the resumed passes use; the pass that ran is
    /// finished in the queue so the next paused one can go, and a pass that failed is too (it must not block the list).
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
                    r1.fetch_add(1, Ordering::SeqCst);
                    let _ = go_rx.await;
                    Ok(5)
                })
                .await
            });
            while ran.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            let r2 = ran.clone();
            let second = run_one("e:/runner-test/a", || async move {
                r2.fetch_add(1, Ordering::SeqCst);
                Ok(9)
            })
            .await;
            assert_eq!(second, Ok(0), "the second open of the same collection starts none while that one runs");
            assert_eq!(ran.load(Ordering::SeqCst), 1);
            go_tx.send(()).unwrap();
            assert_eq!(first.await.unwrap(), Ok(5));
            assert!(with(|q| q.running.iter().all(|p| p.key != key(path))), "it is finished in the queue when it ends");
            let again = run_one(path, || async { Ok(2) }).await;
            assert_eq!(again, Ok(2), "after it ended, an open starts a pass again");
            let failed = run_one(path, || async { Err("no drive".to_string()) }).await;
            assert_eq!(failed, Err("no drive".to_string()));
            assert!(with(|q| q.running.iter().all(|p| p.key != key(path))), "a failed pass does not stay in the queue's running list");
        });
    }

    /// With nothing open (Home, Develop) the paused passes run at once; a pass still finishing its last file is waited for.
    #[test]
    fn collections_nobody_opened_are_queued_last_and_never_twice() {
        let mut q = Queue::default();
        let open = q.opened("E:/x/Open");
        let other = q.opened("E:/x/Other");
        assert!(stopped(&open));
        // Open was stopped for Other: it is on the list. The seed adds the rest behind it.
        q.seed(&["E:/x/Never1".to_string(), "E:/x/Open".to_string(), "E:/x/OTHER".to_string(), "e:/x/never1".to_string(), "E:/x/Never2".to_string()]);
        assert_eq!(q.paused(), vec!["E:/x/Open", "E:/x/Never1", "E:/x/Never2"], "the one on screen and the listed ones are not added again, each new one once, at the end");
        q.finished("E:/x/Open", &open, false);
        q.finished("E:/x/Other", &other, true);
        q.scan_done("E:/x/Other");
        let (first, f1) = q.next_resume().expect("the stopped pass first");
        assert_eq!(first, "E:/x/Open");
        q.finished(&first, &f1, true);
        let (second, f2) = q.next_resume().expect("then the seeded ones, in order");
        assert_eq!(second, "E:/x/Never1");
        q.finished(&second, &f2, true);
        assert_eq!(q.next_resume().map(|r| r.0), Some("E:/x/Never2".to_string()));
    }

    #[test]
    fn with_nothing_open_the_list_runs_but_not_while_another_pass_is_finishing() {
        let mut q = Queue::default();
        let a = q.opened("E:/x/A");
        let b = q.opened("E:/x/B");
        q.idle();
        assert!(q.next_resume().is_none(), "A is still finishing its last file, and B is running");
        q.finished("E:/x/A", &a, false);
        assert!(q.next_resume().is_none(), "B is running");
        q.finished("E:/x/B", &b, true);
        assert_eq!(q.next_resume().map(|r| r.0), Some("E:/x/A".to_string()));
    }

    /// #976: a collection's wait on the paused list runs from the first time it went on it to its resume, and is told once.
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

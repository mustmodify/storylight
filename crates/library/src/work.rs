//! The per-photo work queue (docs/design/per-photo-scheduling.md §3.2, §3.3; #45
//! Phase B, slice B1).
//!
//! One job per photo, each saying what it wants done, served best lane first:
//! a photo a user action waits on, then the open stack, then the stacks on
//! screen, then the rest of the open collection, then collections you left. The
//! queue knows nothing about what a job does; whoever starts [`Workers`] says
//! (the app's closure throttles, measures and publishes). No app dependency, so
//! tests and `slcli` can use it.
//!
//! Not wired to any chore yet: B1 lands the queue and its bench
//! (`examples/queue_bench.rs`), B2 onward move the chores onto it.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Where a job stands in the queue, best first (the derived order is the serving
/// order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    /// A user request waiting on this exact photo.
    Action,
    /// The open stack, or the photo in Develop.
    Open,
    /// Stacks on screen.
    Visible,
    /// The rest of the open collection.
    Collection,
    /// Any other collection, and post-import work.
    #[default]
    Background,
}

const LANES: usize = 5;

impl Lane {
    fn index(self) -> usize {
        self as usize
    }
}

/// What a job wants done for its photo. Two chores wanting the same photo become
/// one job with both wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Want {
    pub signature: bool,
    pub exif: bool,
    pub sharp: bool,
    pub stats: bool,
    pub blown: bool,
    pub subjects: bool,
    pub raw_blown: bool,
}

impl Want {
    fn merged(self, o: Want) -> Want {
        Want {
            signature: self.signature || o.signature,
            exif: self.exif || o.exif,
            sharp: self.sharp || o.sharp,
            stats: self.stats || o.stats,
            blown: self.blown || o.blown,
            subjects: self.subjects || o.subjects,
            raw_blown: self.raw_blown || o.raw_blown,
        }
    }
}

/// What the queue holds for one photo (#1032): see [`WorkQueue::pending_for`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    /// What is waiting in the queue, if anything is.
    pub queued: Option<Want>,
    /// What a worker is doing for the photo now, if one is.
    pub running: Option<Want>,
    /// The lane limit that keeps the queued part from being served now (`"health"`, `"splash"`, ...), if one does.
    pub held: Option<&'static str>,
    /// A better-placed job is queued ahead of it (the photos on screen go first).
    pub behind: bool,
}

/// One photo's pending work. `photo` is its canonical path key (one job per
/// photo, whichever collection asked); `order` sorts jobs within a lane (the
/// caller's choice: arrival, drawer position, capture time).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub photo: String,
    pub collection: String,
    pub want: Want,
    pub lane: Lane,
    pub order: u64,
}

/// The serving order: lane, then the caller's order, then arrival.
type Key = (Lane, u64, u64);

/// The place number (1 to 7; 0 unknown) a job stands in when it is queued, asked of the app that owns the screen: the library does not know places (#1016).
static PLACE_HOOK: std::sync::OnceLock<fn(&str, &str) -> u8> = std::sync::OnceLock::new();

/// Install the function that says a queued job's place number from its photo and its collection. Once; later calls are ignored.
pub fn set_place_hook(f: fn(&str, &str) -> u8) {
    let _ = PLACE_HOOK.set(f);
}

struct Entry {
    job: Job,
    arrival: u64,
    /// For the measuring line (#976): when the job was queued, its place then, and how many jobs had been served by then.
    pushed_at: Instant,
    lane_at_push: Lane,
    place_at_push: u8,
    served_at_push: u64,
}

/// How long a job waited and what held it (#976), handed to the worker that takes it: [`take_wait`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitInfo {
    pub waited: Duration,
    /// Its place when it was queued and when it was taken (the screen moving changes it).
    pub lane_at_push: Lane,
    /// The place number it had when it was queued (0 when not known): the same place function as `shadow_place`, asked at the push (#1016).
    pub place_at_push: u8,
    pub lane_at_pop: Lane,
    /// What held it: a lane limit that covered its lane while it waited (`"health"`, `"splash"`, ...), if any.
    pub limit: Option<&'static str>,
    /// A collection hold skipped it while it waited.
    pub collection_held: bool,
    /// Jobs served while it waited.
    pub served_meanwhile: u64,
}

/// A lane limit's history: its lane and until when (None while it holds). Kept after it ends so a job that waited through it can say so.
#[derive(Clone, Copy, Debug)]
struct LimitSpan {
    lane: Lane,
    until: Option<Instant>,
}

impl Entry {
    fn key(&self) -> Key {
        (self.job.lane, self.job.order, self.arrival)
    }
}

#[derive(Default)]
struct State {
    by_key: BTreeMap<Key, String>,
    jobs: HashMap<String, Entry>,
    next_arrival: u64,
    /// Jobs a worker has taken and not yet finished ([`WorkQueue::job_done`]).
    running: usize,
    /// The photos those jobs are about, with what each was asked to do, so the hover card can say a photo's work is running now (#1032).
    running_photos: HashMap<String, Want>,
    closed: bool,
    /// The worst lane the workers may take from right now, per reason
    /// ([`WorkQueue::set_limit`]); the best of them holds.
    limits: HashMap<&'static str, Lane>,
    /// Collections whose jobs are not served right now
    /// ([`WorkQueue::set_collection_hold`]), by canonical path.
    held: std::collections::HashSet<String>,
    /// Every lane limit that has held, with when ([`WaitInfo::limit`]): a handful of static reasons, so it does not grow.
    limit_log: HashMap<&'static str, LimitSpan>,
    /// Every collection hold, by canonical key: None while it holds, else when it was lifted ([`WaitInfo::collection_held`]). One entry
    /// per collection ever held, so it does not grow with the jobs.
    hold_log: HashMap<String, Option<Instant>>,
    /// Jobs served so far, for [`WaitInfo::served_meanwhile`].
    served: u64,
}

/// The queue. Cloning shares it.
#[derive(Clone, Default)]
pub struct WorkQueue {
    inner: Arc<(Mutex<State>, Condvar)>,
}

impl WorkQueue {
    pub fn new() -> WorkQueue {
        WorkQueue::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue a job. A photo already queued keeps one job: the wants are merged
    /// and it takes the better of the two places.
    pub fn push(&self, job: Job) {
        self.push_at(job, Instant::now());
    }

    /// [`WorkQueue::push`] at a given time (a test's clock).
    pub fn push_at(&self, job: Job, now: Instant) {
        let mut s = self.lock();
        if s.closed {
            return;
        }
        match s.jobs.remove(&job.photo) {
            Some(mut old) => {
                let old_key = old.key();
                s.by_key.remove(&old_key);
                old.job.want = old.job.want.merged(job.want);
                if (job.lane, job.order) < (old.job.lane, old.job.order) {
                    old.lane_at_push = old.lane_at_push.min(job.lane);
                    old.job.lane = job.lane;
                    old.job.order = job.order;
                    old.job.collection = job.collection;
                }
                s.by_key.insert(old.key(), old.job.photo.clone());
                s.jobs.insert(old.job.photo.clone(), old);
            }
            None => {
                let arrival = s.next_arrival;
                s.next_arrival += 1;
                let place_at_push = PLACE_HOOK.get().map_or(0, |f| f(&job.photo, &job.collection));
                let e = Entry { lane_at_push: job.lane, place_at_push, job, arrival, pushed_at: now, served_at_push: s.served };
                s.by_key.insert(e.key(), e.job.photo.clone());
                s.jobs.insert(e.job.photo.clone(), e);
            }
        }
        drop(s);
        self.inner.1.notify_all();
    }

    /// Serve only jobs in `worst` or a better lane while `reason` holds, until it
    /// is set back to [`Lane::Background`]. Several reasons can hold at once (a
    /// grouping scan, a machine at red); the best limit wins. A worker never
    /// sleeps holding a job for it: work the limit keeps back just stays queued,
    /// so an `Open` job always finds a free worker.
    pub fn set_limit(&self, reason: &'static str, worst: Lane) {
        self.set_limit_at(reason, worst, Instant::now());
    }

    /// [`WorkQueue::set_limit`] at a given time (a test's clock).
    pub fn set_limit_at(&self, reason: &'static str, worst: Lane, now: Instant) {
        let mut s = self.lock();
        if worst == Lane::Background {
            s.limits.remove(reason);
            if let Some(span) = s.limit_log.get_mut(reason) {
                span.until.get_or_insert(now);
            }
        } else {
            let was = s.limits.insert(reason, worst);
            if was != Some(worst) {
                s.limit_log.insert(reason, LimitSpan { lane: worst, until: None });
            }
        }
        drop(s);
        self.inner.1.notify_all();
    }

    /// Do not serve `collection`'s jobs while `held` (a user action in it asked the
    /// scan to stand aside, `control/pause`): they stay queued, in place, and no
    /// worker parks for it; the other collections' jobs go on. Held for good until
    /// released.
    pub fn set_collection_hold(&self, collection: &str, held: bool) {
        self.set_collection_hold_at(collection, held, Instant::now());
    }

    /// [`WorkQueue::set_collection_hold`] at a given time (a test's clock).
    pub fn set_collection_hold_at(&self, collection: &str, held: bool, now: Instant) {
        let key = storylight_ingest::pathkey::canon(collection);
        let mut s = self.lock();
        if held {
            if s.held.insert(key.clone()) {
                s.hold_log.insert(key, None);
            }
        } else if s.held.remove(&key) {
            s.hold_log.insert(key, Some(now));
        }
        drop(s);
        self.inner.1.notify_all();
    }

    fn take_first(s: &mut State, worst: Lane, now: Instant) -> Option<Job> {
        let limit = s.limits.values().copied().min().unwrap_or(Lane::Background);
        let allowed = worst.min(limit);
        let mut found = None;
        for (&key, photo) in s.by_key.iter() {
            if key.0 > allowed {
                break; // sorted: nothing behind it is better
            }
            let held = !s.held.is_empty()
                && s.jobs.get(photo).is_some_and(|e| s.held.contains(&storylight_ingest::pathkey::canon(&e.job.collection)));
            if !held {
                found = Some(key);
                break;
            }
        }
        let key = found?;
        let photo = s.by_key.remove(&key)?;
        let entry = s.jobs.remove(&photo)?;
        s.running += 1;
        s.running_photos.insert(entry.job.photo.clone(), entry.job.want);
        s.served += 1;
        // what held it: the strictest lane limit that covered its place and overlapped its wait (#976)
        let limit = s
            .limit_log
            .iter()
            .filter(|(_, span)| entry.lane_at_push.max(entry.job.lane) > span.lane && span.until.map_or(true, |u| u > entry.pushed_at))
            .min_by(|a, b| a.1.lane.cmp(&b.1.lane).then(a.0.cmp(b.0)))
            .map(|(r, _)| *r);
        let info = WaitInfo {
            waited: now.saturating_duration_since(entry.pushed_at),
            lane_at_push: entry.lane_at_push,
            place_at_push: entry.place_at_push,
            lane_at_pop: entry.job.lane,
            limit,
            // a hold of its collection that overlapped its wait: one lookup, no scan of the queue
            collection_held: !s.hold_log.is_empty()
                && s.hold_log.get(&storylight_ingest::pathkey::canon(&entry.job.collection)).is_some_and(|until| until.map_or(true, |u| u > entry.pushed_at)),
            served_meanwhile: s.served.saturating_sub(entry.served_at_push).saturating_sub(1),
        };
        LAST_WAIT.with(|w| w.set(Some(info)));
        Some(entry.job)
    }

    /// The best job in `worst` or a better lane, without waiting.
    pub fn try_pop_up_to(&self, worst: Lane) -> Option<Job> {
        Self::take_first(&mut self.lock(), worst, Instant::now())
    }

    /// The best job in `worst` or a better lane; waits for one. `None` once the
    /// queue is closed.
    pub fn pop_up_to(&self, worst: Lane) -> Option<Job> {
        let mut s = self.lock();
        loop {
            if s.closed {
                return None;
            }
            if let Some(j) = Self::take_first(&mut s, worst, Instant::now()) {
                return Some(j);
            }
            s = self.inner.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The best job of any lane; waits for one. `None` once the queue is closed.
    pub fn pop(&self) -> Option<Job> {
        self.pop_up_to(Lane::Background)
    }

    /// The screen moved: ask `rank` for every queued job's lane and order again.
    /// An `Action` job stays where it is (a person is waiting on it).
    pub fn reprioritise(&self, rank: impl Fn(&Job) -> (Lane, u64)) {
        let mut s = self.lock();
        let mut entries: Vec<Entry> = s.jobs.drain().map(|(_, e)| e).collect();
        s.by_key.clear();
        for mut e in entries.drain(..) {
            if e.job.lane != Lane::Action {
                let (lane, order) = rank(&e.job);
                e.job.lane = lane;
                e.job.order = order;
            }
            s.by_key.insert(e.key(), e.job.photo.clone());
            s.jobs.insert(e.job.photo.clone(), e);
        }
        drop(s);
        self.inner.1.notify_all();
    }

    /// Drop every queued job of `collection` (it was reset or deleted). Returns
    /// how many.
    pub fn cancel_collection(&self, collection: &str) -> usize {
        let mut s = self.lock();
        let gone: Vec<(String, Key)> =
            s.jobs.iter().filter(|(_, e)| e.job.collection == collection).map(|(p, e)| (p.clone(), e.key())).collect();
        for (photo, key) in &gone {
            s.jobs.remove(photo);
            s.by_key.remove(key);
        }
        gone.len()
    }

    /// Queued jobs per lane, in [`Lane`] order, for the Tasks panel.
    pub fn len_by_lane(&self) -> [usize; LANES] {
        let mut n = [0; LANES];
        for e in self.lock().jobs.values() {
            n[e.job.lane.index()] += 1;
        }
        n
    }

    pub fn len(&self) -> usize {
        self.lock().jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Jobs queued plus jobs a worker is running: nonzero while this queue has any
    /// chore work in hand (the raw check yields to it).
    pub fn pending(&self) -> usize {
        let s = self.lock();
        s.jobs.len() + s.running
    }

    /// A worker finished the job it took, about `photo`. ([`Workers`] calls this; a caller that
    /// pops by hand does too.)
    pub fn job_done(&self, photo: &str) {
        let mut s = self.lock();
        s.running = s.running.saturating_sub(1);
        s.running_photos.remove(photo);
    }

    /// What the queue holds for one photo (`photo` is its canonical key), for the status card on the gold dot (#1032): what is queued, what is running
    /// now, and why the queued part waits. One lookup under the lock; `None` when the photo has nothing in the queue.
    pub fn pending_for(&self, photo: &str) -> Option<Pending> {
        let s = self.lock();
        let queued = s.jobs.get(photo);
        let running = s.running_photos.get(photo).copied();
        if queued.is_none() && running.is_none() {
            return None;
        }
        let (held, behind) = match queued {
            Some(e) => {
                // the strictest lane limit covering its lane keeps it from being served now: the reason it names
                let held = s.limits.iter().filter(|(_, lane)| e.job.lane > **lane).min_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0))).map(|(r, _)| *r);
                let behind = s.by_key.keys().next().is_some_and(|first| *first < e.key());
                (held, behind)
            }
            None => (None, false),
        };
        Some(Pending { queued: queued.map(|e| e.job.want), running, held, behind })
    }

    /// No more jobs will be served: blocked pops return `None`, pushes are ignored.
    pub fn close(&self) {
        self.lock().closed = true;
        self.inner.1.notify_all();
    }
}

thread_local! {
    /// How long the job this thread last took waited (#976); [`take_wait`] reads and clears it.
    static LAST_WAIT: Cell<Option<WaitInfo>> = const { Cell::new(None) };
    static ON_WORKER: Cell<bool> = const { Cell::new(false) };
    static BACKGROUND_JOB: Cell<bool> = const { Cell::new(false) };
}

/// How long the job this thread just popped waited, and what held it (#976): called once by whoever runs the job, right after the pop.
/// `None` when this thread has not popped one (or already took it).
pub fn take_wait() -> Option<WaitInfo> {
    LAST_WAIT.with(|w| w.take())
}

/// Whether the calling worker is running a background job: one for the rest of the open
/// collection or another collection, which no user is waiting on. Its disk reads go in
/// background mode ([`crate::BackgroundMode`]); a job on a better lane keeps normal I/O.
pub fn on_background_job() -> bool {
    BACKGROUND_JOB.with(|b| b.get())
}

/// Whether the calling thread is one of the [`Workers`]. Work done there is
/// background work (lowest priority, the decode pool), as on a chore-pool thread.
pub fn on_worker() -> bool {
    ON_WORKER.with(|w| w.get())
}

/// How many workers to start: half the machine less one, never fewer than two.
pub fn default_workers() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (cores / 2).saturating_sub(1).max(2)
}

/// The threads that serve the queue, at the lowest OS priority.
pub struct Workers {
    queue: WorkQueue,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl Workers {
    /// Start `n` workers (at least two) running `run` on each job, best job of
    /// any lane first. `run` is where a caller throttles, measures and publishes.
    /// (A worker reserved for the `Open` lane was measured and dropped: 3.7 s
    /// against 3.8 s to measure an opened stack, within the runs' spread, and a
    /// slower whole pass.)
    pub fn start(queue: &WorkQueue, n: usize, run: impl Fn(Job) + Send + Sync + 'static) -> Workers {
        let run = Arc::new(run);
        let handles = (0..n.max(2))
            .map(|i| {
                let (queue, run) = (queue.clone(), run.clone());
                storylight_threads::spawn_named(&format!("sl-work-{i}"), storylight_threads::Kind::Worker, storylight_threads::Prio::Lowest, move || {
                        ON_WORKER.with(|w| w.set(true));
                        while let Some(job) = queue.pop() {
                            BACKGROUND_JOB.with(|b| b.set(job.lane >= Lane::Collection));
                            // A job that panics must not take its worker with it.
                            let photo = job.photo.clone();
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job)));
                            BACKGROUND_JOB.with(|b| b.set(false));
                            queue.job_done(&photo);
                        }
                    })
                    .expect("work thread")
            })
            .collect();
        Workers { queue: queue.clone(), handles }
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    /// Close the queue and wait for each worker to finish its current job.
    pub fn stop(self) {
        self.queue.close();
        for h in self.handles {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    fn job(photo: &str, collection: &str, lane: Lane, order: u64) -> Job {
        Job { photo: photo.into(), collection: collection.into(), want: Want { sharp: true, ..Default::default() }, lane, order }
    }

    fn drain(q: &WorkQueue) -> Vec<String> {
        std::iter::from_fn(|| q.try_pop_up_to(Lane::Background)).map(|j| j.photo).collect()
    }

    /// Wait until `f` holds, for at most 5 s.
    fn eventually(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A gate a fake job can block on.
    #[derive(Clone, Default)]
    struct Gate(Arc<(Mutex<bool>, Condvar)>);

    impl Gate {
        fn wait(&self) {
            let mut open = self.0 .0.lock().unwrap();
            while !*open {
                open = self.0 .1.wait(open).unwrap();
            }
        }
        fn open(&self) {
            *self.0 .0.lock().unwrap() = true;
            self.0 .1.notify_all();
        }
    }

    #[test]
    fn pop_serves_lanes_in_order_then_the_callers_order_then_arrival() {
        let q = WorkQueue::new();
        q.push(job("bg", "b", Lane::Background, 0));
        q.push(job("col9", "a", Lane::Collection, 9));
        q.push(job("col1", "a", Lane::Collection, 1));
        q.push(job("vis", "a", Lane::Visible, 5));
        q.push(job("open", "a", Lane::Open, 5));
        q.push(job("act", "a", Lane::Action, 7));
        q.push(job("col1b", "a", Lane::Collection, 1)); // same order as col1: arrival decides
        assert_eq!(drain(&q), ["act", "open", "vis", "col1", "col1b", "col9", "bg"]);
        assert!(q.is_empty());
        // A lane limit leaves worse jobs queued.
        q.push(job("col", "a", Lane::Collection, 0));
        assert!(q.try_pop_up_to(Lane::Open).is_none());
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn pushing_a_queued_photo_merges_wants_and_keeps_the_better_place() {
        let q = WorkQueue::new();
        q.push(job("p", "a", Lane::Collection, 4));
        q.push(Job { want: Want { exif: true, ..Default::default() }, ..job("p", "a", Lane::Open, 2) });
        q.push(job("p", "a", Lane::Background, 0)); // worse: ignored for the place
        assert_eq!(q.len(), 1, "one job per photo");
        assert_eq!(q.len_by_lane(), [0, 1, 0, 0, 0]);
        let j = q.try_pop_up_to(Lane::Background).unwrap();
        assert_eq!((j.lane, j.order), (Lane::Open, 2));
        assert!(j.want.sharp && j.want.exif && !j.want.stats, "{:?}", j.want);
    }

    #[test]
    fn reprioritise_moves_a_left_collection_behind_the_open_one() {
        let q = WorkQueue::new();
        for i in 0..100 {
            q.push(job(&format!("a{i}"), "a", Lane::Collection, i));
        }
        q.push(job("act", "a", Lane::Action, 0));
        // The user moves to collection b, whose jobs arrive after.
        for i in 0..100 {
            q.push(job(&format!("b{i}"), "b", Lane::Collection, i));
        }
        q.reprioritise(|j| if j.collection == "b" { (Lane::Collection, j.order) } else { (Lane::Background, j.order) });
        let served = drain(&q);
        assert_eq!(served[0], "act", "an action stays an action");
        assert!(served[1..101].iter().all(|p| p.starts_with('b')), "all of b before any of a: {:?}", &served[1..4]);
        assert!(served[101..].iter().all(|p| p.starts_with('a')));
        assert_eq!(served.len(), 201, "nothing is lost");
    }

    #[test]
    fn cancel_collection_drops_its_jobs_and_lanes_are_counted() {
        let q = WorkQueue::new();
        q.push(job("a1", "a", Lane::Collection, 1));
        q.push(job("a2", "a", Lane::Background, 2));
        q.push(job("b1", "b", Lane::Visible, 1));
        assert_eq!(q.len_by_lane(), [0, 0, 1, 1, 1]);
        assert_eq!(q.cancel_collection("a"), 2);
        assert_eq!(drain(&q), ["b1"]);
    }

    #[test]
    fn the_pool_is_never_one_and_every_worker_takes_any_lane() {
        let q = WorkQueue::new();
        let (started, gate) = (Arc::new(AtomicUsize::new(0)), Gate::default());
        let w = {
            let (started, gate) = (started.clone(), gate.clone());
            Workers::start(&q, 1, move |_| {
                started.fetch_add(1, SeqCst);
                gate.wait();
            })
        };
        assert_eq!(w.len(), 2, "asked for one, built two");
        q.push(job("c0", "a", Lane::Collection, 0));
        q.push(job("c1", "a", Lane::Collection, 1));
        eventually("both workers to be busy with collection jobs", || started.load(SeqCst) == 2);
        gate.open();
        w.stop();
    }

    /// #1032: the queue answers for one photo: its queued wants, why they wait (a lane limit, or better-placed jobs ahead), and nothing for a photo it
    /// does not hold.
    #[test]
    fn what_the_queue_holds_for_one_photo_is_asked_by_path() {
        let q = WorkQueue::new();
        let mut a = job("a", "c", Lane::Collection, 0);
        a.want = Want { sharp: true, stats: true, ..Default::default() };
        q.push(a);
        q.push(job("b", "c", Lane::Visible, 1));
        let p = q.pending_for("a").expect("a is queued");
        assert_eq!(p.queued, Some(Want { sharp: true, stats: true, ..Default::default() }));
        assert_eq!((p.running, p.held, p.behind), (None, None, true), "b, on screen, is served first; nothing limits the lanes");
        q.set_limit("health", Lane::Open);
        assert_eq!(q.pending_for("a").and_then(|p| p.held), Some("health"), "a red processor holds it");
        assert_eq!(q.pending_for("b").and_then(|p| p.held), Some("health"), "and the Visible job too");
        q.set_limit("health", Lane::Background);
        assert!(!q.pending_for("b").unwrap().behind, "the best-placed job is behind nothing");
        assert!(q.pending_for("zzz").is_none(), "a photo with nothing queued has no answer");
    }

    /// #1032: a photo is reported as running from the moment a worker takes its job until the job ends, and not before or after.
    #[test]
    fn a_photo_is_running_while_its_job_runs_and_not_after() {
        let q = WorkQueue::new();
        let gate = Gate::default();
        let w = {
            let gate = gate.clone();
            Workers::start(&q, 2, move |_| gate.wait())
        };
        q.push(job("a", "c", Lane::Collection, 0));
        eventually("the job to be taken", || q.pending_for("a").is_some_and(|p| p.queued.is_none() && p.running.is_some()));
        assert_eq!(q.pending_for("a").and_then(|p| p.running), Some(Want { sharp: true, ..Default::default() }));
        gate.open();
        eventually("the job to end", || q.pending_for("a").is_none());
        w.stop();
    }

    /// #1032: the running set empties when a job ends by panicking, as the running count does (a photo never stays 'running' for good).
    #[test]
    fn a_photo_whose_job_panicked_is_not_left_running() {
        let q = WorkQueue::new();
        let w = Workers::start(&q, 2, |j| {
            if j.photo == "boom" {
                panic!("a job that panics");
            }
        });
        q.push(job("boom", "c", Lane::Collection, 0));
        eventually("the panicked job to be cleared", || q.pending() == 0 && q.pending_for("boom").is_none());
        w.stop();
    }

    #[test]
    fn pending_counts_queued_and_running_jobs() {
        let q = WorkQueue::new();
        let gate = Gate::default();
        let w = {
            let gate = gate.clone();
            Workers::start(&q, 2, move |_| gate.wait())
        };
        q.push(job("a", "c", Lane::Collection, 0));
        q.push(job("b", "c", Lane::Collection, 1));
        q.push(job("c", "c", Lane::Collection, 2));
        eventually("two jobs to be running", || q.len() == 1);
        assert_eq!(q.pending(), 3, "one queued and two running");
        gate.open();
        eventually("nothing left in hand", || q.pending() == 0);
        w.stop();
    }

    #[test]
    fn a_held_collection_is_skipped_in_place_and_the_others_go_on() {
        let q = WorkQueue::new();
        q.push(job("a1", "C:/a", Lane::Collection, 0));
        q.push(job("b1", "C:/b", Lane::Collection, 1));
        q.push(job("a2", "C:/a", Lane::Collection, 2));
        q.set_collection_hold("c:\\A", true); // spelled differently: the same collection
        assert_eq!(q.try_pop_up_to(Lane::Background).map(|j| j.photo).as_deref(), Some("b1"));
        assert!(q.try_pop_up_to(Lane::Background).is_none(), "collection a stays queued while held");
        assert_eq!(q.len(), 2);
        q.set_collection_hold("C:/a", false);
        assert_eq!(drain(&q), ["a1", "a2"], "released, in the place it kept");
    }

    #[test]
    fn limits_from_two_reasons_hold_until_both_are_lifted() {
        let q = WorkQueue::new();
        q.push(job("col", "a", Lane::Collection, 0));
        q.set_limit("scan", Lane::Open);
        q.set_limit("health", Lane::Visible);
        assert!(q.try_pop_up_to(Lane::Background).is_none());
        q.set_limit("scan", Lane::Background);
        assert!(q.try_pop_up_to(Lane::Background).is_none(), "health still holds");
        q.set_limit("health", Lane::Background);
        assert!(q.try_pop_up_to(Lane::Background).is_some());
        q.push(job("o", "a", Lane::Open, 0));
        q.set_limit("health", Lane::Open);
        assert!(q.try_pop_up_to(Lane::Background).is_some(), "an Open job passes any limit down to Open");
    }

    #[test]
    fn a_job_that_panics_does_not_end_its_worker() {
        let q = WorkQueue::new();
        let ran = Arc::new(AtomicUsize::new(0));
        let w = {
            let ran = ran.clone();
            Workers::start(&q, 2, move |j| {
                ran.fetch_add(1, SeqCst);
                if j.photo.starts_with("bad") {
                    panic!("a poison file");
                }
            })
        };
        // Four panics against two workers: both would be gone without the catch.
        for (i, p) in ["bad1", "bad2", "bad3", "bad4", "ok1", "ok2", "ok3"].iter().enumerate() {
            q.push(job(p, "a", Lane::Open, i as u64));
        }
        eventually("every job to run despite the panics", || q.is_empty() && ran.load(SeqCst) == 7);
        w.stop();
    }

    /// MSG-48: a worker knows whether the job it runs is background work (the rest of the
    /// collection, other collections), whose disk reads then yield to the user's; a job a
    /// user waits on (an action, the open stack, the stacks on screen) is not.
    #[test]
    fn a_worker_knows_whether_its_job_is_background_work() {
        assert!(!on_background_job());
        let q = WorkQueue::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let w = {
            let seen = seen.clone();
            Workers::start(&q, 2, move |j| seen.lock().unwrap().push((j.photo, on_background_job())))
        };
        for (name, lane) in [("action", Lane::Action), ("open", Lane::Open), ("visible", Lane::Visible), ("collection", Lane::Collection), ("other", Lane::Background)] {
            q.push(job(name, "a", lane, 0));
        }
        eventually("the jobs to run", || seen.lock().unwrap().len() == 5);
        w.stop();
        let mut got = seen.lock().unwrap().clone();
        got.sort();
        assert_eq!(
            got,
            [("action".to_string(), false), ("collection".to_string(), true), ("open".to_string(), false), ("other".to_string(), true), ("visible".to_string(), false)]
        );
        assert!(!on_background_job(), "the flag belongs to the worker thread");
    }

    #[test]
    fn workers_know_they_are_workers_and_stop_when_the_queue_closes() {
        assert!(!on_worker());
        let q = WorkQueue::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let w = {
            let seen = seen.clone();
            Workers::start(&q, 2, move |j| seen.lock().unwrap().push((j.photo, on_worker())))
        };
        q.push(job("x", "a", Lane::Open, 0));
        eventually("the job to run", || !seen.lock().unwrap().is_empty());
        w.stop(); // joins: a worker blocked in pop returns None
        assert_eq!(*seen.lock().unwrap(), [("x".to_string(), true)]);
        q.push(job("late", "a", Lane::Open, 0));
        assert!(q.is_empty(), "a closed queue takes no more");
    }

    /// #976: a job held by a lane limit says so when it is finally taken: the limit's name, how long, its place then and now.
    #[test]
    fn a_job_held_by_a_limit_reports_the_limit_and_how_long_it_waited() {
        let q = WorkQueue::new();
        let t0 = Instant::now();
        q.set_limit_at("health", Lane::Open, t0);
        q.push_at(job("p", "a", Lane::Collection, 0), t0 + Duration::from_millis(10));
        assert!(q.try_pop_up_to(Lane::Background).is_none(), "held at red");
        q.set_limit_at("health", Lane::Background, t0 + Duration::from_millis(900));
        let taken = {
            let mut s = q.lock();
            WorkQueue::take_first(&mut s, Lane::Background, t0 + Duration::from_millis(1210))
        };
        assert!(taken.is_some());
        let w = take_wait().expect("the wait of the job just taken");
        assert_eq!((w.waited, w.limit, w.lane_at_push, w.lane_at_pop), (Duration::from_millis(1200), Some("health"), Lane::Collection, Lane::Collection));
        assert!(!w.collection_held);
        assert!(take_wait().is_none(), "read once");
    }

    /// A job nothing held reports no limit; a limit that ended before it was queued is not its reason; and a limit that does not
    /// cover its lane (an Open job at red) is not either.
    #[test]
    fn a_limit_that_did_not_hold_the_job_is_not_named() {
        let q = WorkQueue::new();
        let t0 = Instant::now();
        q.set_limit_at("splash", Lane::Open, t0);
        q.set_limit_at("splash", Lane::Background, t0 + Duration::from_millis(100));
        q.push_at(job("late", "a", Lane::Collection, 0), t0 + Duration::from_millis(200));
        q.set_limit_at("health", Lane::Open, t0 + Duration::from_millis(300));
        q.push_at(job("open", "a", Lane::Open, 0), t0 + Duration::from_millis(310));
        let mut s = q.lock();
        WorkQueue::take_first(&mut s, Lane::Background, t0 + Duration::from_millis(320)).unwrap();
        assert_eq!(take_wait().unwrap().limit, None, "the Open job is inside the health limit's lane");
        s.limits.clear();
        WorkQueue::take_first(&mut s, Lane::Background, t0 + Duration::from_millis(330)).unwrap();
        assert_eq!(take_wait().unwrap().limit, Some("health"), "the Collection job waited through the health limit (splash ended before it was queued)");
    }

    /// #1016: a job remembers the place number it had when it was queued, from the app's hook, even when it is taken much later.
    #[test]
    fn a_job_remembers_the_place_it_was_queued_at() {
        set_place_hook(|photo, _| if photo == "on" { 2 } else { 6 });
        let q = WorkQueue::new();
        let t0 = Instant::now();
        q.push_at(job("on", "a", Lane::Visible, 0), t0);
        q.push_at(job("off", "a", Lane::Collection, 1), t0);
        let mut s = q.lock();
        assert_eq!(WorkQueue::take_first(&mut s, Lane::Background, t0 + Duration::from_secs(9)).unwrap().photo, "on");
        assert_eq!(take_wait().unwrap().place_at_push, 2);
        assert_eq!(WorkQueue::take_first(&mut s, Lane::Background, t0 + Duration::from_secs(9)).unwrap().photo, "off");
        assert_eq!(take_wait().unwrap().place_at_push, 6);
    }

    /// A collection hold that overlapped a job's wait is named, one that ended before the job was queued is not, and the jobs served
    /// while it waited are counted.
    #[test]
    fn a_collection_hold_that_overlapped_the_wait_is_reported_and_one_before_it_is_not() {
        let q = WorkQueue::new();
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        q.set_collection_hold_at("a", true, t0);
        q.set_collection_hold_at("a", false, ms(50)); // over before "early" is queued
        q.push_at(job("early", "a", Lane::Collection, 0), ms(100));
        q.push_at(job("held", "b", Lane::Collection, 1), ms(100));
        q.push_at(job("other", "c", Lane::Collection, 2), ms(100));
        q.set_collection_hold_at("b", true, ms(150));
        let mut s = q.lock();
        assert_eq!(WorkQueue::take_first(&mut s, Lane::Background, ms(200)).unwrap().photo, "early");
        assert!(!take_wait().unwrap().collection_held, "its hold ended before it was queued");
        assert_eq!(WorkQueue::take_first(&mut s, Lane::Background, ms(210)).unwrap().photo, "other", "b is held: skipped in place");
        assert!(!take_wait().unwrap().collection_held, "c was never held");
        drop(s);
        q.set_collection_hold_at("b", false, ms(300));
        let mut s = q.lock();
        assert_eq!(WorkQueue::take_first(&mut s, Lane::Background, ms(310)).unwrap().photo, "held");
        let w = take_wait().unwrap();
        assert!(w.collection_held, "{w:?}");
        assert_eq!(w.served_meanwhile, 2, "two jobs went first while it waited");
    }
}

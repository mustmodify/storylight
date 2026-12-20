//! A gate of N permits that hands a freed permit to the best-placed waiter, not the first in line (#987, docs/design/work-scheduling.md
//! §11.6 slice B1).
//!
//! The decode permit used to be a plain semaphore: arrival order. A tile the user is looking at waited behind every tile he had scrolled
//! past. Here a request that finds a permit free takes it with one atomic step and no lock (as before); a request that finds none queues, and
//! each time a permit frees, the waiter with the best place *now* (the live attention report, [`crate::work::permit_rank`]) gets it, with a
//! cap so no waiter is held back for ever (`storylight_metrics::place::next_waiter`). Only the ORDER changes: the number of permits, and
//! every other gate (the health band, the splash), are as they were.
//!
//! The ranked gates are the only gates (the plain semaphores and the `STORYLIGHT_RANKED_PERMITS` switch that chose between them were deleted, #1047): two gates never hand out permits for one resource. No setting for the permit counts: they are constants beside each gate.
//! semaphore then runs), so two gates never both hand out permits for one resource. On by default since #1016 (Tech Lead 3879). No setting for it: it is an internal flag until the Code Reviewer says to remove the old path.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::Instant;
use storylight_metrics::budget::Budget;
use storylight_metrics::place::{next_waiter, Place, Waiter};
use tokio::sync::oneshot;

/// A request's place and its order within the place, from its photo (a path, any spelling), read live each time a permit frees.
pub type RankFn = fn(Option<&str>) -> (Place, u64);

struct Queued {
    photo: Option<String>,
    arrival: u64,
    since: Instant,
    passed_over: u32,
    tx: oneshot::Sender<RankedPermit>,
}

pub struct RankedGate {
    limit: usize,
    /// How many permits may be in use for a request about this photo to be served (#983 D1): read live, so it can rise or fall with the
    /// machine's health. None: the gate's own number for everyone.
    limit_for: Option<fn(Option<&str>) -> usize>,
    /// The budget this gate's running permits are counted in (#983 S3): it follows `in_flight` exactly, so other pools' limits can see it.
    budget: Option<&'static Budget>,
    in_flight: AtomicUsize,
    next_arrival: AtomicU64,
    waiters: Mutex<Vec<Queued>>,
    rank: RankFn,
    cap: u32,
}

/// One permit of a [`RankedGate`]; dropping it frees it (to the best waiter, if any).
pub struct RankedPermit {
    gate: &'static RankedGate,
}

impl Drop for RankedPermit {
    fn drop(&mut self) {
        self.gate.release();
    }
}

impl RankedGate {
    pub const fn new(limit: usize, rank: RankFn, cap: u32) -> RankedGate {
        Self::new_with(limit, rank, cap, None)
    }

    /// A gate whose limit depends on the request's photo and the live state (#983 D1). `limit` is the base: the floor.
    pub const fn new_with(limit: usize, rank: RankFn, cap: u32, limit_for: Option<fn(Option<&str>) -> usize>) -> RankedGate {
        RankedGate { limit, limit_for, budget: None, in_flight: AtomicUsize::new(0), next_arrival: AtomicU64::new(0), waiters: Mutex::new(Vec::new()), rank, cap }
    }

    /// This gate's running permits are counted in `budget` (#983 S3).
    pub const fn counted_in(mut self, budget: &'static Budget) -> RankedGate {
        self.budget = Some(budget);
        self
    }

    fn counted(&self, n: usize, up: bool) {
        if let Some(b) = self.budget {
            if up {
                b.add(n);
            } else {
                b.release(n);
            }
        }
    }

    /// Permits in use now (held, or handed to a waiter that has not yet woken).
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(SeqCst)
    }

    /// How many permits may be in use for a request about `photo` to be served now.
    fn limit_of(&self, photo: Option<&str>) -> usize {
        self.limit_for.map_or(self.limit, |f| f(photo))
    }

    /// Take a permit if fewer than `limit` are in use: one compare-and-swap, no lock.
    fn try_take(&self, limit: usize) -> bool {
        let mut cur = self.in_flight.load(SeqCst);
        loop {
            if cur >= limit {
                return false;
            }
            match self.in_flight.compare_exchange_weak(cur, cur + 1, SeqCst, SeqCst) {
                Ok(_) => {
                    self.counted(1, true);
                    return true;
                }
                Err(now) => cur = now,
            }
        }
    }

    /// A permit for a request about `photo`. Takes one at once when one is free for it; otherwise waits its turn. Dropping the future while it
    /// waits leaves the line without taking a permit (and a permit handed to it in that instant goes to the next waiter).
    pub async fn acquire(&'static self, photo: Option<&str>) -> RankedPermit {
        loop {
            if self.try_take(self.limit_of(photo)) {
                return RankedPermit { gate: self };
            }
            let (tx, rx) = oneshot::channel();
            {
                let mut q = self.waiters.lock().unwrap_or_else(|p| p.into_inner());
                // Look again under the lock: a release that saw no waiter has already freed its permit, and it will not come back for us.
                if self.try_take(self.limit_of(photo)) {
                    return RankedPermit { gate: self };
                }
                let arrival = self.next_arrival.fetch_add(1, SeqCst);
                q.push(Queued { photo: photo.map(str::to_string), arrival, since: Instant::now(), passed_over: 0, tx });
            }
            if let Ok(permit) = rx.await {
                return permit;
            }
            // the sender went without a permit (nothing does that today): ask again
        }
    }

    /// Which queued waiter gets a permit now (an index into `q`), by the live ranking, among those whose limit allows it with `in_use` permits
    /// in use.
    fn pick(&self, q: &[Queued], in_use: usize) -> Option<usize> {
        let now = Instant::now();
        let mut at = Vec::new();
        let ws: Vec<Waiter> = q
            .iter()
            .enumerate()
            .filter(|(_, w)| eligible(self.limit_of(w.photo.as_deref()), in_use))
            .map(|(i, w)| {
                at.push(i);
                let (place, order) = (self.rank)(w.photo.as_deref());
                Waiter { place, order, arrival: w.arrival, passed_over: w.passed_over, waited_ms: now.saturating_duration_since(w.since).as_millis() as u64 }
            })
            .collect();
        next_waiter(&ws, self.cap).map(|i| at[i])
    }

    /// A permit came free: hand it to the best waiter it may go to, or give it back to the pool. Under the lock, so an acquirer that is about to
    /// queue either sees the freed permit (its second look) or is in the line this sees. When the gate has been using more than a waiter's limit,
    /// that waiter is passed over until enough permits are back (lowering never takes a running permit away; it just stops handing out).
    fn release(&'static self) {
        let mut q = self.waiters.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            q.retain(|w| !w.tx.is_closed()); // a waiter whose future was dropped is gone
            let in_use_after = self.in_flight.load(SeqCst).saturating_sub(1);
            let Some(i) = self.pick(&q, in_use_after) else {
                self.in_flight.fetch_sub(1, SeqCst);
                self.counted(1, false);
                return;
            };
            let w = q.remove(i);
            for x in q.iter_mut().filter(|x| x.arrival < w.arrival) {
                x.passed_over += 1; // it was in line before this one and was not chosen
            }
            match w.tx.send(RankedPermit { gate: self }) {
                Ok(()) => return,
                Err(permit) => std::mem::forget(permit), // it went away in this instant: the permit is still ours, to the next
            }
        }
    }

    /// Limits may have risen (the machine got healthier): serve every waiter that can now be served, best first.
    pub fn nudge(&'static self) {
        let mut q = self.waiters.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            q.retain(|w| !w.tx.is_closed());
            let Some(i) = self.pick(&q, self.in_flight.load(SeqCst)) else { return };
            if !self.try_take(self.limit_of(q[i].photo.as_deref())) {
                return; // someone took the room in the meantime
            }
            let w = q.remove(i);
            for x in q.iter_mut().filter(|x| x.arrival < w.arrival) {
                x.passed_over += 1;
            }
            if let Err(permit) = w.tx.send(RankedPermit { gate: self }) {
                std::mem::forget(permit); // it went away in this instant
                self.in_flight.fetch_sub(1, SeqCst);
                self.counted(1, false);
            }
        }
    }
}

/// May a waiter whose limit is `limit` be served while `in_use` permits are in use?
fn eligible(limit: usize, in_use: usize) -> bool {
    in_use < limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    /// A ranking the tests control by the photo's name: "now", "o<N>" (on screen, tile N), "t" this collection, anything else elsewhere.
    fn by_name(photo: Option<&str>) -> (Place, u64) {
        match photo {
            Some("now") => (Place::Now, 0),
            Some(p) if p.starts_with('o') => (Place::OnScreen, p[1..].parse().unwrap_or(0)),
            Some("t") => (Place::ThisCollection, u64::MAX),
            Some(_) => (Place::Elsewhere, u64::MAX),
            None => (Place::Upkeep, u64::MAX),
        }
    }

    fn gate(limit: usize, cap: u32) -> &'static RankedGate {
        Box::leak(Box::new(RankedGate::new(limit, by_name, cap)))
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap()
    }

    /// #983 S3: a gate counted in a budget keeps the budget equal to its permits in use: taken, handed on to a waiter, and given back.
    #[test]
    fn a_counted_gate_keeps_the_budget_equal_to_its_permits_in_use() {
        let budget: &'static Budget = Box::leak(Box::new(Budget::new(100)));
        let g: &'static RankedGate = Box::leak(Box::new(RankedGate::new(2, by_name, 8).counted_in(budget)));
        rt().block_on(async {
            let a = g.acquire(Some("o1")).await;
            let b = g.acquire(Some("o2")).await;
            assert_eq!((g.in_flight(), budget.used()), (2, 2));
            let waiting = tokio::spawn(g.acquire(Some("o3")));
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(a); // handed on to the waiter: still two in use
            let c = waiting.await.unwrap();
            assert_eq!((g.in_flight(), budget.used()), (2, 2));
            drop(b);
            drop(c);
            assert_eq!((g.in_flight(), budget.used()), (0, 0));
        });
    }

    /// With a permit free, no one waits; at the limit the next one does, and a freed permit lets it through.
    #[test]
    fn a_free_permit_is_taken_at_once_and_the_limit_holds() {
        rt().block_on(async {
            let g = gate(2, 8);
            let a = g.acquire(Some("x")).await;
            let b = g.acquire(Some("y")).await;
            assert_eq!(g.in_flight(), 2);
            assert!(tokio::time::timeout(Duration::from_millis(100), g.acquire(Some("z"))).await.is_err(), "a third waits");
            drop(a);
            let c = tokio::time::timeout(Duration::from_secs(2), g.acquire(Some("z"))).await.expect("the freed permit reaches the waiter");
            assert_eq!(g.in_flight(), 2);
            drop((b, c));
            assert_eq!(g.in_flight(), 0, "every permit is back");
        });
    }

    /// The best place goes first whatever the order of asking; tiles on screen go top-left first; the rest is first come first served.
    #[test]
    fn a_freed_permit_goes_to_the_best_placed_waiter() {
        rt().block_on(async {
            let g = gate(1, 8);
            let hold = g.acquire(Some("held")).await;
            let served: Arc<Mutex<Vec<&'static str>>> = Default::default();
            let mut tasks = Vec::new();
            for name in ["far1", "t", "o7", "far2", "o2", "now"] {
                let (served, g) = (served.clone(), g);
                tasks.push(tokio::spawn(async move {
                    let p = g.acquire(Some(name)).await;
                    served.lock().unwrap().push(name);
                    drop(p);
                }));
                tokio::time::sleep(Duration::from_millis(10)).await; // asking order is the listed order
            }
            drop(hold);
            for t in tasks {
                tokio::time::timeout(Duration::from_secs(5), t).await.expect("everyone is served").unwrap();
            }
            assert_eq!(*served.lock().unwrap(), vec!["now", "o2", "o7", "t", "far1", "far2"]);
        });
    }

    /// A waiter passed over the cap's number of times goes next even if worse placed.
    #[test]
    fn a_waiter_passed_over_too_often_is_served() {
        rt().block_on(async {
            let g = gate(1, 3);
            let hold = g.acquire(Some("held")).await;
            let served: Arc<Mutex<Vec<String>>> = Default::default();
            let mut tasks = Vec::new();
            let spawn_one = |name: String, served: Arc<Mutex<Vec<String>>>| {
                tokio::spawn(async move {
                    let p = g.acquire(Some(&name)).await;
                    served.lock().unwrap().push(name);
                    drop(p);
                })
            };
            tasks.push(spawn_one("far-old".into(), served.clone()));
            tokio::time::sleep(Duration::from_millis(10)).await;
            for i in 0..6 {
                tasks.push(spawn_one(format!("o{i}"), served.clone()));
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            drop(hold);
            for t in tasks {
                tokio::time::timeout(Duration::from_secs(5), t).await.expect("everyone is served").unwrap();
            }
            let order = served.lock().unwrap().clone();
            assert_eq!(order.iter().position(|n| n == "far-old"), Some(3), "three better-placed ones went ahead (the cap), then it: {order:?}");
        });
    }

    /// A waiter whose future is dropped never leaks a permit: the one handed to it (or about to be) goes to the next, or back to the pool.
    #[test]
    fn a_cancelled_waiter_never_leaks_a_permit() {
        rt().block_on(async {
            let g = gate(1, 8);
            for round in 0..200 {
                let hold = g.acquire(Some("held")).await;
                let waiter = tokio::spawn(async move {
                    let _p = g.acquire(Some("gone")).await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                });
                tokio::time::sleep(Duration::from_millis(if round % 2 == 0 { 2 } else { 0 })).await; // sometimes queued, sometimes not yet
                waiter.abort();
                drop(hold);
                let _ = waiter.await;
                let next = tokio::time::timeout(Duration::from_secs(2), g.acquire(Some("next"))).await;
                assert!(next.is_ok(), "round {round}: the permit was lost with the cancelled waiter");
                drop(next);
                assert_eq!(g.in_flight(), 0, "round {round}: a permit leaked");
            }
        });
    }

    /// A cancelled waiter at the front of the line is skipped: the permit goes to the next real one.
    #[test]
    fn a_cancelled_waiter_ahead_of_a_live_one_is_skipped() {
        rt().block_on(async {
            let g = gate(1, 8);
            let hold = g.acquire(Some("held")).await;
            let dead = tokio::spawn(async move { g.acquire(Some("now")).await });
            tokio::time::sleep(Duration::from_millis(20)).await;
            let live = tokio::spawn(async move { g.acquire(Some("far")).await });
            tokio::time::sleep(Duration::from_millis(20)).await;
            dead.abort();
            let _ = dead.await;
            drop(hold);
            let got = tokio::time::timeout(Duration::from_secs(2), live).await.expect("the live waiter is served").unwrap();
            drop(got);
            assert_eq!(g.in_flight(), 0);
        });
    }

    /// No lost wakeup: many tasks acquire and release in a tight loop at a small limit. The limit is never passed and everyone finishes; a
    /// release that slipped between a failed take and the queueing would leave a waiter asleep with a free permit, and this would hang.
    #[test]
    fn racing_acquires_and_releases_never_lose_a_wakeup_or_pass_the_limit() {
        rt().block_on(async {
            let g = gate(3, 8);
            let (peak, now) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let broke = Arc::new(AtomicBool::new(false));
            let mut tasks = Vec::new();
            for t in 0..16 {
                let (peak, now, broke) = (peak.clone(), now.clone(), broke.clone());
                tasks.push(tokio::spawn(async move {
                    for i in 0..1500 {
                        let name = if (t + i) % 3 == 0 { "now" } else if i % 2 == 0 { "o1" } else { "far" };
                        let p = g.acquire(Some(name)).await;
                        let n = now.fetch_add(1, SeqCst) + 1;
                        peak.fetch_max(n, SeqCst);
                        if n > 3 {
                            broke.store(true, SeqCst);
                        }
                        if i % 7 == 0 {
                            tokio::task::yield_now().await;
                        }
                        now.fetch_sub(1, SeqCst);
                        drop(p);
                    }
                }));
            }
            for t in tasks {
                tokio::time::timeout(Duration::from_secs(60), t).await.expect("no one is left asleep (a lost wakeup)").unwrap();
            }
            assert!(!broke.load(SeqCst) && peak.load(SeqCst) <= 3, "the limit of 3 was passed: {}", peak.load(SeqCst));
            assert_eq!(g.in_flight(), 0);
        });
    }

    /// The fast-scroll and stand-still bench (#987): arrival order (a gate whose ranking is all alike and whose cap is 0, which is what the plain
    /// semaphore did) against the ranked gate. Runs only when BENCH_OUT names a file to write the numbers to; nothing is asserted about the time.
    #[test]
    fn bench_fast_scroll_and_stand_still() {
        let Ok(out) = std::env::var("BENCH_OUT") else { return };
        static PAGE: AtomicUsize = AtomicUsize::new(0);
        fn scroll_rank(photo: Option<&str>) -> (Place, u64) {
            // "p<page>:<tile>": on screen while it is the current page
            let Some(p) = photo else { return (Place::Upkeep, u64::MAX) };
            let (page, tile) = p[1..].split_once(':').map(|(a, b)| (a.parse::<usize>().unwrap_or(0), b.parse::<u64>().unwrap_or(0))).unwrap_or((0, 0));
            if page == PAGE.load(SeqCst) { (Place::OnScreen, tile) } else { (Place::Elsewhere, u64::MAX) }
        }
        fn alike(_: Option<&str>) -> (Place, u64) {
            (Place::Upkeep, u64::MAX)
        }
        let mut report = String::new();
        for (label, rank, cap) in [("arrival order", alike as RankFn, 0u32), ("ranked", scroll_rank as RankFn, 8u32)] {
            for (scenario, pages, per_page, page_ms) in [("fast scroll", 17usize, 24usize, 100u64), ("stand still", 1, 24, 100)] {
                let g: &'static RankedGate = Box::leak(Box::new(RankedGate::new(4, rank, cap)));
                PAGE.store(0, SeqCst);
                let (firsts, useful, served) = rt().block_on(async move {
                    let t0 = Instant::now();
                    let results: Arc<Mutex<Vec<(usize, u64, bool)>>> = Default::default(); // (page, ms since the page appeared, still on screen when served)
                    let mut tasks = Vec::new();
                    for page in 0..pages {
                        PAGE.store(page, SeqCst);
                        let appeared = Instant::now();
                        for tile in 0..per_page {
                            let results = results.clone();
                            tasks.push(tokio::spawn(async move {
                                let p = g.acquire(Some(&format!("p{page}:{tile}"))).await;
                                let on_screen = PAGE.load(SeqCst) == page;
                                results.lock().unwrap().push((page, appeared.elapsed().as_millis() as u64, on_screen));
                                tokio::time::sleep(Duration::from_millis(20)).await; // a decode
                                drop(p);
                            }));
                        }
                        tokio::time::sleep(Duration::from_millis(page_ms)).await;
                    }
                    for t in tasks {
                        t.await.unwrap();
                    }
                    let r = results.lock().unwrap().clone();
                    let mut firsts: Vec<u64> = (0..pages).filter_map(|p| r.iter().filter(|x| x.0 == p && x.2).map(|x| x.1).min()).collect();
                    firsts.sort();
                    let useful = r.iter().filter(|x| x.2).count();
                    (firsts, useful, (r.len(), t0.elapsed().as_millis() as u64))
                });
                let pct = |q: f64| firsts.get(((firsts.len() as f64 * q) as usize).min(firsts.len().saturating_sub(1))).copied().unwrap_or(0);
                report.push_str(&format!(
                    "{label} / {scenario}: first on-screen tile of a page served after p50 {} ms, p90 {} ms; {} of {} tiles served were still on screen; all {} done in {} ms\n",
                    pct(0.5), pct(0.9), useful, served.0, served.0, served.1
                ));
            }
        }
        std::fs::write(out, report).unwrap();
    }

    /// The same scroll with a render fill running behind it (#987 B4): fills of 150 ms, eight always waiting, against thumbnails of 20 ms. One
    /// shared gate of four (what the single decode permit is) against the split: a decode gate of four for thumbnails and a graphics gate of two
    /// for the fills. Runs only when BENCH_OUT names a file; nothing is asserted about the time.
    #[test]
    fn bench_fills_behind_a_scroll() {
        let Ok(out) = std::env::var("BENCH_OUT") else { return };
        static PAGE: AtomicUsize = AtomicUsize::new(0);
        fn rank(photo: Option<&str>) -> (Place, u64) {
            let Some(p) = photo else { return (Place::Upkeep, u64::MAX) };
            if p.starts_with('f') {
                return (Place::ThisCollection, u64::MAX);
            }
            let (page, tile) = p[1..].split_once(':').map(|(a, b)| (a.parse::<usize>().unwrap_or(0), b.parse::<u64>().unwrap_or(0))).unwrap_or((0, 0));
            if page == PAGE.load(SeqCst) { (Place::OnScreen, tile) } else { (Place::Elsewhere, u64::MAX) }
        }
        let mut report = String::new();
        for (label, split) in [("one shared gate of 4", false), ("decode 4 + graphics 2", true)] {
            let decode: &'static RankedGate = Box::leak(Box::new(RankedGate::new(4, rank, 8)));
            let graphics: &'static RankedGate = if split { Box::leak(Box::new(RankedGate::new(2, rank, 8))) } else { decode };
            PAGE.store(0, SeqCst);
            let mut firsts = rt().block_on(async move {
                let results: Arc<Mutex<Vec<(usize, u64)>>> = Default::default(); // (page, ms after the page appeared, for an on-screen tile)
                let mut tasks = Vec::new();
                for n in 0..40 {
                    tasks.push(tokio::spawn(async move {
                        let p = graphics.acquire(Some(&format!("f{n}"))).await;
                        tokio::time::sleep(Duration::from_millis(150)).await; // a fill
                        drop(p);
                    }));
                }
                for page in 0..17usize {
                    PAGE.store(page, SeqCst);
                    let appeared = Instant::now();
                    for tile in 0..24usize {
                        let results = results.clone();
                        tasks.push(tokio::spawn(async move {
                            let p = decode.acquire(Some(&format!("p{page}:{tile}"))).await;
                            if PAGE.load(SeqCst) == page {
                                results.lock().unwrap().push((page, appeared.elapsed().as_millis() as u64));
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            drop(p);
                        }));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                for t in tasks {
                    t.await.unwrap();
                }
                let r = results.lock().unwrap().clone();
                (0..17).filter_map(|p| r.iter().filter(|x| x.0 == p).map(|x| x.1).min()).collect::<Vec<u64>>()
            });
            firsts.sort();
            let pct = |q: f64| firsts.get(((firsts.len() as f64 * q) as usize).min(firsts.len().saturating_sub(1))).copied().unwrap_or(0);
            report.push_str(&format!("{label}: {} of 17 pages got an on-screen tile in time; first on-screen tile of those served after p50 {} ms, p90 {} ms\n", firsts.len(), pct(0.5), pct(0.9)));
        }
        std::fs::write(out, report).unwrap();
    }

    /// A limit the tests control by the photo's name: "x6" may use 6 permits, anything else only the gate's own.
    fn by_suffix(photo: Option<&str>) -> usize {
        photo.and_then(|p| p.strip_prefix('x')).and_then(|n| n.parse().ok()).unwrap_or(4)
    }

    fn gate_with_limits(limit: usize, f: fn(Option<&str>) -> usize) -> &'static RankedGate {
        Box::leak(Box::new(RankedGate::new_with(limit, by_name, 8, Some(f))))
    }

    /// #983 D1: a request whose limit is higher takes permits beyond the gate's own four, while a plain request waits.
    #[test]
    fn a_request_with_a_higher_limit_takes_permits_beyond_the_base() {
        rt().block_on(async {
            let g = gate_with_limits(4, by_suffix);
            let mut held = Vec::new();
            for i in 0..6 {
                held.push(tokio::time::timeout(Duration::from_millis(500), g.acquire(Some("x6"))).await.unwrap_or_else(|_| panic!("permit {i} of 6")));
            }
            assert_eq!(g.in_flight(), 6);
            assert!(tokio::time::timeout(Duration::from_millis(100), g.acquire(Some("plain"))).await.is_err(), "a plain request waits");
            assert!(tokio::time::timeout(Duration::from_millis(100), g.acquire(Some("x6"))).await.is_err(), "and so does a seventh");
            drop(held);
            assert_eq!(g.in_flight(), 0);
        });
    }

    /// A permit freed while more than a waiter's limit are in use does not go to that waiter: the pool drains back (lowering never revokes).
    #[test]
    fn a_freed_permit_is_not_handed_to_a_waiter_whose_limit_is_passed() {
        rt().block_on(async {
            let g = gate_with_limits(4, by_suffix);
            let mut held: Vec<RankedPermit> = Vec::new();
            for _ in 0..6 {
                held.push(g.acquire(Some("x6")).await);
            }
            let plain = tokio::spawn(g.acquire(Some("plain")));
            tokio::time::sleep(Duration::from_millis(50)).await;
            held.pop(); // 5 in use
            held.pop(); // 4 in use: a plain request needs fewer than 4
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(!plain.is_finished(), "not served while 4 are in use");
            held.pop(); // 3 in use
            let got = tokio::time::timeout(Duration::from_secs(2), plain).await.expect("served once the pool is back under its limit").unwrap();
            assert_eq!(g.in_flight(), 4, "the three still held and the one it took");
            drop((got, held));
            assert_eq!(g.in_flight(), 0);
        });
    }

    static LIFT: AtomicBool = AtomicBool::new(false);
    fn lifted(_: Option<&str>) -> usize {
        if LIFT.load(SeqCst) { 4 } else { 2 }
    }

    /// Raising the limit (the machine got healthier) serves the waiters that can now be served, without waiting for a release.
    #[test]
    fn nudge_serves_the_waiters_whose_limit_has_risen() {
        rt().block_on(async {
            let g = gate_with_limits(2, lifted);
            let (a, b) = (g.acquire(Some("a")).await, g.acquire(Some("b")).await);
            let waiting = tokio::spawn(g.acquire(Some("c")));
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(!waiting.is_finished(), "at the limit it waits");
            LIFT.store(true, SeqCst);
            g.nudge();
            let c = tokio::time::timeout(Duration::from_secs(2), waiting).await.expect("served by the nudge").unwrap();
            assert_eq!(g.in_flight(), 3);
            drop((a, b, c));
            assert_eq!(g.in_flight(), 0);
        });
    }
}

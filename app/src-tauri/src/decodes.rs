//! The wanted list: which photos are worth decoding next, where the decodes are
//! kept and who makes them (docs/design/wanted-list-decodes.md).
//!
//! [`next_to_decode`] is pure: it turns where the user is and what is already
//! decoded into the photos to decode, best first. [`DecodeStore`] holds the
//! decodes within a byte budget ([`budget_bytes`]) and evicts the ones the list
//! ranks last. [`DecodePool`] ties them together: it keeps the user's
//! [`Position`] (from `attention/set`, and from every open), recomputes the list
//! whenever the position changes and whenever a decode finishes, runs the
//! entries on a few worker threads (one decode more than that for a photo an
//! open is waiting for), stops the decodes that fell off the list (each has a
//! `CancelFlag`) and hands the photo an open is waiting for to that open.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use storylight_bus::{Filter, Subscription};
use storylight_metrics::Health;
use storylight_pipeline::{CancelFlag, Cancelled, Decoded};
use tokio::sync::oneshot;

use crate::{applog, SUPERSEDED};

/// A photo's key: its canonical path (`storylight_ingest::pathkey::canon`), so
/// the same file is one entry however its path was spelled.
pub type PathKey = String;

/// The part of the app the user is in, as the UI reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Develop,
    Stack,
    Library,
    Home,
}

/// Where the user is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub screen: Screen,
    /// The Develop photo, or the drawer's focus.
    pub current: Option<PathKey>,
    /// The stack in Develop; the open stack's frames; the Library's visible frames.
    pub sequence: Vec<PathKey>,
    /// Where `current` sits in `sequence`.
    pub index: Option<usize>,
}

impl Position {
    /// The position an open of `key` makes: Develop, on `key`, in the stack the
    /// position already holds when that has it, else alone.
    fn opened(&self, key: &PathKey) -> Position {
        match self.sequence.iter().position(|k| k == key) {
            Some(i) => Position {
                screen: Screen::Develop,
                current: Some(key.clone()),
                sequence: self.sequence.clone(),
                index: Some(i),
            },
            None => Position {
                screen: Screen::Develop,
                current: Some(key.clone()),
                sequence: vec![key.clone()],
                index: Some(0),
            },
        }
    }
}

impl Position {
    /// `key` may decode while the current photo is being decoded: it is the
    /// current photo, or one of the `beside` photos after it in the stack.
    fn decodes_beside_current(&self, key: &PathKey, beside: usize) -> bool {
        if self.current.as_ref() == Some(key) {
            return true;
        }
        match (self.index, self.sequence.iter().position(|k| k == key)) {
            (Some(at), Some(of)) => of > at && of - at <= beside,
            _ => false,
        }
    }
}

/// What is worth decoding next, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodeQueue(Vec<PathKey>);

impl Deref for DecodeQueue {
    type Target = [PathKey];
    fn deref(&self) -> &[PathKey] {
        &self.0
    }
}

/// The indexes around `i` in a sequence of `len`, in the order they are wanted:
/// `+1, -1, +2, -2`, then two forward for one back (`+3, +4, -3, +5, +6, -4, ...`;
/// the user steps forward more than back). A side that has run out of photos is
/// skipped, not padded: at the end of a stack the rest is all behind.
fn around(i: usize, len: usize) -> Vec<usize> {
    let (ahead, behind) = (len.saturating_sub(i + 1), i.min(len));
    let (mut forward, mut back) = (1, 1);
    let mut out = Vec::with_capacity(ahead + behind);
    let mut step = 0usize;
    while forward <= ahead || back <= behind {
        let want_forward = if step < 4 { step % 2 == 0 } else { (step - 4) % 3 != 2 };
        step += 1;
        if want_forward && forward <= ahead {
            out.push(i + forward);
            forward += 1;
        } else if !want_forward && back <= behind {
            out.push(i - back);
            back += 1;
        }
    }
    out
}

/// Every photo the position could want, best first, with no budget applied: the
/// current one, then the ones around it in the sequence. Empty on Home and with
/// no current photo; only the current one in the Library, where the grid's
/// thumbnails are not this list's business.
fn wanted_order(pos: &Position) -> Vec<&PathKey> {
    let Some(current) = &pos.current else { return vec![] };
    match pos.screen {
        Screen::Home => return vec![],
        Screen::Library => return vec![current],
        Screen::Develop | Screen::Stack => {}
    }
    let mut order = vec![current];
    if let Some(i) = pos.index.filter(|i| *i < pos.sequence.len()) {
        let mut seen: HashSet<&PathKey> = HashSet::from([current]);
        for k in around(i, pos.sequence.len()) {
            if seen.insert(&pos.sequence[k]) {
                order.push(&pos.sequence[k]);
            }
        }
    }
    order
}

/// What is worth decoding next, best first. `decoded` says how many bytes a photo
/// already holds in the store (`None`: not decoded); `bytes_of` estimates what
/// decoding one will hold.
///
/// Walks the photos in the order of [`around`], skipping the ones already
/// decoded, and stops where the bytes of the decoded ones (they stay, so they
/// count) plus the next to decode would pass `budget_bytes`. The current photo is
/// always on the list unless it is decoded already, whatever the budget.
pub fn next_to_decode(
    pos: &Position,
    decoded: &dyn Fn(&PathKey) -> Option<usize>,
    budget_bytes: usize,
    bytes_of: &dyn Fn(&PathKey) -> usize,
) -> DecodeQueue {
    let mut queue = Vec::new();
    let mut used = 0usize;
    for (rank, key) in wanted_order(pos).into_iter().enumerate() {
        if let Some(bytes) = decoded(key) {
            used = used.saturating_add(bytes);
            continue;
        }
        let cost = bytes_of(key);
        if rank > 0 && used.saturating_add(cost) > budget_bytes {
            break;
        }
        used = used.saturating_add(cost);
        queue.push(key.clone());
    }
    DecodeQueue(queue)
}

/// What the store may hold: 40% of the memory that would be free if the store
/// were empty, i.e. of what is available now plus what the store holds itself.
/// The store's own decodes are part of the used memory, so plain `available`
/// would fall as it filled and take the newest decodes with it.
pub fn budget_bytes(available: usize, cache_bytes_now: usize) -> usize {
    ((available as u128 + cache_bytes_now as u128) * 2 / 5) as usize
}

/// The decodes held in memory, keyed by photo, within a byte budget. Nothing
/// evicts by itself: an insert never does, and there is no timer. The store
/// shrinks when the list is recomputed ([`DecodeStore::recompute`]), so it
/// shrinks when the user moves, not while they look.
#[derive(Default)]
pub struct DecodeStore {
    entries: HashMap<PathKey, Decoded>,
}

impl DecodeStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep `decoded` for `key`, in place of any earlier one.
    pub fn insert(&mut self, key: PathKey, decoded: Decoded) {
        self.entries.insert(key, decoded);
    }

    /// The decode for `key` (a clone shares it).
    pub fn get(&self, key: &PathKey) -> Option<Decoded> {
        self.entries.get(key).cloned()
    }

    /// Bytes the decode for `key` holds, if there is one.
    pub fn bytes_of(&self, key: &PathKey) -> Option<usize> {
        self.entries.get(key).map(Decoded::bytes)
    }

    /// Bytes held in all.
    pub fn bytes(&self) -> usize {
        self.entries.values().map(Decoded::bytes).sum()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Evict until the store fits `budget_bytes`, the entries the list ranks last
    /// first: the photos that are not on the list at all (moved, removed, or the
    /// sequence is another), then the farthest in [`next_to_decode`]'s order from
    /// the current one, which is the list's own recency, not the oldest. The
    /// current photo is never evicted. Returns the keys evicted.
    pub fn recompute(&mut self, pos: &Position, budget_bytes: usize) -> Vec<PathKey> {
        let order = wanted_order(pos);
        let rank: HashMap<&PathKey, usize> = order.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        let mut keys: Vec<PathKey> = self.entries.keys().cloned().collect();
        keys.sort_by(|a, b| {
            let (ra, rb) = (rank.get(a).copied().unwrap_or(usize::MAX), rank.get(b).copied().unwrap_or(usize::MAX));
            rb.cmp(&ra).then_with(|| a.cmp(b))
        });
        let mut held = self.bytes();
        let mut evicted = Vec::new();
        for key in keys {
            if held <= budget_bytes {
                break;
            }
            if pos.current.as_ref() == Some(&key) {
                continue;
            }
            held -= self.entries.remove(&key).map_or(0, |d| d.bytes());
            evicted.push(key);
        }
        evicted
    }
}

/// The memory budget for the screen the user is on: [`budget_bytes`] while they
/// step through photos (Develop, an open stack), nothing in the Library and on
/// Home, where only the current photo stays (the store never evicts it).
fn budget_for(screen: Screen, available: usize, held: usize) -> usize {
    match screen {
        Screen::Develop | Screen::Stack => budget_bytes(available, held),
        Screen::Library | Screen::Home => 0,
    }
}

/// How many photos after the current one decode beside it while it is being
/// decoded (#575). Alone, the open takes 467 to 618 ms cold and the first arrow
/// waits 500 to 600 ms for its neighbour, which starts after the open; with the
/// next photo beside it the open takes 743 to 798 ms, the first arrow 0 and the
/// second 180 to 300 ms (SSD, 5 runs each). More would slow the open further.
const NEXT_BESIDE_THE_CURRENT: usize = 1;

/// What decoding one photo is taken to hold until a decode has been measured: a
/// 45 MP raw's Bayer plane is ~93 MB, a 45 MP JPEG's pixels 180 MB.
const GUESS_BYTES: usize = 100 << 20;

/// What to plan with when the health monitor has not sampled memory yet.
const UNSAMPLED_AVAILABLE: usize = 1 << 30;

/// A photo a decoder takes: a raw or an image by its extension. A video in a
/// stack is not one.
fn is_photo(key: &PathKey) -> bool {
    storylight_ingest::is_media_path(std::path::Path::new(key))
}

/// A raw decoded with the camera's matrix only because the profile index was not
/// ready: not one to keep, the next decode may use another profile.
fn is_provisional(d: &Decoded) -> bool {
    matches!(d, Decoded::Raw(raw) if raw.is_provisional())
}

/// What a worker is asked to decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeJob {
    pub key: PathKey,
    /// The colour profile to decode a raw with; `None` is the default. A decode
    /// with a profile (a profile switch) is not kept: the store holds default
    /// decodes only.
    pub profile: Option<String>,
    /// How the file is read (`Viewport::decode_raw`'s `mapped`): true for the
    /// photo that is the position's current one as its worker starts it, false
    /// for every other entry. Fixed when the worker starts the entry.
    pub mapped: bool,
    /// The entry is more than one photo from the current one, so the user is not
    /// waiting for it yet: its worker runs one below normal priority.
    pub below_normal: bool,
}

/// What an open gets back: the decode, and whether it was already held or being
/// made when the open asked.
pub struct Opened {
    pub decoded: Decoded,
    pub hit: bool,
}

type DecodeFn = dyn Fn(&DecodeJob, &CancelFlag) -> anyhow::Result<Decoded> + Send + Sync;

/// An open waiting for a job's decode.
struct Waiter {
    reply: oneshot::Sender<Result<Opened, String>>,
    hit: bool,
}

/// One decode: queued (`running` false) or on a worker.
struct Job {
    id: u64,
    key: PathKey,
    profile: Option<String>,
    flag: CancelFlag,
    running: bool,
    /// A worker began it while it was not the current photo: decoded ahead of the
    /// open that may now be waiting for it.
    ahead: bool,
    /// The open waiting for it. A job somebody waits for is never stopped.
    waiters: Vec<Waiter>,
}

struct State {
    pos: Position,
    store: DecodeStore,
    /// Running jobs first, then the queued ones in the order they are taken.
    jobs: Vec<Job>,
    next_id: u64,
    /// The newest open's generation; an older one is already overtaken.
    open_gen: u64,
    /// Photos whose decode failed: not queued again until the user opens them or
    /// they leave the stack.
    failed: HashSet<PathKey>,
    /// Photos decoded without being kept (provisional, evicted at once, or made
    /// for an open with a profile): not queued again until the user moves.
    unkept: HashSet<PathKey>,
    /// What the last decode held, the estimate for the next.
    last_bytes: Option<usize>,
    /// Worker threads inside a decode, a cancelled one that has not stopped yet
    /// included (one on rawler's mapped read runs to the end of its decompress).
    /// At most the pool's count, plus one for a job an open waits for.
    running: usize,
    shutdown: bool,
    /// How many photos after the current one in the stack may decode beside it
    /// while it is pending (`DecodePool::set_beside`; 0 is alone).
    beside: usize,
    /// In an open stack the photos decode side by side, up to the pool's count, nearest first (#820): nobody is waiting for the focused
    /// photo as an open waits for its own (#575), so nothing holds the neighbours back. On by default; off, a stack is held to the rule an
    /// open in Develop has (`DecodePool::set_stack_parallel`, for the measurement and the tests).
    stack_parallel: bool,
}

impl State {
    fn new() -> State {
        State {
            pos: Position { screen: Screen::Home, current: None, sequence: Vec::new(), index: None },
            store: DecodeStore::new(),
            jobs: Vec::new(),
            next_id: 0,
            open_gen: 0,
            failed: HashSet::new(),
            unkept: HashSet::new(),
            last_bytes: None,
            running: 0,
            shutdown: false,
            beside: 0,
            stack_parallel: true,
        }
    }

    fn new_job(&mut self, key: PathKey, profile: Option<String>, waiters: Vec<Waiter>) -> Job {
        self.next_id += 1;
        Job { id: self.next_id, key, profile, flag: CancelFlag::default(), running: false, ahead: false, waiters }
    }

    /// The position changed: what was settled for the old one is open again.
    fn moved(&mut self) {
        self.unkept.clear();
        let order: HashSet<&PathKey> = wanted_order(&self.pos).into_iter().collect();
        self.failed.retain(|k| order.contains(k));
    }

    /// The list again, for the position and the store as they are now: the store
    /// shrinks to the budget, every job that fell off the list is stopped (a queued
    /// one is dropped, a running one gets its flag set and is forgotten, so it
    /// publishes nothing), and the entries that are new are queued. Returns the
    /// budget and the number of entries on the list.
    fn recompute(&mut self, available: usize) -> (usize, usize) {
        let budget = budget_for(self.pos.screen, available, self.store.bytes());
        let evicted = self.store.recompute(&self.pos, budget);
        self.unkept.extend(evicted);
        let estimate = self.last_bytes.unwrap_or(GUESS_BYTES);
        let queue = {
            let (store, failed, unkept, jobs) = (&self.store, &self.failed, &self.unkept, &self.jobs);
            // An open waiting for a decode with a profile is the photo's decode:
            // nothing keeps it, and the next open of the photo asks for the profile
            // again, so a default decode beside it would be wasted.
            let profiled = |k: &PathKey| jobs.iter().any(|j| j.key == *k && j.profile.is_some() && !j.waiters.is_empty());
            let settled = |k: &PathKey| {
                store.bytes_of(k).or_else(|| {
                    (failed.contains(k) || unkept.contains(k) || profiled(k) || !is_photo(k)).then_some(0)
                })
            };
            next_to_decode(&self.pos, &settled, budget, &|_| estimate)
        };
        // The current photo heads the list whatever the budget, so its default
        // decode is not dropped here, except when an open with a profile is
        // waiting for its own decode of the photo (`profiled` above); a job an
        // open is waiting for is never dropped.
        let mut kept = Vec::with_capacity(self.jobs.len());
        for job in std::mem::take(&mut self.jobs) {
            let wanted = !job.waiters.is_empty() || (job.profile.is_none() && queue.contains(&job.key));
            if wanted {
                kept.push(job);
            } else if job.running {
                job.flag.set();
            }
        }
        self.jobs = kept;
        for key in queue.iter() {
            if !self.jobs.iter().any(|j| j.profile.is_none() && j.key == *key) {
                let job = self.new_job(key.clone(), None, Vec::new());
                self.jobs.push(job);
            }
        }
        // The user waits for a current photo that has not started (#575): nothing
        // else decodes beside it, as a neighbour's decode slowed it from 467 to
        // 761 ms. The neighbours already running are stopped and queued again;
        // `take` starts them once the current photo is made. A current photo that
        // is already running (the user stepped onto a neighbour) does not stop
        // them: they go on, and with them the next arrows stay instant.
        if self.current_pending() && !self.current_running() {
            let mut stopped = Vec::new();
            let (pos, beside) = (&self.pos, self.beside);
            self.jobs.retain(|j| {
                let stop = j.running && j.waiters.is_empty() && !pos.decodes_beside_current(&j.key, beside);
                if stop {
                    j.flag.set();
                    stopped.push(j.key.clone());
                }
                !stop
            });
            for key in stopped {
                let job = self.new_job(key, None, Vec::new());
                self.jobs.push(job);
            }
        }
        let rank: HashMap<&PathKey, usize> = queue.iter().enumerate().map(|(i, k)| (k, i)).collect();
        self.jobs.sort_by_key(|j| {
            if j.running {
                (0, 0)
            } else if !j.waiters.is_empty() {
                (1, 0)
            } else {
                (2, rank.get(&j.key).copied().unwrap_or(usize::MAX))
            }
        });
        (budget, queue.len())
    }

    /// The current photo has a decode, queued or running: the user is waiting for
    /// it, and nothing else is decoded until it is made or has failed.
    fn current_pending(&self) -> bool {
        !self.stack_is_parallel() && self.pos.current.as_ref().is_some_and(|c| self.jobs.iter().any(|j| j.key == *c))
    }

    /// The open stack decodes its photos side by side (#820): the user is looking at a stack, not waiting for one photo to open.
    fn stack_is_parallel(&self) -> bool {
        self.stack_parallel && self.pos.screen == Screen::Stack
    }

    /// A worker is decoding the current photo.
    fn current_running(&self) -> bool {
        self.pos.current.as_ref().is_some_and(|c| self.jobs.iter().any(|j| j.running && j.key == *c))
    }

    /// A newer open overtakes the older ones: they stop waiting.
    fn release_waiters(&mut self) {
        for job in &mut self.jobs {
            for w in job.waiters.drain(..) {
                let _ = w.reply.send(Err(SUPERSEDED.to_string()));
            }
        }
    }

    /// The next queued job for a worker, marked running, with how it is to be
    /// decoded; with `only_waited`, the next one an open is waiting for. While the
    /// current photo is pending only its own job is taken ([`Self::current_pending`]).
    fn take(&mut self, only_waited: bool) -> Option<(DecodeJob, CancelFlag, u64)> {
        let pending = self.current_pending();
        let i = self.jobs.iter().position(|j| {
            !j.running
                && (!only_waited || !j.waiters.is_empty())
                && (!pending || self.pos.decodes_beside_current(&j.key, self.beside))
        })?;
        let (key, profile) = (self.jobs[i].key.clone(), self.jobs[i].profile.clone());
        let is_current = self.pos.current.as_ref() == Some(&key);
        let mapped = is_current;
        // More than one photo from the current one in the stack.
        let near = match (self.pos.index, self.pos.sequence.iter().position(|k| *k == key)) {
            (Some(at), Some(of)) => at.abs_diff(of) <= 1,
            _ => false,
        };
        // In an open stack every photo but the focused one is ahead work, so it runs below normal priority and the focused one is not slowed
        // by its neighbours more than the processor makes it (#820).
        let below_normal = !is_current && (!near || self.stack_is_parallel());
        let job = &mut self.jobs[i];
        job.running = true;
        job.ahead = !is_current;
        let taken = (DecodeJob { key, profile, mapped, below_normal }, job.flag.clone(), job.id);
        self.running += 1;
        Some(taken)
    }

    /// A job's decode ended and was not cancelled meanwhile: keep it, remember a
    /// failure, and tell the opens waiting for it.
    fn settle(&mut self, done: Job, outcome: std::thread::Result<anyhow::Result<Decoded>>) {
        let result: Result<Decoded, String> = match outcome {
            Ok(Ok(d)) => Ok(d),
            // Cancelled without anyone cancelling it: nothing to keep or blame.
            Ok(Err(e)) if e.downcast_ref::<Cancelled>().is_some() => Err(SUPERSEDED.to_string()),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(_) => Err("the decoder crashed on this file".to_string()),
        };
        match &result {
            Ok(d) => {
                self.last_bytes = Some(d.bytes());
                // The store holds default-profile decodes only: a decode with a
                // profile is made for the open that asked and not kept, and the
                // list does not make the default one after it.
                if done.profile.is_none() && !is_provisional(d) {
                    self.store.insert(done.key.clone(), d.clone());
                } else {
                    self.unkept.insert(done.key.clone());
                }
            }
            Err(e) if e == SUPERSEDED => {}
            Err(e) => {
                applog::warn("open", &format!("decode of {} failed: {e}", applog::base(&done.key)));
                if done.profile.is_none() {
                    self.failed.insert(done.key.clone());
                } else {
                    self.unkept.insert(done.key.clone());
                }
            }
        }
        for w in done.waiters {
            let _ = w.reply.send(result.clone().map(|decoded| Opened { decoded, hit: w.hit }));
        }
    }

    /// One line for the log, written after every recompute (a move, an open, a
    /// finished decode): what the list holds against the memory budget.
    fn describe(&self, budget: usize, available: usize, wanted: usize) -> String {
        const MB: usize = 1 << 20;
        format!(
            "wanted list: {wanted} to decode, {} decoding, {} MB held; budget {} MB of {} MB available",
            self.jobs.iter().filter(|j| j.running).count(),
            self.store.bytes() / MB,
            budget / MB,
            available / MB
        )
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    decode: Box<DecodeFn>,
    workers: Box<dyn Fn() -> usize + Send + Sync>,
    available_memory: Box<dyn Fn() -> usize + Send + Sync>,
}

impl Shared {
    /// The state, whoever panicked while holding it. Never held across a decode
    /// or an await.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A worker thread: take the first queued job when the pool allows another
    /// decode, decode it, publish it, and look again. With the decodes at the
    /// cap, a job an open is waiting for is still taken, as the one decode over
    /// the cap: a cancelled decode counts against the cap until it returns, and
    /// the open must not wait for it.
    fn work(&self) {
        loop {
            // Read afresh each time a worker looks for work, so a busy processor
            // lets the extra workers rest when they go idle.
            let allowed = (self.workers)();
            let taken = {
                let mut st = self.lock();
                if st.shutdown {
                    return;
                }
                let taken = match st.running.cmp(&allowed) {
                    Ordering::Less => st.take(false),
                    Ordering::Equal => st.take(true),
                    Ordering::Greater => None,
                };
                if taken.is_none() {
                    drop(self.wake.wait(st).unwrap_or_else(|e| e.into_inner()));
                }
                taken
            };
            let Some((job, flag, id)) = taken else { continue };
            if job.below_normal {
                storylight_pipeline::lower_current_thread_priority();
            } else {
                storylight_pipeline::restore_current_thread_priority();
            }
            let decoding = storylight_flight::span("decode.job", "decode"); // the flight recorder (#763)
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.decode)(&job, &flag)));
            drop(decoding);
            self.finish(&job, id, outcome);
        }
    }

    /// A decode ended: publish it if its job is still wanted, then the list again
    /// (the store may have grown, the queue shrunk).
    fn finish(&self, job: &DecodeJob, id: u64, outcome: std::thread::Result<anyhow::Result<Decoded>>) {
        let available = (self.available_memory)();
        let mut st = self.lock();
        st.running -= 1;
        let cancelled = match st.jobs.iter().position(|j| j.id == id) {
            Some(i) => {
                let done = st.jobs.remove(i);
                st.settle(done, outcome);
                false
            }
            // Stopped while it ran: the work is dropped, nothing is published.
            None => true,
        };
        let (budget, wanted) = st.recompute(available);
        let line = st.describe(budget, available, wanted);
        drop(st);
        if cancelled {
            applog::proc(&format!("decode {} cancelled", applog::base(&job.key)));
        }
        applog::proc(&line);
        self.wake.notify_all();
    }
}

/// Wakes the workers to stop when the last [`DecodePool`] handle is dropped.
struct Handle {
    shared: Arc<Shared>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.wake.notify_all();
    }
}

/// The wanted list at work: the user's position, the store of decodes, and the
/// worker threads that fill it. Cloning shares the pool.
///
/// Position changes ([`DecodePool::set_position`], [`DecodePool::open`]) and
/// finished decodes each recompute the list. Entries that fell off it are
/// cancelled, new ones queued, and up to [`DecodePool::workers`] threads decode
/// them in list order, the current photo first with at most the next one beside
/// it: while it is being decoded nothing else is, and the neighbours already
/// running are stopped and queued again, starting once it is made (#575). A
/// cancelled decode stays on its
/// thread, and counts against that number, until it returns, and one on rawler's
/// mapped read runs to the end of its decompress. A job an open is waiting for
/// therefore does not wait for a free place: it starts at once as one decode
/// over the number, and nothing else does, so at most one more than the number
/// run at once. While that place is held (by the abandoned decode of an earlier
/// open, say) the newest open waits for a decode to end.
#[derive(Clone)]
pub struct DecodePool(Arc<Handle>);

impl DecodePool {
    /// The most decoders the list runs at once, however many cores there are (one
    /// more may run for a job an open is waiting for).
    pub const MOST_WORKERS: usize = 3;

    /// How many decoders to run: `cores / 4 x processor_score / 4`, rounded, at
    /// least 1 and at most [`Self::MOST_WORKERS`]. `processor_score` is the health
    /// monitor's 0 to 4 reading of how free the processor is (4 is idle). On a
    /// 12-thread machine that is 3 at an idle processor, 2 at a busy one (2.0)
    /// and 1 at a saturated one.
    pub fn workers(cores: usize, processor_score: f32) -> usize {
        let free = (cores as f32 / 4.0) * (processor_score.clamp(0.0, 4.0) / 4.0);
        (free.round() as usize).clamp(1, Self::MOST_WORKERS)
    }

    /// Start the workers. `decode` makes one decode (it should look at its
    /// `CancelFlag` and return `Err(Cancelled)` when it is set); `workers` says
    /// how many may run at once (one more may, for a job an open is waiting for)
    /// and is asked whenever a worker looks for work;
    /// `available_memory` is the memory the budget is planned from, asked
    /// whenever the list is recomputed.
    pub fn start(
        decode: impl Fn(&DecodeJob, &CancelFlag) -> anyhow::Result<Decoded> + Send + Sync + 'static,
        workers: impl Fn() -> usize + Send + Sync + 'static,
        available_memory: impl Fn() -> usize + Send + Sync + 'static,
    ) -> DecodePool {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new()),
            wake: Condvar::new(),
            decode: Box::new(decode),
            workers: Box::new(workers),
            available_memory: Box::new(available_memory),
        });
        shared.lock().beside = NEXT_BESIDE_THE_CURRENT;
        // One thread more than the most decodes the cap allows: the one for a job
        // an open is waiting for, when every other is held by a decode.
        for n in 0..=Self::MOST_WORKERS {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("sl-decode-{n}"))
                .spawn(move || shared.work())
                .expect("spawn a decode worker");
        }
        DecodePool(Arc::new(Handle { shared }))
    }

    /// Bytes the held decodes hold now (the previews of Winnow share the budget with them).
    pub fn held_bytes(&self) -> usize {
        self.0.shared.lock().store.bytes()
    }

    /// How many photos after the current one may decode beside it while it is
    /// being decoded ([`NEXT_BESIDE_THE_CURRENT`] as the pool starts; 0 is alone).
    /// For the measurement of #575 and the tests.
    pub fn set_beside(&self, beside: usize) {
        self.0.shared.lock().beside = beside;
    }

    /// Whether an open stack decodes its photos side by side (#820; on as the pool starts). For the measurement and the tests.
    pub fn set_stack_parallel(&self, on: bool) {
        let shared = &self.0.shared;
        shared.lock().stack_parallel = on;
        shared.wake.notify_all();
    }

    /// How many decodes the store holds (a measurement reads it).
    pub fn held_count(&self) -> usize {
        self.0.shared.lock().store.entries.len()
    }

    /// The user moved (`attention/set`): the list again for the new position.
    pub fn set_position(&self, pos: Position) {
        let shared = &self.0.shared;
        let available = (shared.available_memory)();
        let mut st = shared.lock();
        if st.pos == pos {
            return;
        }
        st.pos = pos;
        st.moved();
        let (budget, wanted) = st.recompute(available);
        let line = st.describe(budget, available, wanted);
        drop(st);
        applog::proc(&line);
        shared.wake.notify_all();
    }

    /// Open `key` (with `profile`, a profile switch, or `None` for the default; Adobe Standard by name is the default,
    /// [`request_profile`]):
    /// the position becomes Develop on this photo, in the stack it already holds
    /// when that has it (an open where the user already is does not move them);
    /// the list is recomputed; and the returned receiver gets the photo's decode,
    /// at once when the store has it. An open overtaken by a newer one (`gen` is
    /// the open's generation, only ever rising) gets `SUPERSEDED` instead.
    pub fn open(&self, key: &PathKey, profile: Option<String>, gen: u64) -> oneshot::Receiver<Result<Opened, String>> {
        let profile = request_profile(profile);
        let (reply, rx) = oneshot::channel();
        let shared = &self.0.shared;
        let available = (shared.available_memory)();
        let mut st = shared.lock();
        // Opens reach here in the order they were asked for, or an older one is
        // late (it waited for a blocking-pool thread): it is already overtaken.
        if gen < st.open_gen {
            let _ = reply.send(Err(SUPERSEDED.to_string()));
            return rx;
        }
        st.open_gen = gen;
        st.release_waiters(); // the older opens stop waiting
        let opened = st.pos.opened(key);
        if st.pos != opened {
            st.pos = opened;
            st.moved();
        }
        st.failed.remove(key);
        let held = if profile.is_none() { st.store.get(key) } else { None };
        match held {
            Some(decoded) => {
                let _ = reply.send(Ok(Opened { decoded, hit: true }));
            }
            None => {
                match st.jobs.iter_mut().find(|j| j.key == *key && j.profile == profile) {
                    Some(job) => {
                        let hit = job.running && job.ahead && job.profile.is_none();
                        job.waiters.push(Waiter { reply, hit });
                    }
                    None => {
                        let job = st.new_job(key.clone(), profile, vec![Waiter { reply, hit: false }]);
                        st.jobs.push(job);
                    }
                }
            }
        }
        let (budget, wanted) = st.recompute(available);
        let line = st.describe(budget, available, wanted);
        drop(st);
        applog::proc(&line);
        shared.wake.notify_all();
        rx
    }

    /// The keys the store holds, sorted.
    #[cfg(test)]
    fn stored(&self) -> Vec<PathKey> {
        let st = self.0.shared.lock();
        let mut keys: Vec<PathKey> = st.store.entries.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// The decode the store holds for `key`.
    #[cfg(test)]
    fn held(&self, key: &PathKey) -> Option<Decoded> {
        self.0.shared.lock().store.get(key)
    }
}

/// The topic the UI reports its position on (`ui/library.js` `publishAttention`).
pub const ATTENTION: &str = "attention/set";

/// The position an `attention/set` payload names: `{ screen, current, sequence,
/// index }` with the paths as the UI spells them. `None` for a payload that names
/// no screen this module knows or whose sequence is not all paths.
pub fn position_from(payload: &serde_json::Value) -> Option<Position> {
    let screen = match payload.get("screen")?.as_str()? {
        "develop" => Screen::Develop,
        "stack" => Screen::Stack,
        "library" => Screen::Library,
        "home" => Screen::Home,
        _ => return None,
    };
    let key = |v: &serde_json::Value| v.as_str().map(storylight_ingest::pathkey::canon);
    let current = payload.get("current").and_then(key);
    let sequence: Vec<PathKey> = match payload.get("sequence").and_then(|s| s.as_array()) {
        Some(paths) => paths.iter().map(key).collect::<Option<_>>()?,
        None => Vec::new(),
    };
    // `index` is where `current` sits in `sequence`; when the two disagree the
    // photo is right, as it is the one the user is on.
    let named = payload.get("index").and_then(|i| i.as_u64()).map(|i| i as usize);
    let index = match &current {
        Some(c) if named.map_or(true, |i| sequence.get(i) != Some(c)) => sequence.iter().position(|k| k == c),
        _ => named,
    };
    Some(Position { screen, current, sequence, index })
}

/// Follow the UI's position: every `attention/set` is a [`DecodePool::set_position`].
/// Keep the returned subscription alive for as long as it should.
pub fn follow_attention(pool: &DecodePool) -> Subscription {
    let pool = pool.clone();
    storylight_bus::bus().subscribe(Filter::exact(ATTENTION), move |m| {
        if let Some(pos) = position_from(&m.payload) {
            pool.set_position(pos);
        }
    })
}

static SUBSCRIPTIONS: Mutex<Vec<Subscription>> = Mutex::new(Vec::new());

/// The app's pool: workers as many as the processor can spare, a budget from the
/// memory the health monitor last saw, following `attention/set` for the life of
/// the process.
pub fn init(decode: impl Fn(&DecodeJob, &CancelFlag) -> anyhow::Result<Decoded> + Send + Sync + 'static) -> DecodePool {
    let pool = DecodePool::start(decode, workers_now, available_memory_now);
    SUBSCRIPTIONS.lock().unwrap_or_else(|e| e.into_inner()).push(follow_attention(&pool));
    pool
}

/// How many decoders to run now: the processor's last health score, with the
/// cores.
fn workers_now() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let score = crate::health::latest().and_then(|h| h.processor.score.points()).unwrap_or(4.0);
    DecodePool::workers(cores, score)
}

/// The memory the budget is planned from: what the health monitor last saw
/// available.
pub fn available_memory_now() -> usize {
    available_from(crate::health::latest().as_ref())
}

/// The bytes `health` says are available, or [`UNSAMPLED_AVAILABLE`] when there
/// is no sample yet or the monitor could not read memory.
fn available_from(health: Option<&Health>) -> usize {
    health.filter(|h| h.memory.score.points().is_some()).map_or(UNSAMPLED_AVAILABLE, |h| h.available_memory as usize)
}

/// The profile an open decodes with, as the store keys it: `None` for the default. The default profile asked for by name
/// (a stored edit that says "Adobe Standard", or the picker choosing it) decodes exactly what no name does, so it is the
/// default: it finds the photo in the decode-ahead store instead of decoding again, and does not wait for the profile
/// index (#346). Any other profile is its own decode, which nothing keeps.
fn request_profile(profile: Option<String>) -> Option<String> {
    profile.filter(|p| p != storylight_pipeline::color::DEFAULT_PROFILE)
}

#[cfg(test)]
mod request_profile_tests {
    use super::request_profile;

    #[test]
    fn the_default_profile_by_name_is_the_default_and_the_others_stay() {
        assert_eq!(request_profile(None), None);
        assert_eq!(request_profile(Some("Adobe Standard".into())), None, "the store has it");
        assert_eq!(request_profile(Some("Camera Standard".into())), Some("Camera Standard".into()));
        assert_eq!(request_profile(Some("Camera neutral".into())), Some("Camera neutral".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use storylight_pipeline::{DecodedImage, Samples};

    fn keys(n: usize) -> Vec<PathKey> {
        (0..n).map(|i| format!("p{i:02}")).collect()
    }

    fn at(screen: Screen, n: usize, index: usize) -> Position {
        let sequence = keys(n);
        Position { screen, current: Some(sequence[index].clone()), sequence, index: Some(index) }
    }

    /// The numbers in a queue's keys, `p08` as 8.
    fn numbers(queue: &[PathKey]) -> Vec<usize> {
        queue.iter().map(|k| k[1..].parse().unwrap()).collect()
    }

    const NOTHING_DECODED: &dyn Fn(&PathKey) -> Option<usize> = &|_| None;
    const EACH_100: &dyn Fn(&PathKey) -> usize = &|_| 100;

    /// Plan test 1. A stack of 20 at index 8: the first ten are [8, 9, 7, 10, 6, 11,
    /// 12, 5, 13, 14], i.e. after six beyond the current one the set is {-2..+4}
    /// and after nine it is {-3..+6}, JW's two examples. The budget stops the list
    /// (room for three entries: [8, 9, 7]), the current one stays on it even with
    /// no room at all, a side that runs out is skipped and not padded, and a stack
    /// is ordered the same way as a stack.
    #[test]
    fn next_to_decode_orders_current_then_two_forward_for_one_back_and_stops_at_the_budget() {
        for screen in [Screen::Develop, Screen::Stack] {
            let pos = at(screen, 20, 8);
            let all = next_to_decode(&pos, NOTHING_DECODED, usize::MAX, EACH_100);
            assert_eq!(numbers(&all)[..10], [8, 9, 7, 10, 6, 11, 12, 5, 13, 14], "{screen:?}");
            assert_eq!(all.len(), 20, "{screen:?}: with room for all, every photo once");
            let six_beyond: HashSet<usize> = numbers(&all)[1..7].iter().copied().collect();
            assert_eq!(six_beyond, (6..=12).filter(|n| *n != 8).collect::<HashSet<usize>>(), "{screen:?}: {{-2..+4}}");

            let three = next_to_decode(&pos, NOTHING_DECODED, 300, EACH_100);
            assert_eq!(numbers(&three), [8, 9, 7], "{screen:?}: room for three");
            let none = next_to_decode(&pos, NOTHING_DECODED, 0, EACH_100);
            assert_eq!(numbers(&none), [8], "{screen:?}: the current photo is wanted whatever the budget");
        }

        let front = next_to_decode(&at(Screen::Develop, 20, 1), NOTHING_DECODED, usize::MAX, EACH_100);
        assert_eq!(numbers(&front)[..7], [1, 2, 0, 3, 4, 5, 6], "no -2: skipped, not padded");
        let end = next_to_decode(&at(Screen::Develop, 20, 18), NOTHING_DECODED, usize::MAX, EACH_100);
        assert_eq!(numbers(&end)[..6], [18, 19, 17, 16, 15, 14], "no +2: the rest is behind");
        let first = next_to_decode(&at(Screen::Develop, 20, 0), NOTHING_DECODED, 500, EACH_100);
        assert_eq!(numbers(&first), [0, 1, 2, 3, 4], "nothing behind the first photo");

        let mut strayed = at(Screen::Develop, 20, 8);
        strayed.index = Some(40);
        assert_eq!(numbers(&next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100)), [8], "an index off the end");
        strayed.index = None;
        assert_eq!(numbers(&next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100)), [8], "no index");
        strayed.current = None;
        assert!(next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "no current photo");
    }

    /// Plan test 2. What is already decoded is left off the list but counts
    /// against the budget with the bytes it holds, so it takes room from the
    /// photos behind it.
    #[test]
    fn next_to_decode_skips_what_is_already_decoded_and_counts_it_against_the_budget() {
        let pos = at(Screen::Develop, 20, 8);
        let held = |k: &PathKey| match k.as_str() {
            "p09" => Some(100),
            "p07" => Some(250),
            _ => None,
        };
        // 8 costs 100, 9 holds 100, 7 holds 250 (450 so far), 10 makes 550, 6 makes 650.
        let q = next_to_decode(&pos, &held, 650, EACH_100);
        assert_eq!(numbers(&q), [8, 10, 6], "9 and 7 are left off the list and take 350 of the 650");
        let q = next_to_decode(&pos, &held, 649, EACH_100);
        assert_eq!(numbers(&q), [8, 10], "one byte less and 6 does not fit");

        let current_held = |k: &PathKey| (k == "p08").then_some(100);
        let q = next_to_decode(&pos, &current_held, 300, EACH_100);
        assert_eq!(numbers(&q), [9, 7], "the current photo is decoded: it is not listed but it holds 100 of the 300");
        let q = next_to_decode(&pos, &|_: &PathKey| Some(100), usize::MAX, EACH_100);
        assert!(q.is_empty(), "everything decoded: nothing to decode");
    }

    /// Plan test 3. In the Library with no stack open the list is the current
    /// photo and nothing beyond it, however many frames are visible; on Home it is
    /// empty even with a current photo; with no current photo there is nothing.
    #[test]
    fn next_to_decode_is_empty_beyond_current_in_the_library_grid_and_empty_on_home() {
        let library = at(Screen::Library, 20, 8);
        assert_eq!(numbers(&next_to_decode(&library, NOTHING_DECODED, usize::MAX, EACH_100)), [8]);
        let mut grid = library.clone();
        grid.current = None;
        assert!(next_to_decode(&grid, NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "the grid with no focus");
        assert!(next_to_decode(&at(Screen::Home, 20, 8), NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "Home");
    }

    fn image(bytes: usize) -> Decoded {
        Decoded::Image(Arc::new(DecodedImage {
            samples: Samples::Rgba8(vec![0; bytes]),
            w: 1,
            h: 1,
            full_w: 1,
            full_h: 1,
            orientation: 1,
            decode_ms: 0.0,
        }))
    }

    fn store_of(entries: &[&str]) -> DecodeStore {
        let mut s = DecodeStore::new();
        for k in entries {
            s.insert(k.to_string(), image(100));
        }
        s
    }

    fn held(s: &DecodeStore, from: &[PathKey]) -> Vec<usize> {
        numbers(&from.iter().filter(|k| s.get(k).is_some()).cloned().collect::<Vec<_>>())
    }

    /// Plan test 5. An insert never evicts. A recompute evicts the entries the list
    /// ranks last first, down to the budget: the ones off the list, then the
    /// farthest from the current photo (at equal distance the one behind it, as the
    /// list wants the one ahead sooner), and never the current photo, whatever the
    /// budget.
    #[test]
    fn the_store_evicts_farthest_from_current_first_and_never_the_current() {
        let pos = at(Screen::Develop, 20, 8);
        let mut s = store_of(&["p08", "p09", "p07", "p10", "p06", "p11", "p12", "gone"]);
        assert_eq!(s.len(), 8, "inserting evicts nothing");
        assert_eq!(s.bytes(), 800);
        s.insert("p08".into(), image(100));
        assert_eq!(s.bytes(), 800, "an insert replaces the earlier decode of that photo");

        let evicted = s.recompute(&pos, 700);
        assert_eq!(evicted, ["gone"], "a photo that is not on the list goes first");
        let evicted = s.recompute(&pos, 400);
        assert_eq!(evicted, ["p12", "p11", "p06"], "then the farthest, one at a time, until it fits");
        assert_eq!(held(&s, &pos.sequence), [7, 8, 9, 10]);
        assert!(s.recompute(&pos, 400).is_empty(), "already within the budget: nothing to do");

        let mut s = store_of(&["p05", "p12", "p08"]);
        s.recompute(&pos, 200);
        assert_eq!(held(&s, &pos.sequence), [8, 12], "-3 is wanted after +4: it goes first");

        let mut s = store_of(&["p07", "p08", "p09"]);
        let evicted = s.recompute(&pos, 0);
        assert_eq!(evicted, ["p07", "p09"], "everything but the current photo, the farthest first");
        assert_eq!(held(&s, &pos.sequence), [8], "the current photo stays at a budget of nothing");

        let mut s = store_of(&["p07", "p09"]);
        assert_eq!(s.recompute(&pos, 0), ["p07", "p09"], "the current photo is not decoded: everything else goes");
        assert_eq!(s.len(), 0);
    }

    /// Plan test 6. 40% of what would be free with the cache empty: with 4 GB
    /// available and 93 MB entries the budget holds 17; another app takes 3 GB and
    /// it holds 4; and the cache filling itself (its decodes count as used memory,
    /// so available falls by what it holds) leaves the budget where it was.
    #[test]
    fn budget_follows_available_memory_and_filling_the_cache_does_not_shrink_it() {
        const MB: usize = 1 << 20;
        const GB: usize = 1 << 30;
        let entry = 93 * MB;
        let entries = |budget: usize| budget / entry;
        assert_eq!(entries(budget_bytes(4 * GB, 0)), 17, "40% of 4 GB, 93 MB entries");
        assert_eq!(entries(budget_bytes(GB, 0)), 4, "another app took 3 GB");

        let empty = budget_bytes(4 * GB, 0);
        let filled = budget_bytes(4 * GB - 3 * GB / 2, 3 * GB / 2);
        assert_eq!(filled, empty, "the cache holds 1.5 GB and available is 1.5 GB lower: the same budget");
        assert_eq!(budget_bytes(0, 0), 0);
        assert!(budget_bytes(usize::MAX, usize::MAX) > usize::MAX / 2, "no overflow at the top");
    }

    /// Plan test 7. `round(cores / 4 x score / 4)`, at least 1 and at most 3: a
    /// 12-thread machine runs 3 at an idle processor (4.0), 2 at a busy one (2.0)
    /// and 1 at a saturated one (0.5); a 4-thread machine never more than 1.
    #[test]
    fn decode_pool_size_follows_cores_and_processor_score() {
        // (cores, score, workers)
        let table = [
            (12, 4.0, 3),   // idle
            (12, 3.0, 2),   // 2.25, rounded down
            (12, 2.0, 2),   // busy: 1.5, rounded up
            (12, 0.5, 1),   // saturated: 0.375 rounds to 0, but there is always one worker
            (8, 4.0, 2),
            (6, 4.0, 2),    // 1.5, rounded up
            (4, 4.0, 1),    // never above 1 on four threads
            (4, 0.0, 1),
            (1, 4.0, 1),
            (64, 4.0, 3),   // never above 3
            (12, 7.0, 3),   // a score past 4 counts as 4
            (12, f32::NAN, 1),
        ];
        for (cores, score, want) in table {
            assert_eq!(DecodePool::workers(cores, score), want, "{cores} cores at a processor score of {score}");
        }
    }

    /// The budget is planned from the available memory the health monitor saw,
    /// and from a guess before it has sampled memory (no sample yet, or one that
    /// could not read it): a 0 here would leave the store the open photo alone.
    #[test]
    fn the_budget_plans_from_the_memory_the_monitor_saw_and_from_a_guess_before_it_has() {
        use storylight_metrics::{Metric, Score};
        let metric = |kind: &'static str, score: Score| Metric { kind, score, detail: String::new() };
        let health = |memory: Score, available_memory: u64| Health {
            processor: metric("processor", Score::from_points(4.0)),
            memory: metric("memory", memory),
            storage: metric("storage", Score::from_points(4.0)),
            gpu: metric("gpu", Score::Unknown),
            available_memory,
        };
        assert_eq!(available_from(None), UNSAMPLED_AVAILABLE, "no sample yet");
        assert_eq!(available_from(Some(&health(Score::Unknown, 0))), UNSAMPLED_AVAILABLE, "memory could not be read");
        assert_eq!(available_from(Some(&health(Score::from_points(3.0), 5 << 30))), 5 << 30, "what the monitor saw");
    }

    // ---- the pool ----------------------------------------------------------

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    /// The key of photo `i` in a test stack: a media extension, or the list leaves
    /// it off (it is not a photo).
    fn photo(i: usize) -> PathKey {
        format!("p{i:02}.jpg")
    }

    /// The number in a pool test's key, `p08.jpg` as 8.
    fn number(key: &str) -> usize {
        key[1..3].parse().unwrap()
    }

    /// A Develop position on photo `index` of a stack of `n`.
    fn develop(n: usize, index: usize) -> Position {
        let sequence: Vec<PathKey> = (0..n).map(photo).collect();
        Position { screen: Screen::Develop, current: Some(sequence[index].clone()), sequence, index: Some(index) }
    }

    /// A position in an open stack of `n`, focused on photo `index`.
    fn open_stack(n: usize, index: usize) -> Position {
        Position { screen: Screen::Stack, ..develop(n, index) }
    }

    /// Decrements a counter when dropped, panics included.
    struct Leaving<'a>(&'a AtomicUsize);
    impl Drop for Leaving<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    /// The decoder a pool test injects. It records every decode it is asked for,
    /// with the flag the pool gave it, holds each one until it is released, and
    /// stops with `Cancelled` within a millisecond of its flag being set (the stop
    /// point of a real decode).
    #[derive(Default)]
    struct Fake {
        started: Mutex<Vec<(DecodeJob, CancelFlag)>>,
        released: Mutex<HashSet<PathKey>>,
        everything: AtomicBool,
        fails: Mutex<HashSet<PathKey>>,
        panics: Mutex<HashSet<PathKey>>,
        /// Decodes that do not look at their flag until they are released, as one
        /// inside rawler's mapped decompress does not.
        stubborn: Mutex<HashSet<PathKey>>,
        running: AtomicUsize,
        most: AtomicUsize,
        /// The OS priority of the thread each decode ran on, read inside it.
        #[cfg(windows)]
        priorities: Mutex<HashMap<PathKey, i32>>,
    }

    impl Fake {
        fn decode(&self, job: &DecodeJob, flag: &CancelFlag) -> anyhow::Result<Decoded> {
            #[cfg(windows)]
            {
                use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
                // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread.
                let priority = unsafe { GetThreadPriority(GetCurrentThread()) };
                self.priorities.lock().unwrap().insert(job.key.clone(), priority);
            }
            self.started.lock().unwrap().push((job.clone(), flag.clone()));
            let now = self.running.fetch_add(1, SeqCst) + 1;
            self.most.fetch_max(now, SeqCst);
            let _leaving = Leaving(&self.running);
            loop {
                if flag.is_set() && !self.stubborn.lock().unwrap().contains(&job.key) {
                    return Err(Cancelled.into());
                }
                if self.everything.load(SeqCst) || self.released.lock().unwrap().contains(&job.key) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            if self.panics.lock().unwrap().contains(&job.key) {
                panic!("the decoder crashed on {}", job.key);
            }
            if self.fails.lock().unwrap().contains(&job.key) {
                anyhow::bail!("bad file {}", job.key);
            }
            Ok(image(100))
        }

        fn release(&self, i: usize) {
            self.released.lock().unwrap().insert(photo(i));
        }

        fn release_all(&self) {
            self.everything.store(true, SeqCst);
        }

        /// Every decode photo `i` was started as.
        fn starts_of(&self, i: usize) -> Vec<DecodeJob> {
            let key = photo(i);
            self.started.lock().unwrap().iter().filter(|(j, _)| j.key == key).map(|(j, _)| j.clone()).collect()
        }

        /// The flag of the latest decode of photo `i`.
        fn flag_of(&self, i: usize) -> CancelFlag {
            let key = photo(i);
            let started = self.started.lock().unwrap();
            started.iter().rev().find(|(j, _)| j.key == key).map(|(_, f)| f.clone()).expect("photo was started")
        }

        /// The OS priority photo `i`'s latest decode ran at.
        #[cfg(windows)]
        fn priority_of(&self, i: usize) -> i32 {
            self.priorities.lock().unwrap()[&photo(i)]
        }

        /// The photos decodes were started for, once each, in order of number.
        fn started(&self) -> Vec<usize> {
            let mut all: Vec<usize> = self.started.lock().unwrap().iter().map(|(j, _)| number(&j.key)).collect();
            all.sort();
            all.dedup();
            all
        }
    }

    struct Harness {
        fake: Arc<Fake>,
        pool: DecodePool,
        workers: Arc<AtomicUsize>,
        memory: Arc<AtomicUsize>,
    }

    impl Drop for Harness {
        /// Let every decode that is still held finish, so no thread outlives its test.
        fn drop(&mut self) {
            self.fake.release_all();
        }
    }

    /// A pool of `workers` over a [`Fake`], with the memory for `entries` decodes
    /// at the pool's first guess of their size, and the current photo decoded
    /// alone (most of these tests are about that order; `harness_as_shipped` is the
    /// pool as the app starts it).
    fn harness(workers: usize, entries: usize) -> Harness {
        let h = harness_as_shipped(workers, entries);
        h.pool.set_beside(0);
        h
    }

    fn harness_as_shipped(workers: usize, entries: usize) -> Harness {
        let fake = Arc::new(Fake::default());
        let workers = Arc::new(AtomicUsize::new(workers));
        let memory = Arc::new(AtomicUsize::new(entries * GUESS_BYTES * 5 / 2));
        let pool = DecodePool::start(
            {
                let fake = fake.clone();
                move |job, flag| fake.decode(job, flag)
            },
            {
                let workers = workers.clone();
                move || workers.load(SeqCst)
            },
            {
                let memory = memory.clone();
                move || memory.load(SeqCst)
            },
        );
        Harness { fake, pool, workers, memory }
    }

    fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ready() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Long enough for something wrong to have happened.
    fn settle() {
        std::thread::sleep(Duration::from_millis(80));
    }

    type Answer = Result<Opened, String>;

    /// The open's answer if it has one, `None` while it waits.
    fn poll(rx: &mut oneshot::Receiver<Answer>) -> Option<Answer> {
        match rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => panic!("an open's reply was dropped without an answer"),
        }
    }

    fn answer(mut rx: oneshot::Receiver<Answer>) -> Answer {
        let t = Instant::now();
        loop {
            if let Some(a) = poll(&mut rx) {
                return a;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "timed out waiting for an open's answer");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Plan test 4. The current photo, 4, is made first and alone; then three
    /// workers hold the next three on the list, {5, 3, 6}. The user jumps to 8,
    /// which is not made: all three are told to stop and publish nothing, 8 is
    /// decoded alone, and the neighbours that are queued again wait for it. With no
    /// room at all only the current photo stays on the list, and the budget does
    /// not cancel it.
    #[test]
    fn recomputing_the_queue_cancels_in_flight_decodes_that_fell_off_it() {
        let h = harness(3, 11);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("its neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
        let (f3, f5, f6) = (h.fake.flag_of(3), h.fake.flag_of(5), h.fake.flag_of(6));

        h.pool.set_position(develop(20, 8));
        wait_for("the neighbours to be told to stop", || f3.is_set() && f5.is_set() && f6.is_set());
        wait_for("the current photo to start", || h.fake.started().contains(&8));
        settle();
        assert_eq!(h.pool.stored(), [photo(4)], "a cancelled decode publishes nothing");
        let f8 = h.fake.flag_of(8);

        h.memory.store(0, SeqCst);
        h.pool.set_position(develop(20, 5)); // room for nothing: [5], which was stopped as a neighbour
        wait_for("everything but the current photo to be told to stop", || f8.is_set());
        wait_for("the current photo to start again", || h.fake.starts_of(5).len() == 2);
        settle();
        assert!(!h.fake.flag_of(5).is_set(), "the current photo is never cancelled, whatever the budget");
    }

    /// #820: an open stack decodes its photos side by side, nearest first, up to the pool's count, and never more: with three workers the
    /// focused photo and the next two nearest (5 then 3 of a stack focused on 4) start together; a decode that ends lets the next start.
    #[test]
    fn an_open_stack_decodes_up_to_the_workers_at_once_nearest_first() {
        let h = harness(3, 20);
        h.pool.set_position(open_stack(20, 4));
        wait_for("three decodes to start", || h.fake.started() == [3, 4, 5]);
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5], "the focused photo and the two nearest, and no fourth: three at once");
        h.fake.release(4);
        wait_for("the next nearest to start when one ends", || h.fake.started() == [3, 4, 5, 6]);
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5, 6], "one in, one out: still three in flight");
    }

    /// #820: the number in flight follows the pool's count, which follows the processor's health (3 idle, 2 busy, 1 saturated): with one
    /// the stack decodes one at a time, as before, and the count read afresh when a worker looks for work.
    #[test]
    fn the_decodes_of_an_open_stack_in_flight_follow_the_workers_count() {
        let h = harness(1, 20);
        h.pool.set_position(open_stack(20, 4));
        wait_for("the focused photo to start", || h.fake.started() == [4]);
        settle();
        assert_eq!(h.fake.started(), [4], "a saturated processor: one at a time");
        h.workers.store(2, SeqCst);
        h.fake.release(4);
        wait_for("two to start after the count rose", || h.fake.started() == [3, 4, 5]);
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5], "the one that ended is replaced by the next two nearest, two in flight");
    }

    /// #820: the memory budget still holds: with room for two decodes only two are listed, however many workers there are.
    #[test]
    fn an_open_stack_never_decodes_past_the_memory_budget() {
        let h = harness(3, 2);
        h.pool.set_position(open_stack(20, 4));
        wait_for("the two that fit to start", || h.fake.started() == [4, 5]);
        settle();
        assert_eq!(h.fake.started(), [4, 5], "room for two: the focused photo and the nearest, not three");
    }

    /// #820: a stack closed mid-decode (the user leaves it) cancels what has not started: the photos still queued are dropped, never decoded.
    #[test]
    fn leaving_an_open_stack_cancels_the_decodes_that_have_not_started() {
        let h = harness(1, 20);
        h.pool.set_position(open_stack(20, 4));
        wait_for("the focused photo to start", || h.fake.started() == [4]);
        h.pool.set_position(Position { screen: Screen::Home, current: None, sequence: Vec::new(), index: None });
        h.fake.release(4);
        settle();
        assert_eq!(h.fake.started(), [4], "nothing queued behind it was ever started");
    }

    /// #820: an open in Develop is still the user waiting for one photo: the stack's side-by-side rule does not reach it (#575 stands).
    #[test]
    fn an_open_in_develop_still_decodes_the_current_photo_alone() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        settle();
        assert_eq!(h.fake.started(), [4], "alone, as before");
    }

    /// Plan test 11. A photo that moved or was removed is no longer in the sequence:
    /// its decode is cancelled like any other that fell off the list, while the
    /// photos that are still in the stack go on.
    #[test]
    fn a_moved_photo_leaves_the_list_and_its_decode_is_cancelled() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("its neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
        let (f3, f5, f6) = (h.fake.flag_of(3), h.fake.flag_of(5), h.fake.flag_of(6));

        let mut without_5 = develop(20, 4);
        without_5.sequence.retain(|k| *k != photo(5));
        h.pool.set_position(without_5);
        wait_for("the moved photo's decode to be told to stop", || f5.is_set());
        settle();
        assert!(!f3.is_set() && !f6.is_set(), "the photos still in the stack are not cancelled");
        wait_for("the freed worker to take the next photo of the stack", || h.fake.started().contains(&7));
    }

    /// Plan test 13, the worker's half. The worker fixes how the file is read when
    /// it starts the entry: the mapped read for the photo that is current then,
    /// the chunked one for every other. The user moving on does not restart or
    /// change either.
    #[test]
    fn a_worker_starts_current_on_the_mapped_read_and_every_other_entry_on_the_chunked_one() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 5));
        wait_for("the current photo to start", || h.fake.started() == [5]);
        assert!(h.fake.starts_of(5)[0].mapped, "the current photo is read mapped");
        h.fake.release(5);
        wait_for("its neighbours to start", || h.fake.started() == [4, 5, 6, 7]);
        for i in 4..=7 {
            let starts = h.fake.starts_of(i);
            assert_eq!(starts.len(), 1, "photo {i} is started once");
            assert_eq!(starts[0].mapped, i == 5, "photo {i}: only the current photo is read mapped");
        }

        h.pool.set_position(develop(20, 6)); // 6 is now current
        settle();
        assert_eq!(h.fake.starts_of(6).len(), 1, "6 is in flight: it is not started again");
        assert!(!h.fake.starts_of(6)[0].mapped, "6 began as a neighbour: it keeps the chunked read");
    }

    /// Plan test 3.3. Entries more than one photo from the current one are decoded
    /// one priority below normal: the user is not waiting for them yet.
    #[test]
    fn entries_beyond_one_photo_either_side_run_below_normal() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 5));
        wait_for("the current photo to start", || h.fake.started() == [5]);
        h.fake.release(5);
        wait_for("its neighbours to start", || h.fake.started() == [4, 5, 6, 7]);
        h.fake.release(4); // the worker it frees takes the next on the list, 3
        wait_for("3 to start", || h.fake.started().contains(&3));
        for (i, below) in [(5, false), (6, false), (4, false), (7, true), (3, true)] {
            assert_eq!(h.fake.starts_of(i)[0].below_normal, below, "photo {i}");
        }
    }

    /// #575. Opening a photo is the user waiting: its decode runs alone, however
    /// many workers are free, because a neighbour's decode beside it slowed it from
    /// 467 to 761 ms (cold, on the SSD). The neighbours start once it is made.
    #[test]
    fn the_current_photo_is_decoded_alone_and_its_neighbours_start_when_it_is_made() {
        let h = harness(3, 20);
        h.pool.set_position(develop(10, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        settle();
        assert_eq!(h.fake.started(), [4], "three workers are free, but the neighbours wait");
        h.fake.release(4);
        wait_for("the neighbours to start once it is made", || h.fake.started() == [3, 4, 5, 6]);
    }

    /// #575. As the app starts the pool, the next photo of the stack decodes beside
    /// the one being opened and the rest wait: with the opened photo alone the
    /// first arrow waited 500 to 600 ms for its neighbour (measured, SSD), with the
    /// next beside it the first arrow is instant for 150 ms more on the open.
    #[test]
    fn as_shipped_the_next_photo_decodes_beside_the_opened_one_and_the_rest_wait() {
        let h = harness_as_shipped(3, 20);
        h.pool.set_position(develop(10, 4));
        wait_for("the opened photo and the next to start", || h.fake.started() == [4, 5]);
        settle();
        assert_eq!(h.fake.started(), [4, 5], "a worker is free, but 3 and 6 wait");
        h.fake.release(4);
        wait_for("the rest to start once the opened photo is made", || h.fake.started() == [3, 4, 5, 6]);
    }

    /// #575. A jump stops the neighbours that are running except the next photo
    /// after the new current one, which starts with it.
    #[test]
    fn a_jump_starts_the_new_photo_and_the_one_after_it_and_stops_the_rest() {
        let h = harness_as_shipped(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the opened photo and the next to start", || h.fake.started() == [4, 5]);
        h.fake.release(4);
        wait_for("the rest to start", || h.fake.started() == [3, 4, 5, 6]);
        let (f3, f5, f6) = (h.fake.flag_of(3), h.fake.flag_of(5), h.fake.flag_of(6));

        h.pool.set_position(develop(20, 9));
        wait_for("the neighbours to be stopped", || f3.is_set() && f5.is_set() && f6.is_set());
        wait_for("9 and 10 to start", || h.fake.started().contains(&9) && h.fake.started().contains(&10));
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5, 6, 9, 10], "8 and 11 wait for 9");
    }

    /// #575. A jump to a photo that is not made, and not started, stops the
    /// neighbours that are being decoded and decodes it alone; its own neighbours
    /// start once it is made.
    #[test]
    fn a_jump_to_an_undecoded_photo_stops_the_neighbours_and_decodes_it_alone() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("its neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
        let (f3, f5, f6) = (h.fake.flag_of(3), h.fake.flag_of(5), h.fake.flag_of(6));

        h.pool.set_position(develop(20, 9));
        wait_for("the neighbours to be stopped", || f3.is_set() && f5.is_set() && f6.is_set());
        wait_for("the current photo to start", || h.fake.started().contains(&9));
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5, 6, 9], "9 is decoded alone: its neighbours wait");
        h.fake.release(9);
        wait_for("9's neighbours to start behind it", || h.fake.started().contains(&10) && h.fake.started().contains(&8));
    }

    /// #575. An arrow onto a photo that is already being decoded as a neighbour
    /// leaves the other neighbours running: stopping them would only start them
    /// over, one at a time, and the next arrows would wait for them (measured: 250
    /// to 440 ms an arrow against 0). No new neighbour starts until it is made.
    #[test]
    fn an_arrow_to_a_photo_in_flight_leaves_the_other_neighbours_running() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("its neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
        let (f3, f5, f6) = (h.fake.flag_of(3), h.fake.flag_of(5), h.fake.flag_of(6));

        h.pool.set_position(develop(20, 5)); // 5 is in flight: the user now waits for it
        settle();
        assert!(!f3.is_set() && !f5.is_set() && !f6.is_set(), "nothing is stopped");
        h.fake.release(3); // a worker is free, but 5 is not made yet
        settle();
        assert_eq!(h.fake.started(), [3, 4, 5, 6], "no new neighbour starts while the current photo is being decoded");
        h.fake.release(5);
        wait_for("the neighbours to start once 5 is made", || h.fake.started().len() > 4);
    }

    /// #575. An arrow to a photo that is already made does not stop the neighbours:
    /// nobody is waiting, and what they have done is kept.
    #[test]
    fn an_arrow_to_a_made_photo_leaves_the_neighbours_running() {
        let h = harness(3, 20);
        h.pool.set_position(develop(20, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("its neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
        h.fake.release(5);
        wait_for("5 to be made", || h.pool.stored().contains(&photo(5)));
        wait_for("the worker 5 freed to take the next", || h.fake.started().len() == 5);
        let (f3, f6) = (h.fake.flag_of(3), h.fake.flag_of(6));

        h.pool.set_position(develop(20, 5)); // made
        settle();
        assert!(!f3.is_set() && !f6.is_set(), "nobody waits for 5: the neighbours go on");
    }

    /// #575. A current photo whose decode fails does not hold the neighbours back.
    #[test]
    fn a_current_photo_that_fails_does_not_hold_the_neighbours_back() {
        let h = harness(3, 20);
        h.fake.fails.lock().unwrap().insert(photo(4));
        h.pool.set_position(develop(10, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        h.fake.release(4);
        wait_for("the neighbours to start", || h.fake.started() == [3, 4, 5, 6]);
    }

    /// The same rule as the OS sees it, from inside the decode: one worker takes
    /// the list in order, so the thread is lowered for 7 and 3 and is back at
    /// normal when it takes the current photo after them.
    #[cfg(windows)]
    #[test]
    fn a_worker_runs_far_entries_below_normal_and_the_current_photo_at_normal_after_them() {
        use windows::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
        let (normal, below) = (THREAD_PRIORITY_NORMAL.0, THREAD_PRIORITY_BELOW_NORMAL.0);
        let h = harness(1, 20);
        h.pool.set_position(develop(20, 5));
        for (i, want) in [(5, normal), (6, normal), (4, normal), (7, below), (3, below)] {
            wait_for("the entry to start", || h.fake.started().contains(&i));
            assert_eq!(h.fake.priority_of(i), want, "photo {i}");
            if i != 3 {
                h.fake.release(i);
            }
        }
        h.pool.set_position(develop(20, 15)); // the user jumps while the worker is on 3
        h.fake.release(3);
        wait_for("the current photo to start", || h.fake.started().contains(&15));
        assert_eq!(h.fake.priority_of(15), normal, "the thread is back at normal for the photo the user waits for");
    }

    /// At most the pool's count of decodes run at once, and the count is asked
    /// again when a worker goes idle.
    #[test]
    fn only_as_many_decodes_run_at_once_as_the_pool_allows() {
        let h = harness(2, 20);
        h.pool.set_position(develop(20, 8));
        wait_for("the current photo to start", || h.fake.started() == [8]);
        h.fake.release(8);
        wait_for("two neighbours to start", || h.fake.started().len() == 3);
        settle();
        assert_eq!(h.fake.started().len(), 3, "many are listed, two may run");

        h.workers.store(3, SeqCst);
        h.fake.release(9);
        wait_for("the pool to run three at once", || h.fake.started().len() == 5);
        settle();
        assert_eq!(h.fake.started().len(), 5, "one finished, three run");
        assert!(h.fake.most.load(SeqCst) <= 3);
    }

    /// A job an open is waiting for starts at once even when every worker is held
    /// by decodes the user has left behind (their flags are set, but they are
    /// inside rawler's mapped decompress and run on): one decode over the cap,
    /// never two, and only for an open. The neighbours the list queues keep to the
    /// cap, and an abandoned decode that ends late publishes nothing.
    #[test]
    fn an_open_starts_at_once_one_decode_over_the_cap_while_abandoned_decodes_hold_every_worker() {
        for workers in [1, 3] {
            let h = harness(workers, 5);
            for i in [3, 4, 5, 10, 15] {
                h.fake.stubborn.lock().unwrap().insert(photo(i)); // runs on, flag or no flag
            }
            // The user steps on before each photo is made: the decode of the one
            // they left is stopped, runs on (it is stubborn), and holds its worker.
            for k in 0..workers {
                h.pool.set_position(develop(20, 3 + k));
                wait_for("the current photo to take a worker", || h.fake.started().contains(&(3 + k)));
            }
            settle();
            assert_eq!(h.fake.started().len(), workers, "{workers} workers: one decode at a time starts, each held");
            let flags: Vec<CancelFlag> = h.fake.started().iter().map(|i| h.fake.flag_of(*i)).collect();

            h.pool.set_position(develop(20, 15)); // the user jumped: those fell off the list
            wait_for("the decodes the user left to be told to stop", || flags.iter().all(CancelFlag::is_set));
            settle();
            assert_eq!(h.fake.started().len(), workers, "{workers} workers: they run on and hold every worker");

            let mut first = h.pool.open(&photo(15), None, 1); // the photo the list had queued
            wait_for("the open's decode to start beside the abandoned ones", || h.fake.started().contains(&15));
            settle();
            assert_eq!(h.fake.started().len(), workers + 1, "{workers} workers: the neighbours wait, the extra is the open's");
            assert!(poll(&mut first).is_none(), "the open waits for its decode");

            let mut second = h.pool.open(&photo(10), None, 2); // 15 is left behind in turn
            assert_eq!(poll(&mut first).expect("answered at once").err().as_deref(), Some(SUPERSEDED));
            settle();
            assert!(!h.fake.started().contains(&10), "{workers} workers: the extra place is taken: the newest open waits");
            assert!(poll(&mut second).is_none());

            h.fake.release(15); // the extra decode ends, abandoned, and publishes nothing
            wait_for("the newest open's decode to take the extra place", || h.fake.started().contains(&10));
            settle();
            assert_eq!(h.fake.started().len(), workers + 2, "{workers} workers: only the open's decode took it");
            assert!(h.pool.stored().is_empty(), "{:?}", h.pool.stored());
            h.fake.release(10);
            assert!(!answer(second).ok().expect("the newest open is answered").hit);
            assert_eq!(h.fake.most.load(SeqCst), workers + 1, "{workers} workers: never more than one over the cap");
        }
    }

    /// Plan test 8, the open's half: it waits for the current photo only. The
    /// neighbours start behind it, and the open is answered as soon as its own
    /// photo is made, not when they are.
    #[test]
    fn an_open_awaits_only_the_current_photo() {
        let h = harness(3, 20);
        h.pool.set_position(develop(10, 4));
        wait_for("the current photo to start", || h.fake.started() == [4]);
        let mut rx = h.pool.open(&photo(4), None, 1);
        settle();
        assert!(poll(&mut rx).is_none(), "nothing is made yet");
        h.fake.release(4);
        let opened = answer(rx).ok().expect("the open is answered");
        assert!(!opened.hit, "it was decoded for this open");
        wait_for("the neighbours to start behind it", || h.fake.started() == [3, 4, 5, 6]);
        assert_eq!(h.pool.stored(), [photo(4)], "the neighbours are still decoding: only the current photo is made");
    }

    /// A photo the store holds opens at once, however busy the workers are, and a
    /// newer open ends the wait of an older one at once.
    #[test]
    fn a_stored_photo_opens_at_once_and_a_newer_open_ends_the_older_ones_wait() {
        let h = harness(1, 20);
        h.pool.set_position(develop(10, 4));
        wait_for("the current photo to start", || h.fake.started().contains(&4));
        let opening = h.pool.open(&photo(4), None, 1);
        h.fake.release(4);
        let first = answer(opening).ok().expect("the first open");
        assert!(!first.hit, "it was the current photo when its worker began it");
        wait_for("the only worker to take a neighbour", || h.fake.started().contains(&5));

        let mut slow = h.pool.open(&photo(9), None, 2); // decodes on the place over the cap
        settle();
        assert!(poll(&mut slow).is_none());
        let again = h.pool.open(&photo(4), None, 3);
        let hit = answer(again).ok().expect("a store hit");
        assert!(hit.hit, "it came from the store");
        assert_eq!(poll(&mut slow).expect("answered at once").err().as_deref(), Some(SUPERSEDED), "overtaken");
    }

    /// Plan test 8, the overtaking half (the #507 cases): a held arrow key makes a
    /// string of opens; every one but the newest says superseded at once, and the
    /// ones that never began never decode.
    #[test]
    fn an_open_overtaken_before_its_photo_arrives_says_superseded_and_never_decodes() {
        let h = harness(1, 20);
        for i in [0, 1] {
            h.fake.stubborn.lock().unwrap().insert(photo(i)); // runs on, flag or no flag
        }
        let x = h.pool.open(&photo(0), None, 1); // the only worker is busy with it
        wait_for("the worker to start it", || h.fake.started() == [0]);
        let y = h.pool.open(&photo(1), None, 2); // starts on the one place over the cap
        wait_for("the extra place to be taken", || h.fake.started() == [0, 1]);
        let overtaken: Vec<_> = (2..=3).map(|i| h.pool.open(&photo(i), None, 1 + i as u64)).collect();
        let newest = h.pool.open(&photo(4), None, 5);
        for rx in [x, y].into_iter().chain(overtaken) {
            assert_eq!(answer(rx).err().as_deref(), Some(SUPERSEDED), "overtaken");
        }
        h.fake.release_all();
        answer(newest).ok().expect("the newest open is answered");
        assert_eq!(h.fake.started(), [0, 1, 4], "2 and 3 never began; 0 and 1 had, and were stopped");
        assert!(h.fake.flag_of(0).is_set() && h.fake.flag_of(1).is_set());

        // An open older than the newest one is turned away at once.
        let late = h.pool.open(&photo(7), None, 3);
        assert_eq!(answer(late).err().as_deref(), Some(SUPERSEDED));
        settle();
        assert!(!h.fake.started().contains(&7));
    }

    /// A, B, A: the first open of A is overtaken, the last one is answered.
    #[test]
    fn a_b_a_answers_only_the_last_open() {
        let h = harness(1, 20);
        let a1 = h.pool.open(&photo(1), None, 1);
        wait_for("A to start", || h.fake.started() == [1]);
        let b = h.pool.open(&photo(2), None, 2);
        let a2 = h.pool.open(&photo(1), None, 3);
        assert_eq!(answer(a1).err().as_deref(), Some(SUPERSEDED));
        assert_eq!(answer(b).err().as_deref(), Some(SUPERSEDED));
        h.fake.release_all();
        answer(a2).ok().expect("the last open of A is answered");
    }

    /// A decode that fails fails its open and is not tried again while it stays in
    /// the stack; opening it is asking for it, and tries it again.
    #[test]
    fn a_file_that_fails_is_not_tried_again_until_it_is_opened() {
        let h = harness(1, 20);
        h.fake.fails.lock().unwrap().insert(photo(5));
        h.fake.release_all();
        h.pool.set_position(develop(10, 4));
        wait_for("the stack to be decoded", || h.pool.stored().len() == 9);
        settle();
        assert_eq!(h.fake.starts_of(5).len(), 1, "5 failed: it is not decoded again");

        let err = answer(h.pool.open(&photo(5), None, 1)).err().expect("the open of a bad file fails");
        assert!(err.contains("bad file"), "{err}");
        assert_eq!(h.fake.starts_of(5).len(), 2, "...but asking for it tries it again");
    }

    /// A decoder that panics fails that open only: the worker goes on to the next.
    #[test]
    fn a_decoder_that_panics_fails_its_open_and_the_worker_goes_on() {
        let h = harness(1, 20);
        h.fake.panics.lock().unwrap().insert(photo(0));
        h.fake.release_all();
        let err = answer(h.pool.open(&photo(0), None, 1)).err().expect("the open fails");
        assert!(err.contains("crashed"), "{err}");
        answer(h.pool.open(&photo(1), None, 2)).ok().expect("the next photo opens");
    }

    /// A profile switch is a decode the store never holds: it goes through a
    /// worker like any other, and the default decode the store has stays.
    #[test]
    fn a_profile_switch_is_decoded_and_not_kept() {
        let h = harness(1, 20);
        h.fake.release_all();
        h.pool.set_position(develop(1, 0));
        wait_for("the photo to be stored", || h.pool.stored() == [photo(0)]);
        let kept = h.pool.held(&photo(0)).expect("stored");

        let switched = answer(h.pool.open(&photo(0), Some("Camera Standard".into()), 1)).ok().expect("the switch");
        assert!(!switched.hit);
        assert_eq!(h.fake.starts_of(0).last().unwrap().profile.as_deref(), Some("Camera Standard"));
        settle();
        let (Decoded::Image(before), Decoded::Image(after)) = (kept, h.pool.held(&photo(0)).unwrap()) else { panic!() };
        assert!(Arc::ptr_eq(&before, &after), "the store still holds the default-profile decode");
    }

    /// An open with a profile (a remembered one, or one just chosen) on a photo
    /// the store lacks decodes it once, with the profile: the list does not start
    /// a default decode of the same photo beside it, nor after it. Nothing keeps
    /// the profile's decode, and the next open of the photo carries the profile
    /// again, so a default decode would be 93 MB and a core spent for nothing.
    #[test]
    fn a_profile_open_of_a_photo_the_store_lacks_decodes_it_once() {
        let h = harness(3, 20); // workers to spare for a second decode of the photo
        let rx = h.pool.open(&photo(0), Some("Camera Standard".into()), 1);
        wait_for("the open's decode to start", || h.fake.started() == [0]);
        settle();
        assert_eq!(h.fake.starts_of(0).len(), 1, "no default decode of the photo beside the profile's");
        h.fake.release(0);
        assert!(!answer(rx).ok().expect("the open").hit);
        settle();
        let starts = h.fake.starts_of(0);
        assert_eq!(starts.len(), 1, "...nor after it: {starts:?}");
        assert_eq!(starts[0].profile.as_deref(), Some("Camera Standard"));
        assert!(h.pool.stored().is_empty(), "the profile's decode is not kept, and no default one is made");

        h.fake.release_all();
        h.fake.fails.lock().unwrap().insert(photo(1));
        let err = answer(h.pool.open(&photo(1), Some("Camera Standard".into()), 2)).err().expect("the open fails");
        assert!(err.contains("bad file"), "{err}");
        settle();
        assert_eq!(h.fake.starts_of(1).len(), 1, "a profile decode that fails is not followed by a default one");
    }

    /// The UI reports the position before it opens, so by the time an open with a
    /// profile arrives the worker has begun the default decode of the same photo:
    /// the open stops it, and its own decode is the one that runs.
    #[test]
    fn a_profile_open_stops_the_default_decode_the_position_began_of_the_same_photo() {
        let h = harness(2, 20);
        h.pool.set_position(develop(1, 0));
        wait_for("the default decode to start", || h.fake.started() == [0]);
        let default = h.fake.flag_of(0);
        let rx = h.pool.open(&photo(0), Some("Camera Standard".into()), 1);
        wait_for("the open's own decode to start", || h.fake.starts_of(0).len() == 2);
        assert!(default.is_set(), "the default decode of the same photo is told to stop");
        h.fake.release(0);
        assert!(!answer(rx).ok().expect("the open").hit);
        settle();
        let starts = h.fake.starts_of(0);
        assert_eq!(starts.len(), 2, "the default decode and the profile's, and no default one after: {starts:?}");
        assert_eq!((starts[0].profile.as_deref(), starts[1].profile.as_deref()), (None, Some("Camera Standard")));
        assert!(h.pool.stored().is_empty(), "the profile's decode is not kept");
    }

    /// The same open when the default decode it stopped still holds the only
    /// worker (it is inside rawler's mapped decompress and runs on): the open's
    /// decode does not queue behind it. It starts at once as the one decode over
    /// the cap, with the profile, and the stopped decode publishes nothing.
    #[test]
    fn a_profile_open_does_not_queue_behind_the_default_decode_it_stopped() {
        let h = harness(1, 20);
        h.fake.stubborn.lock().unwrap().insert(photo(0)); // runs on, flag or no flag
        h.pool.set_position(develop(1, 0));
        wait_for("the default decode to start", || h.fake.started() == [0]);
        let default = h.fake.flag_of(0);
        let mut rx = h.pool.open(&photo(0), Some("Camera Standard".into()), 1);
        wait_for("the open's own decode to start beside the stopped one", || h.fake.starts_of(0).len() == 2);
        assert!(default.is_set(), "the default decode of the same photo is told to stop");
        assert!(poll(&mut rx).is_none(), "the open waits for its own decode");
        h.fake.release(0);
        assert!(!answer(rx).ok().expect("the open").hit);
        settle();
        let starts = h.fake.starts_of(0);
        assert_eq!(starts.len(), 2, "the default decode and the profile's, and no default one after: {starts:?}");
        assert_eq!(starts[1].profile.as_deref(), Some("Camera Standard"));
        assert_eq!(h.fake.most.load(SeqCst), 2, "the stopped decode and the open's, one over the cap");
        assert!(h.pool.stored().is_empty(), "neither decode is kept");
    }

    /// An open where the user already is does not move them: what was settled for
    /// the position (a decode evicted to the budget) stays settled, and is not
    /// queued again because the user clicked the photo they are on.
    #[test]
    fn an_open_where_the_user_already_is_does_not_queue_what_was_evicted_again() {
        let h = harness(3, 20);
        h.fake.release_all();
        let plenty = h.memory.load(SeqCst);
        h.pool.set_position(develop(3, 1));
        wait_for("the stack to be decoded", || h.pool.stored().len() == 3);

        h.memory.store(0, SeqCst);
        assert!(answer(h.pool.open(&photo(1), None, 1)).ok().expect("a store hit").hit);
        assert_eq!(h.pool.stored(), [photo(1)], "the budget shrank to 40% of what was held: the neighbours went");

        h.memory.store(plenty, SeqCst);
        assert!(answer(h.pool.open(&photo(1), None, 2)).ok().expect("a store hit").hit);
        settle();
        assert_eq!(h.pool.stored(), [photo(1)], "the user did not move: the evicted neighbours are not decoded again");
    }

    /// Leaving Develop (a position that is not Develop) drops the budget to the
    /// current photo: everything else is freed, the photo stays.
    #[test]
    fn leaving_develop_frees_all_but_the_current_photo() {
        let h = harness(3, 20);
        h.fake.release_all();
        h.pool.set_position(develop(10, 4));
        wait_for("the stack to be decoded", || h.pool.stored().len() == 10);
        h.pool.set_position(Position { screen: Screen::Home, current: Some(photo(4)), sequence: vec![], index: None });
        assert_eq!(h.pool.stored(), [photo(4)]);
        settle();
        assert_eq!(h.pool.stored(), [photo(4)], "and nothing is decoded ahead of Home");
    }

    /// A decode the store evicts to its budget is not queued again on the next
    /// recompute: its size was guessed low, and decoding it only to evict it again
    /// would go on for as long as the user stays. It is a candidate again once the
    /// user moves.
    #[test]
    fn an_entry_evicted_to_the_budget_is_not_queued_again_until_the_user_moves() {
        let queued = |st: &State| {
            let mut keys: Vec<usize> = st.jobs.iter().map(|j| number(&j.key)).collect();
            keys.sort();
            keys
        };
        let mut st = State::new();
        st.pos = develop(10, 4);
        for i in [4, 5, 3, 6] {
            st.store.insert(photo(i), image(100));
        }
        st.last_bytes = Some(10); // every photo not yet decoded is taken to cost 10 bytes
        st.recompute(250); // budget 260 for the 400 held: 6, then 3, the farthest, go
        assert_eq!(st.store.bytes(), 200);
        assert_eq!(queued(&st), [0, 1, 2, 7, 8, 9], "3 and 6 would fit again by the estimate, but were just evicted");
        st.moved();
        st.recompute(250);
        assert_eq!(queued(&st), [0, 1, 2, 3, 6, 7, 8, 9], "once the user moves they are candidates again");
    }

    /// A video in the stack has nothing to decode ahead: the list leaves it off.
    #[test]
    fn a_video_in_the_stack_is_left_off_the_list() {
        let h = harness(3, 20);
        h.fake.release_all();
        let sequence: Vec<PathKey> = [photo(0), photo(1), "clip.mp4".to_string(), photo(3)].into();
        h.pool.set_position(Position { screen: Screen::Develop, current: Some(photo(1)), sequence, index: Some(1) });
        wait_for("the photos to be decoded", || h.pool.stored().len() >= 3);
        settle();
        assert!(h.fake.started.lock().unwrap().iter().all(|(j, _)| j.key != "clip.mp4"), "the video was never decoded");
    }

    /// The payload the UI sends names a position, with the paths in their key form;
    /// one that names no screen, or whose sequence is not paths, names none.
    #[test]
    fn an_attention_message_names_a_position() {
        use serde_json::json;
        let pos = position_from(&json!({
            "screen": "develop",
            "current": "E:\\Photos\\B.CR3",
            "sequence": ["E:\\Photos\\A.CR3", "E:\\Photos\\B.CR3", "E:/Photos/C.CR3"],
            "index": 1,
        }))
        .expect("a Develop position");
        assert_eq!(pos.screen, Screen::Develop);
        assert_eq!(pos.current.as_deref(), Some("e:/photos/b.cr3"));
        assert_eq!(pos.sequence, ["e:/photos/a.cr3", "e:/photos/b.cr3", "e:/photos/c.cr3"]);
        assert_eq!(pos.index, Some(1));

        let wrong_index = position_from(&json!({
            "screen": "develop", "current": "e:/photos/b.cr3", "sequence": ["e:/photos/a.cr3", "e:/photos/b.cr3"], "index": 0,
        }))
        .unwrap();
        assert_eq!(wrong_index.index, Some(1), "the index follows the current photo");

        let away = position_from(&json!({ "screen": "home", "current": null, "sequence": [], "index": null })).unwrap();
        assert_eq!((away.screen, away.current, away.sequence.len(), away.index), (Screen::Home, None, 0, None));

        assert!(position_from(&json!({ "screen": "nowhere", "current": null, "sequence": [] })).is_none());
        assert!(position_from(&json!({ "current": "a.cr3" })).is_none(), "no screen");
        assert!(position_from(&json!({ "screen": "develop", "current": "a.cr3", "sequence": [1, 2] })).is_none());
    }

    /// The subscriber turns the UI's `attention/set` into the pool's position.
    #[test]
    fn the_attention_subscriber_moves_the_pool() {
        let h = harness(1, 20);
        let _following = follow_attention(&h.pool);
        let sequence: Vec<PathKey> = (0..6).map(photo).collect();
        storylight_bus::bus().publish(storylight_bus::Message::frontend(
            ATTENTION,
            serde_json::json!({ "screen": "develop", "current": photo(4), "sequence": sequence, "index": 4 }),
        ));
        wait_for("the current photo to be decoded", || h.fake.started().contains(&4));
    }
}

/// A measurement, not a check (#575): the process's memory and each open's time
/// over a Develop session on real raws, through the real pool and decoder. Open
/// the first photo of a stack of 11, arrow through the other 10 (each a move and
/// an open, as the UI sends them, waiting for each picture), leave for the
/// Library, then come back to the first photo. Prints the working set and the
/// committed private bytes as it goes, their peaks, and what is left 1 s and 5 s
/// after leaving. The app's allocator is whatever `main.rs` installs, so a run
/// with and without it compares the two.
///
/// `STORYLIGHT_SESSION_DIR` is a folder of raws (opened for reading only),
/// `STORYLIGHT_SESSION_SKIP` how many of them, by name, to pass over (to reach
/// files this boot has not read). It decodes with `decode_guarded`, not
/// `decode_job`: the clip count that adds writes the real analysis cache.
/// `cargo test -p storylight develop_session_memory -- --ignored --nocapture`
#[cfg(test)]
mod session_memory {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    /// (working set, committed private bytes), in MB.
    fn memory() -> (usize, usize) {
        let (ws, private) = crate::allocator_tests::memory();
        (ws >> 20, private >> 20)
    }

    #[test]
    #[ignore = "a measurement on real raws: set STORYLIGHT_SESSION_DIR"]
    fn develop_session_memory() {
        let dir = std::env::var("STORYLIGHT_SESSION_DIR").expect("STORYLIGHT_SESSION_DIR: a folder of raws");
        let skip: usize = std::env::var("STORYLIGHT_SESSION_SKIP").map_or(0, |s| s.parse().expect("a number"));
        crate::configure_allocator(); // as `main` does
        let mut raws: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| storylight_ingest::is_raw_path(p))
            .collect();
        raws.sort();
        let stack: Vec<PathKey> =
            raws.iter().skip(skip).take(11).map(|p| storylight_ingest::pathkey::canon(&p.to_string_lossy())).collect();
        assert_eq!(stack.len(), 11, "11 raws after the skip");

        // Peaks, sampled every 10 ms on a thread of their own.
        let (peak_ws, peak_private, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let sampler = {
            let (peak_ws, peak_private, stop) = (peak_ws.clone(), peak_private.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(SeqCst) {
                    let (ws, private) = memory();
                    peak_ws.fetch_max(ws, SeqCst);
                    peak_private.fetch_max(private, SeqCst);
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        };

        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let pool = DecodePool::start(
            |job, cancel| crate::decode_guarded(&job.key, job.profile.as_deref(), cancel, job.mapped),
            move || DecodePool::workers(cores, 4.0),
            || 18_045usize << 20, // what JW's log saw available on 2026-09-12
        );
        // STORYLIGHT_SESSION_BESIDE: photos after the current one that decode beside it (0 or 1).
        if let Ok(b) = std::env::var("STORYLIGHT_SESSION_BESIDE") {
            pool.set_beside(b.parse().expect("a number"));
        }
        let at = |i: usize| Position { screen: Screen::Develop, current: Some(stack[i].clone()), sequence: stack.clone(), index: Some(i) };
        let mut gen = 0u64;
        let mut open = |i: usize, what: &str| {
            gen += 1;
            let t = Instant::now();
            pool.set_position(at(i));
            let rx = pool.open(&stack[i], None, gen);
            let opened = rx.blocking_recv().expect("an answer").expect("the photo opens");
            let (ws, private) = memory();
            println!(
                "{what:<12} {} {:>5.0} ms ({}), working set {ws} MB, private {private} MB",
                applog::base(&stack[i]),
                t.elapsed().as_secs_f64() * 1000.0,
                if opened.hit { "held or in flight" } else { "decoded for the open" }
            );
        };
        let (ws, private) = memory();
        println!("start        working set {ws} MB, private {private} MB");
        // STORYLIGHT_SESSION_GAP_MS: how long the user looks at a photo (300).
        let gap = Duration::from_millis(std::env::var("STORYLIGHT_SESSION_GAP_MS").map_or(300, |s| s.parse().expect("a number")));
        open(0, "open");
        for i in 1..=10 {
            std::thread::sleep(gap); // the user looks for a moment
            open(i, "arrow");
        }
        std::thread::sleep(gap);
        let in_develop = (peak_ws.load(SeqCst), peak_private.load(SeqCst));
        pool.set_position(Position { screen: Screen::Library, current: Some(stack[10].clone()), sequence: vec![], index: None });
        std::thread::sleep(Duration::from_secs(1));
        let after_1s = memory();
        std::thread::sleep(Duration::from_secs(4));
        let after_5s = memory();
        open(0, "re-enter");
        stop.store(true, SeqCst);
        sampler.join().unwrap();
        println!("peak in Develop: working set {} MB, private {} MB", in_develop.0, in_develop.1);
        println!("left Develop: after 1 s working set {} MB, private {} MB; after 5 s {} MB, {} MB", after_1s.0, after_1s.1, after_5s.0, after_5s.1);
        println!("peak overall: working set {} MB, private {} MB", peak_ws.load(SeqCst), peak_private.load(SeqCst));
    }
}

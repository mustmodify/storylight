//! The shell's end of the message bus (`storylight_bus`).
//!
//! The bus core is a pure Rust transport (broadcasts and requests) that knows nothing
//! about Tauri or the UI. This module is the seam that (a) forwards backend
//! messages out to the JS UI so the frontend can subscribe, (b) lets the JS UI
//! publish back in, and (c) installs the process's long-lived backend
//! subscribers. Everything Tauri-specific about the bus lives here and only
//! here.
//!
//! ## The two directions
//!
//! - **Backend → frontend.** A Rust subscriber (installed in [`init`]) listens
//!   for every *backend-origin* message and re-emits it to the webview as a
//!   single Tauri event, `bus://message`. `ui/bus.js` listens for that one
//!   event and fans it out to JS topic-subscribers. Frontend-origin messages
//!   are **not** forwarded — they already exist in the JS world, so echoing them
//!   back would loop.
//! - **Frontend → backend.** The [`bus_publish`] command injects a
//!   *frontend-origin* message into the bus, where Rust subscribers (and, later,
//!   backend reactors) see it. This is what makes the bus genuinely two-way and
//!   not just a backend→UI event pipe.
//!
//! The Rust bridge subscriber is itself a real backend subscriber doing real
//! work (it reacts to each message by emitting to the UI), so it doubles as the
//! proof that backend code receives bus messages — the same guarantee the JS
//! side gets.

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use storylight_bus::{bus, Filter, Message, Origin, Subscription};
use tauri::Emitter;

use crate::applog;

/// The Tauri event the backend→frontend bridge emits on. `ui/bus.js` is the sole
/// listener; it re-dispatches to JS topic-subscribers. One event name for the
/// whole bus keeps the webview from growing a listener per topic. Its payload is an array of messages, in the
/// order they were published (a lone message object is still understood, for the older callers).
const BRIDGE_EVENT: &str = "bus://message";

/// The bridge sends to the window at most once per this (one frame, #761): whatever is waiting then goes as one emit.
const BRIDGE_MIN_GAP: Duration = Duration::from_millis(16);

/// Facts that replace each other: of these topics a batch keeps only the newest (#761). Everything else, and above all every
/// reply (`<topic>/done`, `<topic>/failed`), is kept and goes in order.
const REPLACEABLE: &[&str] = &["health/sample", "bus/warning"];

/// The messages waiting to go to the window (#761). The bus's one dispatcher thread calls the bridge subscriber for every
/// message; `app.emit` waits while the window is busy, and every later message for every subscriber waited behind it (a
/// `ui.log.add` took 3.6 s on 2026-10-11 and a flag's reply waited 2.8 s for it). So the subscriber only pushes here and
/// returns at once, and a thread of its own sends what is waiting, as one emit, at most once per frame.
pub struct Outbox {
    queue: Mutex<Vec<Message>>,
    wake: Condvar,
    /// How many messages are waiting here for the window (#765).
    line: Arc<storylight_bus::Gauge>,
}

impl Outbox {
    pub fn new() -> Arc<Outbox> {
        Arc::new(Outbox { queue: Mutex::new(Vec::new()), wake: Condvar::new(), line: Arc::new(storylight_bus::Gauge::default()) })
    }

    /// The gauge of how many messages are waiting here, for the bus to report with its own queues.
    pub fn line(&self) -> Arc<storylight_bus::Gauge> {
        self.line.clone()
    }

    /// Queue `m` for the window and return at once.
    pub fn push(&self, m: Message) {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        q.push(m);
        self.line.join();
        drop(q);
        self.wake.notify_one();
    }

    /// Everything waiting, in order; waits up to `wait` for something to be there (an empty list when nothing came).
    fn take_for(&self, wait: Duration) -> Vec<Message> {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        if q.is_empty() {
            q = self.wake.wait_timeout(q, wait).unwrap_or_else(|p| p.into_inner()).0;
        }
        let taken = std::mem::take(&mut *q);
        for _ in 0..taken.len() {
            self.line.leave();
        }
        taken
    }

    /// Everything waiting, in order; waits for something to be there.
    fn take(&self) -> Vec<Message> {
        let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        while q.is_empty() {
            q = self.wake.wait(q).unwrap_or_else(|p| p.into_inner());
        }
        let taken = std::mem::take(&mut *q);
        for _ in 0..taken.len() {
            self.line.leave();
        }
        taken
    }
}

/// Facts that replace each other PER FOLDER (#168): of these a batch keeps only the newest for each `path`. Safe only because a
/// `stacking/partial` is a whole snapshot of the stacks so far and a `stacking/progress` a whole count, so the newest says all the
/// older ones said. If either ever becomes a delta, it must come off this list. `stacking/phase`, `done`, `failed` and `alive` are
/// never dropped or merged.
const REPLACEABLE_PER_FOLDER: &[&str] = &["stacking/partial", "stacking/progress", "stacking/merged"];

/// What a replaceable fact is replaced by: the same key. The topic alone, or for the per-folder ones the topic and the folder.
fn replace_key(m: &Message) -> Option<String> {
    if m.topic == "task/progress" {
        // a chore's progress: the latest of each task says it all (#945)
        Some(format!("task/progress|{}", m.payload.get("id").map(|v| v.to_string()).unwrap_or_default()))
    } else if REPLACEABLE.contains(&m.topic.as_str()) {
        Some(m.topic.clone())
    } else if REPLACEABLE_PER_FOLDER.contains(&m.topic.as_str()) {
        Some(format!("{}|{}", m.topic, m.payload.get("path").and_then(Value::as_str).unwrap_or("")))
    } else {
        None
    }
}

/// A batch for the window: the messages in order, with the older of each replaceable fact dropped. A reply is never dropped.
pub fn coalesce(batch: Vec<Message>) -> Vec<Message> {
    let keys: Vec<Option<String>> = batch.iter().map(replace_key).collect();
    let mut newest: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, k) in keys.iter().enumerate() {
        if let Some(k) = k {
            newest.insert(k.as_str(), i);
        }
    }
    let keep: Vec<bool> = keys.iter().enumerate().map(|(i, k)| k.as_ref().map_or(true, |k| newest.get(k.as_str()) == Some(&i))).collect();
    batch.into_iter().zip(keep).filter_map(|(m, k)| k.then_some(m)).collect()
}

// ---- the page's heartbeat (#945) ------------------------------------------------------------------------------------------------------------
// JW's window hung for six minutes on 2026-11-15 ("the page did not answer the close in time") while the backend, fine, kept sending it thousands of
// messages. The page says it is alive once a second (`ui.heartbeat`, answered by `bus_publish` without a bus message of its own); when it has not for
// PAGE_STALE_MS the bridge HOLDS what it would send (the replaceable facts still replacing each other, the oldest progress and the like dropped past
// HELD_MAX) and sends it all when the page answers again, or after HOLD_MAX_S anyway. Until the first heartbeat (a page that is still loading) nothing is held.
const PAGE_STALE_MS: u64 = 2000;
const HOLD_MAX_S: u64 = 60;
const HELD_MAX: usize = 4000;
/// The messages the window can lose without losing any fact: the next one of each says it again.
const DROPPABLE: &[&str] = &["task/progress", "rendered/ready", "health/sample", "bus/warning", "job.throttle.waiting", "job.throttle.started"];
static LAST_BEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); // ms since the process's start + 1; 0 = none yet
fn start_instant() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}
/// The page is alive (called by `bus_publish` for `ui.heartbeat`).
pub fn page_beat() {
    LAST_BEAT.store(start_instant().elapsed().as_millis() as u64 + 1, std::sync::atomic::Ordering::Relaxed);
}
/// Milliseconds since the page last said it was alive; `None` before its first heartbeat.
pub(crate) fn page_silent_ms() -> Option<u64> {
    match LAST_BEAT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        t => Some((start_instant().elapsed().as_millis() as u64 + 1).saturating_sub(t)),
    }
}
/// Pure: `batch` kept to at most `max` messages by dropping the oldest of the droppable ones first (never a reply, a done, a partial result).
pub fn cap_held(batch: Vec<Message>, max: usize) -> Vec<Message> {
    if batch.len() <= max {
        return batch;
    }
    let mut over = batch.len() - max;
    batch
        .into_iter()
        .filter(|m| {
            if over > 0 && DROPPABLE.contains(&m.topic.as_str()) {
                over -= 1;
                false
            } else {
                true
            }
        })
        .collect()
}

/// Hold `batch` while the page is silent (`silent()` is more than [`PAGE_STALE_MS`]): after each `nap` take what the outbox gathered, coalesce it and cap it,
/// until the page answers or `max_naps` naps have passed. Returns the batch to send, the most messages it held at once and the naps taken.
fn hold_while_silent(mut batch: Vec<Message>, outbox: &Outbox, silent: impl Fn() -> Option<u64>, nap: impl Fn(), max_naps: usize) -> (Vec<Message>, usize, usize) {
    let mut peak = batch.len();
    let mut naps = 0;
    while silent().is_some_and(|s| s > PAGE_STALE_MS) && naps < max_naps {
        nap();
        naps += 1;
        batch.append(&mut outbox.queue.lock().unwrap_or_else(|p| p.into_inner()));
        batch = cap_held(coalesce(batch), HELD_MAX);
        peak = peak.max(batch.len());
    }
    (batch, peak, naps)
}

/// What the bus carries, counted in memory and said once a second (#961, docs/design/messaging-review.md A5). One line per message was most of
/// a 6.7 MB log on 2026-11-15 (818 slow log writes, and still no rate anyone could read). The counting subscriber takes a short lock of its own
/// that only the once-a-second reader shares (a swap, not a walk); nothing else waits on it, and no message is logged on the dispatcher unless
/// the dev setting asks for each one.
#[derive(Default)]
pub struct BusCounter {
    /// Messages since the last line, by topic: [backend origin, frontend origin].
    maps: Mutex<[std::collections::HashMap<String, u64>; 2]>,
    /// Messages the bridge sent to the window since the last line.
    to_window: std::sync::atomic::AtomicU64,
    /// Say every message as its own log line too (the dev setting; off by default).
    log_each: std::sync::atomic::AtomicBool,
}

/// The messages and the counters of one second, taken from a [`BusCounter`].
pub type Taken = ([std::collections::HashMap<String, u64>; 2], u64);

impl BusCounter {
    /// Count one message. Returns its own log line when the dev setting asks for each message.
    pub fn note(&self, m: &Message) -> Option<String> {
        let slot = if m.origin == Origin::Backend { 0 } else { 1 };
        {
            let mut maps = self.maps.lock().unwrap_or_else(|p| p.into_inner());
            // an existing topic is counted without a new String; one is made only the first time a topic is seen
            match maps[slot].get_mut(m.topic.as_str()) {
                Some(n) => *n += 1,
                None => {
                    maps[slot].insert(m.topic.clone(), 1);
                }
            }
        }
        if self.log_each.load(std::sync::atomic::Ordering::Relaxed) {
            let from = if m.origin == Origin::Backend { "backend" } else { "frontend" };
            return Some(format!("bus {from} · {}", m.topic));
        }
        None
    }
    /// The bridge sent `n` messages to the window.
    pub fn sent_to_window(&self, n: usize) {
        self.to_window.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn set_log_each(&self, on: bool) {
        self.log_each.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    /// Take what was counted since the last call, leaving it empty.
    pub fn take(&self) -> Taken {
        (std::mem::take(&mut *self.maps.lock().unwrap_or_else(|p| p.into_inner())), self.to_window.swap(0, std::sync::atomic::Ordering::Relaxed))
    }
}

/// The once-a-second line for what was taken, or `None` when no message went by. `dropped` and `slow` are the bus's counts since the last line,
/// `queue_max` the deepest any queue got in that second.
pub fn count_line(taken: &Taken, dropped: u64, slow: u64, queue_max: usize) -> Option<String> {
    let (maps, to_window) = taken;
    let total: u64 = maps.iter().flat_map(|m| m.values()).sum();
    if total == 0 {
        return None;
    }
    // a frontend-origin topic is told apart by a "ui:" in front of it
    let mut all: Vec<(String, u64)> = maps[0].iter().map(|(t, n)| (t.clone(), *n)).chain(maps[1].iter().map(|(t, n)| (format!("ui:{t}"), *n))).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top: Vec<String> = all.iter().take(8).map(|(t, n)| format!("{t} {n}")).collect();
    let others = all.len().saturating_sub(8);
    let more = if others > 0 { format!(" (+{others} other topics, {total} total)") } else { format!(" ({total} total)") };
    Some(format!("bus 1s: {}{more} | to window {to_window} | dropped {dropped} | slow subs {slow} | queue max {queue_max}", top.join(", ")))
}

/// The ticker: once per `every`, takes the counts and writes the line when something moved. `stats` reads the bus's cumulative (dropped, slow callbacks)
/// and the deepest queue of the interval; the line carries the change since the last one.
pub fn spawn_counter_ticker(counter: Arc<BusCounter>, every: Duration, stats: impl Fn() -> (u64, u64, usize) + Send + 'static, write: impl Fn(&str) + Send + 'static) {
    let spawned = crate::spawn::spawn_named("storylight-bus-counts", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
        let (mut last_dropped, mut last_slow) = (0u64, 0u64);
        loop {
            std::thread::sleep(every);
            let taken = counter.take();
            let (dropped, slow, queue_max) = stats();
            let line = count_line(&taken, dropped.saturating_sub(last_dropped), slow.saturating_sub(last_slow), queue_max);
            (last_dropped, last_slow) = (dropped, slow);
            if let Some(line) = line {
                write(&line);
            }
        }
    });
    if let Err(e) = spawned {
        applog::warn("bus", &format!("the bus count ticker could not start: {e}"));
    }
}

/// The process's counter.
pub fn counter() -> &'static Arc<BusCounter> {
    static COUNTER: OnceLock<Arc<BusCounter>> = OnceLock::new();
    COUNTER.get_or_init(Arc::default)
}

/// The chores' traffic (a sweep's task starts, progress and ends, its drawn pictures, the health samples, the throttle's flips) goes to the page in buckets,
/// one per CHORE_BUCKET, not message by message (JW 2026-11-21, #945: "both of those should accept messages in buckets"); a reply or anything else goes at once.
const CHORE_BUCKET: Duration = Duration::from_millis(250);
const CHORE_TOPICS: &[&str] = &["task/progress", "task/started", "task/done", "task/error", "rendered/ready", "health/sample", "job.throttle.waiting", "job.throttle.started"];

/// The chore messages waiting for their bucket.
#[derive(Default)]
struct ChoreBucket {
    held: Vec<Message>,
    since: Option<Instant>,
}

impl ChoreBucket {
    /// `incoming` in: what goes to the page now out: the urgent messages, and the chore bucket when it is due (`now` - the first held one >= CHORE_BUCKET).
    fn sift(&mut self, incoming: Vec<Message>, now: Instant) -> Vec<Message> {
        let (chore, mut out): (Vec<Message>, Vec<Message>) = incoming.into_iter().partition(|m| CHORE_TOPICS.contains(&m.topic.as_str()));
        if !chore.is_empty() {
            self.since.get_or_insert(now);
            self.held.extend(chore);
            self.held = cap_held(coalesce(std::mem::take(&mut self.held)), HELD_MAX);
        }
        if self.since.is_some_and(|t| now.duration_since(t) >= CHORE_BUCKET) {
            out.append(&mut self.held);
            self.since = None;
        }
        out
    }
    /// How long until the bucket is due; `None` when nothing is held.
    fn due_in(&self, now: Instant) -> Option<Duration> {
        self.since.map(|t| CHORE_BUCKET.saturating_sub(now.duration_since(t)))
    }
}

/// The bridge thread: sends everything waiting to `send` as one batch, at most once per [`BRIDGE_MIN_GAP`]. `send` may block
/// as long as the window is busy; only this thread waits, and what arrives meanwhile goes in the next batch.
pub fn spawn_bridge(outbox: Arc<Outbox>, send: impl Fn(Vec<Message>) + Send + 'static) {
    crate::spawn::spawn_named("storylight-bridge", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
            let mut last: Option<Instant> = None;
            let mut bucket = ChoreBucket::default();
            loop {
                let first = match bucket.due_in(Instant::now()) {
                    None => outbox.take(),
                    Some(wait) => outbox.take_for(wait.max(Duration::from_millis(1))),
                };
                // a frame since the last emit, and whatever else arrives meanwhile goes with it
                if let Some(t) = last {
                    let since = t.elapsed();
                    if since < BRIDGE_MIN_GAP {
                        std::thread::sleep(BRIDGE_MIN_GAP - since);
                    }
                }
                let mut batch = first;
                batch.append(&mut outbox.queue.lock().unwrap_or_else(|p| p.into_inner()));
                let mut batch = bucket.sift(coalesce(batch), Instant::now());
                if batch.is_empty() {
                    continue; // only chore traffic, still filling its bucket
                }
                // the page is not answering: hold, do not pile more on a window that cannot take it (#945)
                if page_silent_ms().is_some_and(|s| s > PAGE_STALE_MS) {
                    let t = Instant::now();
                    let (held, peak, naps) = hold_while_silent(batch, &outbox, page_silent_ms, || std::thread::sleep(Duration::from_millis(250)), HOLD_MAX_S as usize * 4);
                    batch = held;
                    crate::applog::warn("bus", &format!("the page did not answer for {:.1} s: held {} messages (most waiting {peak}, {naps} waits), sent when it did", t.elapsed().as_secs_f64(), batch.len()));
                }
                counter().sent_to_window(batch.len());
                send(batch);
                last = Some(Instant::now());
            }
        })
        .expect("spawn storylight-bridge");
}

/// The process's long-lived subscriptions. A `Subscription` unsubscribes on
/// Drop, so the bridge and the diagnostic firehose must be held for the life of
/// the process; this static is where they live. Set once in [`init`].
static SUBS: OnceLock<Mutex<Vec<Subscription>>> = OnceLock::new();

/// Install the backend bus subscribers. Call once, from `setup`.
pub fn init(app: tauri::AppHandle) {
    // Backend → frontend bridge: forward every backend-origin message to the
    // webview. The subscriber only queues it (the bus's one dispatcher thread must never wait on the window, #761); the
    // bridge thread sends what is waiting, as one emit, at most once per frame.
    let outbox = Outbox::new();
    bus().adopt_gauge("window bridge", outbox.line());
    spawn_bridge(outbox.clone(), move |batch| {
        let _ = app.emit(BRIDGE_EVENT, &batch);
    });
    let bridge = bus().subscribe_named("window bridge", Filter::All, move |m| {
        if m.origin == Origin::Backend {
            outbox.push(m.clone());
        }
    });

    // A diagnostic backend subscriber: a terse, always-on record of bus traffic
    // in the app log, so "what is happening in the system" is visible in the one
    // place we already look when something goes wrong. Messages are milestone-
    // shaped (a scan started, a task finished), never per-frame, so this stays
    // quiet. It is also the standing proof that a Rust subscriber receives every
    // message — the backend half of JW's "both JS and backend subscribers".
    let firehose = bus().subscribe_named("bus counter", Filter::All, |m| {
        if let Some(line) = counter().note(m) {
            applog::proc(&line);
        }
    });

    // once a second: the bus's counts as ONE line (#961); the queue peaks are read and reset here, so each line carries its own second's maximum
    spawn_counter_ticker(
        counter().clone(),
        Duration::from_secs(1),
        || {
            let s = bus().stats();
            (s.dropped, s.slow_callbacks, bus().queue_depths(true).iter().map(|q| q.peak).max().unwrap_or(0))
        },
        applog::proc,
    );
    let _ = SUBS.set(Mutex::new(vec![bridge, firehose]));
}

/// Publish a backend message onto the bus. The tidy call for producer sites in
/// the shell (`crate::bus_bridge::publish("scan/done", json!({ … }))`) — it is
/// non-blocking and reaches the bus global from any thread.
pub fn publish(topic: &str, payload: Value) {
    bus().publish(Message::backend(topic, payload));
}

/// The JS UI publishing a message onto the bus (frontend → backend). Marked
/// `frontend` origin so the bridge does not echo it back to the webview (the JS
/// side already dispatched it locally). Rust subscribers see it like any other
/// message.
///
/// `payload` is optional so `Bus.publish(topic)` with no data works from JS.
#[tauri::command]
pub fn bus_publish(topic: String, payload: Option<Value>) {
    if topic == "ui.heartbeat" {
        page_beat(); // the page's pulse (#945): no bus message of its own
        return;
    }
    bus().publish(Message::frontend(topic, payload.unwrap_or(Value::Null)));
}

/// The JS UI sending a request (`Bus.request`): hand it to its receiver and
/// return at once; nothing waits for the reply (CONTRIBUTING 6b, JW's "direct
/// message and forget"). The receiver's `<topic>/done` or `<topic>/failed`
/// reply, carrying `reply_to` = this id, reaches the UI over the bridge like
/// any backend message, and `Bus.request` settles on it.
///
/// `id` becomes the request's id: the UI mints it so it is listening for the
/// reply before the request exists, and a fast reply can't arrive first. It
/// must be a UUID, because it is stored as the change's message id (history,
/// last_change), which never recurs; anything else is refused, so the UI
/// fails at once rather than waiting on an id that will never be replied to.
/// Deliberately a *synchronous* command — Tauri runs those on one thread in
/// the order the UI sent them, which is what keeps "P then X" on a frame
/// arriving at the receiver as P then X. It only queues the request.
///
/// `initiated_at` and `sent_at` are the UI's stamps for the command (unix
/// seconds with fractions, command timing): the key press or drop that began it,
/// and the moment it called this. Both optional; the bus fills what is missing.
#[tauri::command]
pub fn bus_request(
    topic: String,
    payload: Option<Value>,
    id: String,
    initiated_at: Option<f64>,
    sent_at: Option<f64>,
) -> Result<String, String> {
    if !is_uuid(&id) {
        return Err(format!("bus request {topic}: id {id:?} is not a UUID"));
    }
    let mut msg = Message::frontend(topic, payload.unwrap_or(Value::Null));
    msg.id = id;
    msg.initiated_at = initiated_at;
    msg.sent_at = sent_at;
    bus().request(msg).map_err(|e| e.to_string())
}

/// The 8-4-4-4-12 hex form `crypto.randomUUID()` produces.
fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// [`wait_for`] with a limit that only ends a test that can never pass (a loaded machine takes seconds to schedule a thread).
    fn wait_for_long(what: &str, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(120), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A bus with the bridge wired the way `init` wires it, its sender `send`, and a second subscriber that records when each
    /// message reached it.
    fn rig(send: impl Fn(Vec<Message>) + Send + 'static) -> (storylight_bus::Bus, Arc<Mutex<Vec<(String, Instant)>>>) {
        let (bus, seen, _outbox) = rig_with_outbox(send);
        (bus, seen)
    }

    /// [`rig`], and the outbox too, so a test can wait until what it published has reached it (delivery to a subscriber is not synchronous with
    /// `publish`: a sleep is a guess at that, #890).
    fn rig_with_outbox(send: impl Fn(Vec<Message>) + Send + 'static) -> (storylight_bus::Bus, Arc<Mutex<Vec<(String, Instant)>>>, Arc<Outbox>) {
        let bus = storylight_bus::Bus::new();
        let outbox = Outbox::new();
        spawn_bridge(outbox.clone(), send);
        let to_outbox = outbox.clone();
        let sub = bus.subscribe(Filter::All, move |m| to_outbox.push(m.clone()));
        std::mem::forget(sub);
        let seen: Arc<Mutex<Vec<(String, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let other = bus.subscribe(Filter::All, move |m| log.lock().unwrap().push((m.topic.clone(), Instant::now())));
        std::mem::forget(other);
        (bus, seen, outbox)
    }

    /// #765: the outbox counts the messages waiting for the window, and the count falls to nothing once the bridge takes them.
    #[test]
    fn the_outbox_counts_what_is_waiting_for_the_window() {
        let outbox = Outbox::new();
        let line = outbox.line();
        for i in 0..3 {
            outbox.push(Message::backend(format!("fact/{i}"), Value::Null));
        }
        assert_eq!(line.read(false), (3, 3));
        assert_eq!(outbox.take().len(), 3);
        assert_eq!(line.read(false), (0, 3), "taken: nothing waits, the peak is remembered");
    }

    /// #761 A: a window that is busy does not hold up the other subscribers. Proved by ORDER, with a latch the test holds, not by a time
    /// (#816: a band of 20 ms failed on a loaded machine, 2 of 24 runs). The window's handler blocks on the latch; with it shut, the
    /// other subscriber must hear the next two messages, and the window must have been sent nothing yet. A bridge that was serial again
    /// would make the publishes wait for the latch for ever, so the test gives them a long deadline and fails by name, every time.
    #[test]
    fn a_window_that_blocks_does_not_hold_up_the_other_subscribers() {
        let sent: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let s = sent.clone();
        let latch = Arc::new(Mutex::new(()));
        let held = latch.lock().unwrap(); // the window is busy until this is let go
        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (l, e) = (latch.clone(), entered.clone());
        let (bus, seen) = rig(move |batch| {
            e.store(true, Ordering::SeqCst);
            drop(l.lock().unwrap()); // blocked here until the test lets go
            s.lock().unwrap().push(batch.into_iter().map(|m| m.topic).collect());
        });
        let bus = Arc::new(bus);
        bus.publish(Message::backend("fact/one", Value::Null));
        wait_for_long("the bridge to be inside its blocked send", || entered.load(Ordering::SeqCst));
        let (done, published) = std::sync::mpsc::channel();
        let publisher = {
            let bus = Arc::clone(&bus);
            std::thread::spawn(move || {
                bus.publish(Message::backend("fact/two", Value::Null));
                bus.publish(Message::backend("fact/three/done", Value::Null));
                let _ = done.send(());
            })
        };
        let went = published.recv_timeout(Duration::from_secs(60));
        // a publish returns before the other subscriber's handler has necessarily run (delivery is not synchronous with it), so wait,
        // with the window STILL blocked, until it has heard both: a serial bridge never gets there and the deadline names the failure
        let count_heard = || seen.lock().unwrap().iter().filter(|(t, _)| t == "fact/two" || t == "fact/three/done").count();
        let deadline = Instant::now() + Duration::from_secs(60);
        while count_heard() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let heard = count_heard();
        let window_got = sent.lock().unwrap().concat().len();
        drop(held); // let the window go, whatever the checks found, so no thread is left blocked
        publisher.join().unwrap();
        assert!(went.is_ok(), "publishing waited for the blocked window: the bridge is serial again");
        assert_eq!(heard, 2, "the other subscriber heard both while the window was still blocked");
        assert_eq!(window_got, 0, "the window was still blocked when the other subscriber had them");
        // and the window still gets everything, in order, once it is free
        wait_for_long("the window to be sent all three", || sent.lock().unwrap().concat().len() == 3);
        assert_eq!(sent.lock().unwrap().concat(), ["fact/one", "fact/two", "fact/three/done"]);
    }

    #[test]
    fn fifty_health_samples_in_one_frame_reach_the_window_as_the_newest_and_every_reply_arrives() {
        let sent: Arc<Mutex<Vec<Vec<Message>>>> = Arc::new(Mutex::new(Vec::new()));
        let s = sent.clone();
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap(); // the window is busy until this is let go
        let g = gate.clone();
        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let e = entered.clone();
        let (bus, _seen, outbox) = rig_with_outbox(move |batch| {
            e.store(true, Ordering::SeqCst); // the bridge is in the window send (#890: a signal, not a 40 ms guess)
            drop(g.lock().unwrap());
            s.lock().unwrap().push(batch);
        });
        bus.publish(Message::backend("fact/first", Value::Null)); // held in the blocked send
        wait_for_long("the bridge to be inside its blocked send", || entered.load(Ordering::SeqCst));
        for i in 0..50 {
            bus.publish(Message::backend("health/sample", serde_json::json!({ "n": i })));
            if i % 10 == 0 {
                bus.publish(Message::backend(format!("job{i}/done"), serde_json::json!({ "n": i })));
            }
        }
        // all 55 have reached the outbox (delivery is not synchronous with publish), with the window still blocked; the first is in the send
        wait_for_long("all 55 messages to be waiting for the window", || outbox.line().read(false).0 == 55);
        drop(held);
        wait_for("everything to be sent", || {
            let all: Vec<_> = sent.lock().unwrap().iter().flatten().map(|m| m.topic.clone()).collect();
            all.iter().filter(|t| t.ends_with("/done")).count() == 5 && all.iter().any(|t| t == "health/sample")
        });
        let all: Vec<Message> = sent.lock().unwrap().iter().flatten().cloned().collect();
        let samples: Vec<_> = all.iter().filter(|m| m.topic == "health/sample").collect();
        assert_eq!(samples.len(), 1, "50 samples published in one frame go as one: {}", samples.len());
        assert_eq!(samples[0].payload["n"], 49, "and it is the newest");
        let done: Vec<_> = all.iter().filter(|m| m.topic.ends_with("/done")).map(|m| m.topic.clone()).collect();
        assert_eq!(done, ["job0/done", "job10/done", "job20/done", "job30/done", "job40/done"], "no reply is dropped, and they stay in order");
    }

    #[test]
    fn the_window_is_sent_to_at_most_once_per_frame() {
        let emits = Arc::new(AtomicUsize::new(0));
        let e = emits.clone();
        let (bus, _seen) = rig(move |_| {
            e.fetch_add(1, Ordering::SeqCst);
        });
        let t0 = Instant::now();
        for i in 0..200 {
            bus.publish(Message::backend(format!("fact/{i}"), Value::Null));
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(60));
        let frames = t0.elapsed().as_millis() / 16 + 2;
        assert!(emits.load(Ordering::SeqCst) as u128 <= frames, "{} emits in {:?} ({frames} frames)", emits.load(Ordering::SeqCst), t0.elapsed());
        assert!(emits.load(Ordering::SeqCst) >= 2, "but not one for the whole run");
    }

    #[test]
    fn a_held_batch_is_cut_to_its_cap_from_the_droppable_oldest_and_never_loses_a_result() {
        let m = |t: &str, i: i64| Message::backend(t, serde_json::json!({ "i": i }));
        let mut batch = Vec::new();
        for i in 0..10 {
            batch.push(m("task/progress", i));
            batch.push(m("quality/ranked", i));
        }
        batch.push(m("a/done", 99));
        let out = cap_held(batch.clone(), 15);
        assert_eq!(out.len(), 15);
        assert_eq!(out.iter().filter(|x| x.topic == "quality/ranked").count(), 10, "no score is dropped");
        assert!(out.iter().any(|x| x.topic == "a/done"), "no reply is dropped");
        let progress: Vec<i64> = out.iter().filter(|x| x.topic == "task/progress").map(|x| x.payload["i"].as_i64().unwrap()).collect();
        assert_eq!(progress, vec![6, 7, 8, 9], "the oldest progress went first: {progress:?}");
        assert_eq!(cap_held(batch.clone(), 100).len(), batch.len(), "under the cap nothing goes");
        let all_kept = cap_held(batch, 3);
        assert_eq!(all_kept.iter().filter(|x| x.topic != "task/progress").count(), 11, "only droppable ones go, even past the cap");
    }

    fn counter_with(backend: &[(&str, usize)], frontend: &[(&str, usize)]) -> BusCounter {
        let c = BusCounter::default();
        for (topic, n) in backend {
            (0..*n).for_each(|_| drop(c.note(&Message::backend(*topic, serde_json::Value::Null))));
        }
        for (topic, n) in frontend {
            (0..*n).for_each(|_| drop(c.note(&Message::frontend(*topic, serde_json::Value::Null))));
        }
        c
    }

    /// #961: the bus's traffic is one line a second with the counts, and a quiet second says nothing.
    #[test]
    fn a_busy_second_is_one_line_with_the_counts_and_a_quiet_one_says_nothing() {
        let c = counter_with(&[("quality/ranked", 60), ("task/progress", 30), ("scan/done", 10)], &[("ui/click", 5)]);
        c.sent_to_window(80);
        let line = count_line(&c.take(), 2, 1, 7).expect("a busy second is logged");
        assert!(line.starts_with("bus 1s: quality/ranked 60, task/progress 30, scan/done 10, ui:ui/click 5"), "{line}");
        assert!(line.contains("105 total") && line.contains("to window 80") && line.contains("dropped 2") && line.contains("slow subs 1") && line.contains("queue max 7"), "{line}");
        assert!(count_line(&c.take(), 0, 0, 0).is_none(), "nothing went by: no line");
    }

    /// #961: only the eight busiest topics are named; the rest are counted.
    #[test]
    fn only_the_eight_busiest_topics_are_named() {
        let topics: Vec<(String, usize)> = (0..12).map(|i| (format!("t/{i:02}"), 20 - i)).collect();
        let refs: Vec<(&str, usize)> = topics.iter().map(|(t, n)| (t.as_str(), *n)).collect();
        let line = count_line(&counter_with(&refs, &[]).take(), 0, 0, 0).unwrap();
        assert!(line.contains("t/00 20") && line.contains("t/07 13") && !line.contains("t/08"), "{line}");
        assert!(line.contains("+4 other topics"), "{line}");
    }

    /// #961: through the real bus: 100 messages on 3 topics reach the ticker as ONE line with those counts, and the seconds after it, being quiet,
    /// write nothing.
    #[test]
    fn a_hundred_messages_on_three_topics_are_one_line_and_then_silence() {
        let bus = storylight_bus::Bus::new();
        let c = Arc::new(BusCounter::default());
        let counting = c.clone();
        let _sub = bus.subscribe_named("test counter", Filter::All, move |m| drop(counting.note(m)));
        let lines: Arc<Mutex<Vec<String>>> = Arc::default();
        let out = lines.clone();
        spawn_counter_ticker(c, Duration::from_millis(250), || (0, 0, 0), move |l| out.lock().unwrap().push(l.to_string()));
        for i in 0..100 {
            bus.publish(Message::backend(["a/x", "b/y", "c/z"][i % 3], serde_json::Value::Null));
        }
        std::thread::sleep(Duration::from_millis(900));
        let seen = lines.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one line, then quiet seconds say nothing: {seen:?}");
        assert!(seen[0].contains("a/x 34") && seen[0].contains("b/y 33") && seen[0].contains("c/z 33") && seen[0].contains("100 total"), "{seen:?}");
    }

    /// #961: the per-message line is the dev setting's, off by default.
    #[test]
    fn the_per_message_line_appears_only_with_the_dev_setting_on() {
        let c = BusCounter::default();
        let m = Message::backend("scan/done", serde_json::Value::Null);
        assert_eq!(c.note(&m), None, "off by default");
        c.set_log_each(true);
        assert_eq!(c.note(&m).as_deref(), Some("bus backend · scan/done"));
        c.set_log_each(false);
        assert_eq!(c.note(&m), None);
    }

    #[test]
    fn chore_traffic_goes_in_buckets_and_the_rest_at_once_with_progress_latest_wins_per_task() {
        let m = |t: &str, id: i64| Message::backend(t, serde_json::json!({ "id": id }));
        let mut b = ChoreBucket::default();
        let t0 = Instant::now();
        let out = b.sift(vec![m("task/started", 1), m("task/progress", 1), m("task/progress", 1), m("task/progress", 2), m("a/done", 0)], t0);
        assert_eq!(out.iter().map(|x| x.topic.as_str()).collect::<Vec<_>>(), vec!["a/done"], "a reply goes at once; the chores wait for their bucket");
        assert!(b.due_in(t0).is_some_and(|d| d <= CHORE_BUCKET));
        let out = b.sift(vec![m("task/progress", 1), m("rendered/ready", 7)], t0 + Duration::from_millis(100));
        assert!(out.is_empty(), "still filling");
        let out = b.sift(vec![m("task/done", 1)], t0 + Duration::from_millis(260));
        let topics: Vec<(&str, i64)> = out.iter().map(|x| (x.topic.as_str(), x.payload["id"].as_i64().unwrap())).collect();
        assert_eq!(out.iter().filter(|x| x.topic == "task/progress").count(), 2, "one progress per task, the latest: {topics:?}");
        assert!(out.iter().any(|x| x.topic == "task/started") && out.iter().any(|x| x.topic == "task/done") && out.iter().any(|x| x.topic == "rendered/ready"), "{topics:?}");
        assert!(b.due_in(t0 + Duration::from_millis(260)).is_none(), "the bucket is empty after it went");
    }

    #[test]
    fn a_silent_page_is_held_from_and_gets_everything_once_it_answers() {
        let outbox = Outbox::new();
        let m = |t: &str, i: i64| Message::backend(t, serde_json::json!({ "i": i }));
        let calls = std::cell::Cell::new(0usize);
        // the page is silent for the first three looks, then answers
        let silent = || {
            calls.set(calls.get() + 1);
            Some(if calls.get() <= 3 { 9000 } else { 100 })
        };
        let naps = std::cell::Cell::new(0i64);
        let nap = || {
            naps.set(naps.get() + 1);
            outbox.push(m("health/sample", naps.get())); // replaceable: only the newest survives
            outbox.push(m("quality/ranked", naps.get())); // a result: all survive
        };
        let (out, _peak, n) = hold_while_silent(vec![m("a/done", 0)], &outbox, silent, nap, 100);
        assert_eq!(n, 3, "it waited exactly while the page was silent");
        assert_eq!(out.iter().filter(|x| x.topic == "quality/ranked").count(), 3, "no result is lost");
        assert_eq!(out.iter().filter(|x| x.topic == "health/sample").count(), 1, "the replaceable fact is the newest only");
        assert!(out.iter().any(|x| x.topic == "a/done"));
        // a page that never beat (still loading) is not held at all; a page silent for ever is held at most max_naps
        let (out2, _, n2) = hold_while_silent(vec![m("a/done", 1)], &outbox, || None, || {}, 100);
        assert_eq!((out2.len(), n2), (1, 0));
        let (_, _, n3) = hold_while_silent(vec![m("a/done", 2)], &outbox, || Some(1_000_000), || {}, 7);
        assert_eq!(n3, 7, "the hold has an end");
    }

    #[test]
    fn the_pages_pulse_is_none_until_it_beats_then_counts_the_silence() {
        // (the pulse is process-wide: this test only reads its own beat)
        page_beat();
        assert!(page_silent_ms().is_some_and(|s| s < 1000));
    }

    #[test]
    fn coalesce_keeps_the_newest_of_a_replaceable_fact_and_never_drops_a_reply() {
        let m = |t: &str, n: i64| {
            let mut x = Message::backend(t, serde_json::json!({ "n": n }));
            if t.ends_with("/done") {
                x.reply_to = Some(format!("req{n}"));
            }
            x
        };
        let out = coalesce(vec![m("health/sample", 1), m("a/done", 2), m("health/sample", 3), m("other", 4), m("bus/warning", 5), m("bus/warning", 6), m("a/done", 7)]);
        let got: Vec<_> = out.iter().map(|x| (x.topic.as_str(), x.payload["n"].as_i64().unwrap())).collect();
        assert_eq!(got, [("a/done", 2), ("health/sample", 3), ("other", 4), ("bus/warning", 6), ("a/done", 7)]);
    }

    /// #168: 20 partials for one folder inside one batch reach the window as the last one, another folder's partial is its own,
    /// and a done (or phase, failed, alive) in the same batch still arrives, after it, never merged.
    #[test]
    fn twenty_grouping_partials_for_one_folder_reach_the_window_as_the_last_one_and_the_done_still_follows() {
        let fact = |t: &str, path: &str, n: i64| Message::backend(t, serde_json::json!({ "path": path, "n": n }));
        let mut batch = vec![fact("stacking/phase", "c:/a", 0)];
        for n in 1..=20 {
            batch.push(fact("stacking/partial", "c:/a", n));
            batch.push(fact("stacking/progress", "c:/a", 100 + n));
            if n == 10 {
                batch.push(fact("stacking/partial", "c:/b", 99));
                batch.push(fact("stacking/alive", "c:/a", 50));
            }
        }
        batch.push(fact("stacking/alive", "c:/a", 51));
        batch.push(fact("stacking/done", "c:/a", 200));
        let out = coalesce(batch);
        let got: Vec<_> = out.iter().map(|x| (x.topic.as_str(), x.payload["path"].as_str().unwrap(), x.payload["n"].as_i64().unwrap())).collect();
        assert_eq!(
            got,
            [
                ("stacking/phase", "c:/a", 0),
                ("stacking/partial", "c:/b", 99),
                ("stacking/alive", "c:/a", 50),
                ("stacking/partial", "c:/a", 20),
                ("stacking/progress", "c:/a", 120),
                ("stacking/alive", "c:/a", 51),
                ("stacking/done", "c:/a", 200),
            ]
        );
    }

    #[test]
    fn only_a_uuid_is_an_id() {
        assert!(is_uuid("3f2b8c1e-9a4d-4e6f-8b2a-0c1d2e3f4a5b"));
        assert!(!is_uuid(""));
        assert!(!is_uuid("18f3a2b-4c5d6e7f8")); // the old fallback's shape
        assert!(!is_uuid("3f2b8c1e-9a4d-4e6f-8b2a-0c1d2e3f4a5g"));
        assert!(!is_uuid("3f2b8c1e9a4d-4e6f-8b2a-0c1d2e3f4a5b-"));
    }

    #[test]
    fn a_bad_id_is_refused_not_replaced() {
        let e = bus_request("nobody/listens".into(), None, "not-a-uuid".into(), None, None).unwrap_err();
        assert!(e.contains("not a UUID"), "{e}");
    }
}

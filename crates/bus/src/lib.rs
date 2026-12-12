//! The message bus — Storylight's one transport, with two modes: broadcasts
//! (facts, one-to-many) and requests (work, one receiver and a reply).
//!
//! JW's model (design `task-system.md` §3, "everything is a message"): work and
//! status are expressed as **messages that are published and reacted to**, not
//! as blocking calls that await a return value. A publisher emits a message; any
//! number of subscribers — Rust code *and* the JS UI — react to it. Nobody
//! awaits anybody. User actions are request receivers in
//! `app/src-tauri/src/commands/` (topics listed in `docs/design/messaging.md`);
//! the health gate (§7) is built on top of it.
//!
//! ## What it is, precisely
//!
//! - **Broadcast, one-to-many.** One `publish` reaches every live subscriber
//!   whose topic filter matches. There is no addressing and no reply — a reply
//!   is just another message. (Point-to-point is a request: see below.)
//! - **Alive messages only.** There is no history, no replay, no durability. A
//!   subscriber hears what is published *after* it subscribes and nothing from
//!   before. This is deliberate (design §1/§5/§9: no durable queue — on a crash
//!   nothing is in flight, and the fingerprint cache is the durability that
//!   pays). A message is a live signal, not a stored record.
//! - **Publishing never blocks.** `publish` hands the message to the dispatcher's
//!   channel and returns immediately; a slow subscriber can never stall the
//!   thread that published — principle 1 (the UI/an action must never wait on a
//!   chore). The channel is unbounded, with a counted soft bound for broadcasts:
//!   under a genuine flood `publish` drops the newest broadcast and counts it
//!   (`Bus::stats()`), rather than growing without bound — principle 2 (be a good
//!   neighbour to the machine). Milestone-shaped traffic (a scan started, a task
//!   finished) never comes close; the bound is a safety valve. Requests and their
//!   replies are never dropped.
//! - **One dispatcher thread**, blocked on `recv` when idle (zero CPU — not the
//!   every-2s poll that finding #26 condemns). It owns delivery, so subscriber
//!   callbacks run *off* the publisher's thread: a callback may itself publish
//!   (a reaction is a message) with no risk of re-entrant deadlock, and a slow
//!   callback slows only the bus, never a publisher.
//!
//! ## Using it
//!
//! ```no_run
//! use storylight_bus::{bus, Filter, Message};
//! // Subscribe (hold the returned guard alive; dropping it unsubscribes):
//! let sub = bus().subscribe(Filter::prefix("scan/"), |m| {
//!     eprintln!("{} {}", m.topic, m.payload);
//! });
//! // Publish from anywhere:
//! bus().publish(Message::backend("scan/done", serde_json::json!({ "n": 12 })));
//! # drop(sub);
//! ```
//!
//! The process-wide [`bus()`] is the handle nearly everything uses (mirroring
//! the `tasks`/`metrics` globals in the shell); [`Bus::new`] builds an isolated
//! instance for tests.
//!
//! ## Requests: work that happens by message
//!
//! Broadcast is for *facts* ("12 frames were flagged"). Work that must happen —
//! a change to the user's data — is a **request**: a message sent to the **one
//! receiver** registered for its topic ([`Bus::receive`]). The sender does not
//! call the receiver and does not wait unless it chooses to; the receiver does
//! the work on its own thread and answers with a **reply** message
//! (`<topic>/done` or `<topic>/failed`, `reply_to` = the request's `id`).
//!
//! Requests are held to a stronger contract than broadcast, because losing one
//! loses the user's action:
//! - **Never dropped.** Each receiver has its own unbounded inbox; `request`
//!   only fails if nobody is registered for the topic.
//! - **In order.** One thread per receiver, first in first out, so P then X on
//!   the same frame lands as X.
//! - **Isolated.** A slow receiver backs up only its own inbox, never the
//!   broadcast dispatcher or another receiver.
//! - **Reliable replies to whoever waits.** A sender that wants the answer
//!   ([`Bus::request_with_reply`] / [`Bus::call`]) gets it on a private channel,
//!   not through the lossy broadcast. The reply is *also* broadcast so anyone
//!   watching sees it.
//!
//! Every message carries an `id` (a v4 GUID), so a reply, an undo record or a
//! "last change to this photo" can name exactly which message it was.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{channel, sync_channel, Receiver as ChanReceiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod timing;
pub use timing::{LogEvent, Timed};

/// How far the dispatch queue can back up before `publish` starts dropping
/// (and counting) the newest broadcasts. Replies to requests are never dropped
/// ([`deliver`]); the bound applies to broadcasts only. Sized for a large safety margin
/// over milestone traffic — a message is a scan/task lifecycle event, never
/// per-frame spam (see `tasks.rs`) — so in practice nothing is ever dropped. The
/// bound exists only so a pathological publish storm cannot grow memory without
/// limit (principle 2).
const CHANNEL_BOUND: usize = 4096;

/// A broadcast callback that runs longer than this is counted as slow: every
/// other subscriber waits behind it on the one dispatcher thread, and it is the
/// realistic way the broadcast channel ever backs up enough to drop.
pub const SLOW_CALLBACK: Duration = Duration::from_millis(50);
/// A request handler that runs longer than this is counted as slow. Requests
/// are allowed more (they write the catalog), but only their own inbox waits.
pub const SLOW_REQUEST: Duration = Duration::from_millis(500);

/// What the bus has noticed about its own health, for the health monitor to
/// surface. Counts only grow; a caller compares against its last reading.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BusStats {
    /// Broadcast messages dropped because the dispatch channel was full.
    pub dropped: u64,
    /// Broadcast callbacks that ran longer than [`SLOW_CALLBACK`].
    pub slow_callbacks: u64,
    /// Request handlers that ran longer than [`SLOW_REQUEST`].
    pub slow_requests: u64,
    /// The most recent slow one: its topic and how long it took, in ms.
    pub last_slow: Option<(String, u64)>,
    /// The subscriber that was the most recent slow broadcast callback (#761 A3), by the name it subscribed under.
    pub last_slow_subscriber: Option<String>,
    /// Every subscriber that has run slow: its name, how many slow calls, and the worst, in ms; the one with most slow calls first.
    pub slow_subscribers: Vec<(String, u64, u64)>,
}

/// How many messages are waiting in one queue (the one being handled counts: it is still ahead of whoever joins), and the most
/// there were since the peak was last read (#765). Two atomic operations per message.
#[derive(Default)]
pub struct Gauge {
    depth: AtomicUsize,
    peak: AtomicUsize,
}

impl Gauge {
    /// A message joins the queue: how many were ahead of it.
    pub fn join(&self) -> usize {
        let now = self.depth.fetch_add(1, Relaxed) + 1;
        self.peak.fetch_max(now, Relaxed);
        now - 1
    }

    /// A message is done with the queue.
    pub fn leave(&self) {
        self.depth.fetch_sub(1, Relaxed);
    }

    /// (depth now, peak since the last reset); `reset` starts the peak again from the depth now.
    pub fn read(&self, reset: bool) -> (usize, usize) {
        let depth = self.depth.load(Relaxed);
        let peak = self.peak.load(Relaxed).max(depth);
        if reset {
            self.peak.store(depth, Relaxed);
        }
        (depth, peak)
    }
}

/// One queue's depth, for the health tick and the Efficiency tab (#765).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueueDepth {
    /// `dispatcher`, or `lane:<topics>` for a request lane.
    pub name: String,
    /// Messages waiting now, the one being handled included.
    pub depth: usize,
    /// The most there were since the peaks were last reset.
    pub peak: usize,
}

/// The counters shared between the bus handle, the dispatcher and receivers.
#[derive(Default)]
struct Health {
    dropped: AtomicU64,
    slow_callbacks: AtomicU64,
    slow_requests: AtomicU64,
    last_slow: Mutex<Option<(String, u64)>>,
    last_slow_subscriber: Mutex<Option<String>>,
    /// subscriber name -> (slow calls, worst ms)
    slow_by: Mutex<HashMap<String, (u64, u64)>>,
}

impl Health {
    /// A slow broadcast callback, by whom: the subscriber's name joins the topic the shared slot already names.
    fn note_slow_subscriber(&self, name: &str, took: Duration) {
        if let Ok(mut l) = self.last_slow_subscriber.lock() {
            *l = Some(name.to_string());
        }
        if let Ok(mut m) = self.slow_by.lock() {
            let e = m.entry(name.to_string()).or_insert((0, 0));
            e.0 += 1;
            e.1 = e.1.max(took.as_millis() as u64);
        }
    }

    fn note_slow(&self, counter: &AtomicU64, topic: &str, took: Duration) {
        counter.fetch_add(1, Relaxed);
        if let Ok(mut l) = self.last_slow.lock() {
            *l = Some((topic.to_string(), took.as_millis() as u64));
        }
    }
}

/// Who published a message. The bus itself only carries it; the shell bridge
/// uses it to avoid an echo loop (a `Frontend` message already exists in the JS
/// world, so the bridge must not emit it back to JS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Published by Rust code in the app/CLI process.
    Backend,
    /// Published by the JS UI (arrived over the `bus_publish` command).
    Frontend,
}

/// One message on the bus: a hierarchical `topic`, a free-form JSON `payload`,
/// and where it came from.
///
/// Topics are `/`-delimited and hierarchical — `scan/start`, `scan/done`,
/// `task/started` — so a subscriber can take a whole family with a
/// [`Filter::prefix`] (`"scan/"`) or one exact topic with [`Filter::exact`].
/// Keep a topic stable once anything depends on it: a subscriber that leaves the
/// process (the JS UI) treats the topic string as an API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// This message's own id, a v4 GUID minted at construction. Stable across
    /// restarts in the sense that it never recurs, so it can be persisted (an
    /// undo record, a photo's last change) and still mean one message.
    #[serde(default = "new_id")]
    pub id: String,
    /// For a reply: the `id` of the request it answers. `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    pub topic: String,
    #[serde(default)]
    pub payload: Value,
    pub origin: Origin,
    /// Unix seconds with fractions, stamped by whoever started the command (the
    /// UI on the key press or the drop, an MCP tool, a test). `Bus::request`
    /// fills it in when the sender left it empty. `None` on facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiated_at: Option<f64>,
    /// When the request was handed to the bus (the UI: `invoke("bus_request")`
    /// called). `Bus::request` fills it in when the sender left it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<f64>,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Message {
    /// A message published by Rust code. These are the ones the shell bridge
    /// forwards to the JS UI.
    pub fn backend(topic: impl Into<String>, payload: Value) -> Message {
        Message { id: new_id(), reply_to: None, topic: topic.into(), payload, origin: Origin::Backend, initiated_at: None, sent_at: None }
    }

    /// A message that originated in the JS UI (constructed by the `bus_publish`
    /// command from the shell). The bridge does not echo these back to JS.
    pub fn frontend(topic: impl Into<String>, payload: Value) -> Message {
        Message { id: new_id(), reply_to: None, topic: topic.into(), payload, origin: Origin::Frontend, initiated_at: None, sent_at: None }
    }
}

/// The answer to a request: the receiver's result, `Err` carrying its message.
pub type Reply = Result<Value, String>;

/// Why a request could not be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// No receiver is registered for the topic (or it has shut down).
    NoReceiver(String),
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestError::NoReceiver(t) => write!(f, "nothing receives '{t}' requests"),
        }
    }
}

impl std::error::Error for RequestError {}

/// A sent request whose reply the sender wants. Hold it and [`wait`](Self::wait);
/// dropping it just means nobody is waiting (the reply is still broadcast).
pub struct PendingReply {
    pub id: String,
    rx: ChanReceiver<Reply>,
    pending: Weak<Mutex<HashMap<String, SyncSender<Reply>>>>,
}

impl PendingReply {
    /// Block until the reply arrives or `timeout` passes.
    pub fn wait(self, timeout: Duration) -> Reply {
        let r = self.rx.recv_timeout(timeout);
        if let Some(p) = self.pending.upgrade() {
            if let Ok(mut m) = p.lock() {
                m.remove(&self.id);
            }
        }
        match r {
            Ok(reply) => reply,
            Err(_) => Err(format!("no reply to request {} within {timeout:?}", self.id)),
        }
    }
}

/// A registered request receiver. Drop it to unregister: its inbox closes and
/// its thread exits once the requests already queued are handled.
#[must_use = "dropping the Receiver immediately unregisters it"]
pub struct Receiver {
    topic: String,
    receivers: Weak<Mutex<HashMap<String, Lane>>>,
}

/// A request lane's inbox: its channel, its gauge and its name (#765). The channel carries, with each request, how many were
/// ahead of it when it joined.
#[derive(Clone)]
struct Lane {
    tx: Sender<(Message, usize, Instant)>,
    gauge: Arc<Gauge>,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        if let Some(r) = self.receivers.upgrade() {
            if let Ok(mut m) = r.lock() {
                m.remove(&self.topic);
            }
        }
    }
}

/// Which topics a subscriber wants. Kept a small enum (not an arbitrary closure)
/// so it is cheap to clone, trivial to reason about, and mirrors one-for-one the
/// matching the JS side does on the same topic strings.
#[derive(Debug, Clone)]
pub enum Filter {
    /// Every message.
    All,
    /// Every message whose topic starts with this string (`"scan/"` takes the
    /// whole `scan/*` family).
    Prefix(String),
    /// Exactly this topic.
    Exact(String),
}

impl Filter {
    pub fn prefix(p: impl Into<String>) -> Filter {
        Filter::Prefix(p.into())
    }
    pub fn exact(t: impl Into<String>) -> Filter {
        Filter::Exact(t.into())
    }
    fn matches(&self, topic: &str) -> bool {
        match self {
            Filter::All => true,
            Filter::Prefix(p) => topic.starts_with(p.as_str()),
            Filter::Exact(t) => topic == t.as_str(),
        }
    }
}

/// A registered subscriber: an id (for removal), its topic filter, and its
/// callback. Callbacks run on the dispatcher thread, one at a time.
///
/// The callback is wrapped in its own `Mutex` so that `Sub` is `Sync` — which is
/// what lets an `Arc<Sub>` be shared with the dispatcher thread — *without*
/// forcing the caller's closure to be `Sync`. That distinction matters: a
/// perfectly ordinary subscriber captures an `mpsc::Sender` (which is `Send` but
/// not `Sync`), and it must stay allowed. The per-callback mutex is uncontended
/// in practice (only the dispatcher ever calls it) and never held across
/// anything but the call itself.
struct Sub {
    id: u64,
    /// What the subscriber called itself (`subscribe_named`), for the slow-subscriber stats; "subscriber #N" when it did not.
    name: String,
    filter: Filter,
    cb: Mutex<Box<dyn Fn(&Message) + Send>>,
}

/// A live subscription. Drop it to unsubscribe — nothing is delivered to its
/// callback afterward (a message already in flight to it when it drops may still
/// arrive; alive-only delivery is best-effort by design). Matches the codebase's
/// Drop-as-cleanup idiom (`tasks::Active`).
///
/// Must be kept alive for as long as you want to receive: a dropped (or
/// never-bound) `Subscription` stops delivery. Long-lived subscribers in the
/// shell store it for the life of the process.
#[must_use = "dropping the Subscription immediately unsubscribes; keep it alive to keep receiving"]
pub struct Subscription {
    id: u64,
    subs: Weak<Mutex<Vec<Arc<Sub>>>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(subs) = self.subs.upgrade() {
            if let Ok(mut v) = subs.lock() {
                v.retain(|s| s.id != self.id);
            }
        }
    }
}

/// The bus. Cheap to hold; all real state is shared with the dispatcher thread.
pub struct Bus {
    dispatch: Arc<Dispatch>,
    subs: Arc<Mutex<Vec<Arc<Sub>>>>,
    next_id: AtomicU64,
    health: Arc<Health>,
    /// Request topic → that receiver's inbox. One receiver per topic.
    receivers: Arc<Mutex<HashMap<String, Lane>>>,
    /// Every lane's name and gauge, for [`Bus::queue_depths`].
    lanes: Arc<Mutex<Vec<(Arc<str>, Arc<Gauge>)>>>,
    /// Request id → where to deliver its reply, for senders that wait.
    pending: Arc<Mutex<HashMap<String, SyncSender<Reply>>>>,
    /// Where each finished request's stamps go, if the app installed a sink.
    timed: Arc<Mutex<Option<Arc<dyn Fn(Timed) + Send + Sync>>>>,
    /// How many requests are queued or running, for [`Bus::wait_idle`].
    busy: Arc<Busy>,
}

/// The count of requests sent and not yet answered, and the signal for it reaching zero.
struct Busy {
    n: Mutex<usize>,
    idle: std::sync::Condvar,
}

impl Busy {
    fn add(&self) {
        *self.n.lock().unwrap_or_else(|p| p.into_inner()) += 1;
    }
    fn done(&self) {
        let mut n = self.n.lock().unwrap_or_else(|p| p.into_inner());
        *n = n.saturating_sub(1);
        if *n == 0 {
            self.idle.notify_all();
        }
    }
}

impl Bus {
    /// Build an isolated bus with its own dispatcher thread. The process uses
    /// the shared [`bus()`]; this is for tests that want a clean instance.
    pub fn new() -> Bus {
        let (tx, rx) = channel::<Message>();
        let dispatch = Arc::new(Dispatch { tx, queued: AtomicUsize::new(0), gauge: Gauge::default() });
        let disp_queue = dispatch.clone();
        let subs: Arc<Mutex<Vec<Arc<Sub>>>> = Arc::new(Mutex::new(Vec::new()));
        // The dispatcher: block on the channel (idle = zero CPU), and for each
        // message snapshot the subscriber list, release the lock, then invoke
        // the matching callbacks. Snapshotting-then-releasing is what makes a
        // callback free to subscribe/unsubscribe/publish without deadlocking:
        // it never runs while we hold the subscriber lock, and `publish` touches
        // only the channel. When the last `Bus` drops, `tx` drops, `recv`
        // returns `Err`, and the thread exits.
        let disp_subs = subs.clone();
        let health = Arc::new(Health::default());
        let disp_health = health.clone();
        storylight_threads::spawn_named("storylight-bus", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
                while let Ok(msg) = rx.recv() {
                    disp_queue.queued.fetch_sub(1, Relaxed);
                    // Snapshot the list, then release the lock *before* calling
                    // anyone. This is the whole trick: a callback is free to
                    // subscribe, unsubscribe, or publish, because none of those
                    // touch a lock we are still holding while it runs.
                    let snapshot: Vec<Arc<Sub>> = match disp_subs.lock() {
                        Ok(v) => v.clone(),
                        // The list mutex was poisoned by a panic elsewhere while
                        // holding it (subscribe/unsubscribe only push/retain and
                        // don't call user code, so this is nearly impossible) —
                        // recover the guard and carry on rather than killing the
                        // bus for everyone.
                        Err(p) => p.into_inner().clone(),
                    };
                    for sub in snapshot {
                        if !sub.filter.matches(&msg.topic) {
                            continue;
                        }
                        // A subscriber callback is our own code, but the bus is
                        // shared infrastructure: one buggy subscriber that panics
                        // must not take down delivery for every other subscriber
                        // (the same reasoning that wraps `rawler` decodes). Catch
                        // it here. A callback that panics poisons its own private
                        // mutex, so it is skipped from then on — a panicking
                        // subscriber effectively removes itself, which is the
                        // right failure mode.
                        let t0 = std::time::Instant::now();
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            if let Ok(cb) = sub.cb.lock() {
                                cb(&msg);
                            }
                        }));
                        let took = t0.elapsed();
                        if took > SLOW_CALLBACK {
                            disp_health.note_slow(&disp_health.slow_callbacks, &msg.topic, took);
                            disp_health.note_slow_subscriber(&sub.name, took);
                        }
                    }
                    disp_queue.gauge.leave();
                }
            })
            .expect("spawn storylight-bus dispatcher");
        Bus {
            dispatch,
            subs,
            next_id: AtomicU64::new(1),
            health,
            receivers: Arc::new(Mutex::new(HashMap::new())),
            lanes: Arc::new(Mutex::new(Vec::new())),
            pending: Arc::new(Mutex::new(HashMap::new())),
            timed: Arc::new(Mutex::new(None)),
            busy: Arc::new(Busy { n: Mutex::new(0), idle: std::sync::Condvar::new() }),
        }
    }

    /// Install the sink that hears every finished request's stamps ([`Timed`]),
    /// from the receiver's thread, after the reply has been delivered. It must
    /// be quick (a channel send): the receiver serves its next request after it.
    /// One sink; installing again replaces it.
    pub fn on_timed(&self, sink: impl Fn(Timed) + Send + Sync + 'static) {
        *self.timed.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(sink));
    }

    /// Publish a message. Returns immediately — never blocks the caller. If the
    /// dispatch channel is momentarily full (a flood far past milestone
    /// traffic), the message is dropped and counted; see [`Bus::stats`].
    pub fn publish(&self, msg: Message) {
        broadcast(&self.dispatch, &self.health, msg);
    }

    /// Register the one receiver for request topic `topic`. `handler` runs on
    /// the receiver's own thread, once per request, in the order requests were
    /// sent; its `Ok` value becomes a `<topic>/done` reply and its `Err` a
    /// `<topic>/failed` reply (payload `{ "error": … }`). A handler that panics
    /// answers `failed` and the receiver keeps serving.
    ///
    /// Panics if `topic` already has a receiver: two receivers for one request
    /// would do the work twice, and that is a wiring bug to catch at startup.
    pub fn receive(
        &self,
        topic: impl Into<String>,
        handler: impl FnMut(&Message) -> Reply + Send + 'static,
    ) -> Receiver {
        let topic = topic.into();
        self.receive_lane(&[topic.as_str()], handler).pop().expect("one topic, one receiver")
    }

    /// Register one receiver for several request topics that share a **lane**:
    /// one inbox and one thread, so requests are handled in the order they were
    /// sent whichever topic they name. Use it for changes that must not overtake
    /// each other (a flag, then an undo of it); separate receivers run on separate
    /// threads and could not promise that. `handler` tells the topics apart by
    /// `Message::topic`; each is answered on its own `<topic>/done` or `/failed`.
    /// Returns one [`Receiver`] per topic; drop them to unregister.
    ///
    /// Panics if any topic already has a receiver.
    pub fn receive_lane(
        &self,
        topics: &[&str],
        mut handler: impl FnMut(&Message) -> Reply + Send + 'static,
    ) -> Vec<Receiver> {
        let (inbox_tx, inbox) = channel::<(Message, usize, Instant)>();
        let gauge = Arc::new(Gauge::default());
        let lane_name: Arc<str> = format!("lane:{}", topics.join("+")).into();
        let lane = Lane { tx: inbox_tx, gauge: gauge.clone() };
        {
            let mut m = self.receivers.lock().unwrap_or_else(|p| p.into_inner());
            for topic in topics {
                assert!(!m.contains_key(*topic), "two receivers registered for request topic '{topic}'");
            }
            for topic in topics {
                m.insert((*topic).to_string(), lane.clone());
            }
        }
        drop(lane);
        self.lanes.lock().unwrap_or_else(|p| p.into_inner()).push((lane_name.clone(), gauge.clone()));
        let dispatch = self.dispatch.clone();
        let health = self.health.clone();
        let pending = self.pending.clone();
        let name = topics.join("+");
        let timed = self.timed.clone();
        let busy = self.busy.clone();
        storylight_threads::spawn_named(&format!("storylight-recv:{name}"), storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
                while let Ok((req, ahead, enqueued)) = inbox.recv() {
                    let waited = enqueued.elapsed(); // #1025: in the lane before the handler began
                    let t = req.topic.clone();
                    let received_at = timing::now();
                    let t0 = std::time::Instant::now();
                    // The flight recorder (#763): the handler's own time, named by its topic.
                    let handling = storylight_flight::span(storylight_flight::intern(&t), "handler");
                    let (reply, handler_log_events, size) = timing::scope(|| {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&req)))
                            .unwrap_or_else(|_| Err(format!("the '{t}' receiver panicked")))
                    });
                    drop(handling);
                    let handled_at = timing::now();
                    let took = t0.elapsed();
                    if took > SLOW_REQUEST {
                        health.note_slow(&health.slow_requests, &t, took);
                    }
                    // The waiting sender first (reliable), then everyone (broadcast).
                    let waiter = pending.lock().ok().and_then(|mut m| m.remove(&req.id));
                    if let Some(w) = waiter {
                        let _ = w.try_send(reply.clone());
                    }
                    let ok = reply.is_ok();
                    let (suffix, payload) = match reply {
                        Ok(v) => ("done", v),
                        Err(e) => ("failed", serde_json::json!({ "error": e })),
                    };
                    let mut msg = Message::backend(format!("{t}/{suffix}"), payload);
                    msg.reply_to = Some(req.id.clone());
                    // Never dropped: someone may be listening for exactly this
                    // reply, and nothing follows it (CONTRIBUTING 6b).
                    deliver(&dispatch, msg);
                    let replied_at = timing::now();
                    let sink = timed.lock().unwrap_or_else(|p| p.into_inner()).clone();
                    if let Some(sink) = sink {
                        let mut events = Vec::with_capacity(handler_log_events.len() + 5);
                        if let Some(at) = req.initiated_at {
                            events.push(LogEvent { name: "initiated", at });
                        }
                        if let Some(at) = req.sent_at {
                            events.push(LogEvent { name: "sent", at });
                        }
                        events.push(LogEvent { name: "received", at: received_at });
                        events.extend(handler_log_events);
                        events.push(LogEvent { name: "handled", at: handled_at });
                        events.push(LogEvent { name: "replied", at: replied_at });
                        sink(Timed {
                            id: req.id.clone(),
                            command: t.clone(),
                            origin: req.origin,
                            lane: lane_name.to_string(),
                            ahead,
                            wait_ms: waited.as_millis() as u64,
                            run_ms: took.as_millis() as u64,
                            ok,
                            initiated_at: req.initiated_at.unwrap_or(received_at),
                            size,
                            log_events: events,
                        });
                    }
                    gauge.leave();
                    busy.done();
                }
            })
            .expect("spawn storylight receiver");
        topics
            .iter()
            .map(|t| Receiver { topic: (*t).to_string(), receivers: Arc::downgrade(&self.receivers) })
            .collect()
    }

    /// Send a request to its topic's receiver and return at once with the
    /// request's id. Never dropped (see the module docs). The request is also
    /// broadcast, best-effort, so observers (the log, the bus panel) see it.
    pub fn request(&self, mut msg: Message) -> Result<String, RequestError> {
        // Stamp it here when the sender did not: the request left the sender now,
        // and began no earlier.
        let sent_at = *msg.sent_at.get_or_insert_with(timing::now);
        msg.initiated_at.get_or_insert(sent_at);
        let lane = self
            .receivers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&msg.topic)
            .cloned()
            .ok_or_else(|| RequestError::NoReceiver(msg.topic.clone()))?;
        let id = msg.id.clone();
        let topic = msg.topic.clone();
        self.publish(msg.clone());
        self.busy.add();
        let ahead = lane.gauge.join();
        if lane.tx.send((msg, ahead, Instant::now())).is_err() {
            lane.gauge.leave();
            self.busy.done();
            return Err(RequestError::NoReceiver(topic));
        }
        Ok(id)
    }

    /// Wait until every request sent so far has been handled and answered, or `timeout`
    /// passes. Returns how many are still outstanding: 0 means the receivers have caught
    /// up. The exit calls this so an edit queued a moment before quitting is committed
    /// (#378); the bound keeps a stuck handler from holding the quit. Requests sent while
    /// it waits count too, so it ends only when the lanes are quiet.
    pub fn wait_idle(&self, timeout: Duration) -> usize {
        let n = self.busy.n.lock().unwrap_or_else(|p| p.into_inner());
        let (n, _) = self
            .busy
            .idle
            .wait_timeout_while(n, timeout, |n| *n > 0)
            .unwrap_or_else(|p| p.into_inner());
        *n
    }

    /// Send a request and get a handle to wait for its reply. The waiter is
    /// registered *before* the request is sent, so a fast reply cannot be missed.
    pub fn request_with_reply(&self, msg: Message) -> Result<PendingReply, RequestError> {
        let (tx, rx) = sync_channel::<Reply>(1);
        let id = msg.id.clone();
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(id.clone(), tx);
        if let Err(e) = self.request(msg) {
            self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
            return Err(e);
        }
        Ok(PendingReply { id, rx, pending: Arc::downgrade(&self.pending) })
    }

    /// Send a request and wait for its reply (up to `timeout`). For callers that
    /// are already off the UI thread and need the answer — an MCP tool call.
    pub fn call(&self, msg: Message, timeout: Duration) -> Reply {
        self.request_with_reply(msg).map_err(|e| e.to_string())?.wait(timeout)
    }

    /// Subscribe. `cb` runs on the bus dispatcher thread, once per matching
    /// message, in publish order. Keep it quick and non-blocking — a subscriber
    /// that reacts with real work should *publish* or enqueue, not do the work
    /// inline (design §3). Hold the returned [`Subscription`] alive to keep
    /// receiving.
    pub fn subscribe(
        &self,
        filter: Filter,
        cb: impl Fn(&Message) + Send + 'static,
    ) -> Subscription {
        self.subscribe_named(None::<&'static str>, filter, cb)
    }

    /// [`Bus::subscribe`] under a name, so the bus's slow-subscriber stats say WHO was slow, not only which topic it was slow on
    /// (#761 A3). An unnamed subscriber is called "subscriber #N".
    pub fn subscribe_named(
        &self,
        name: impl Into<Option<&'static str>>,
        filter: Filter,
        cb: impl Fn(&Message) + Send + 'static,
    ) -> Subscription {
        let id = self.next_id.fetch_add(1, Relaxed);
        let name = name.into().map(str::to_string).unwrap_or_else(|| format!("subscriber #{id}"));
        let sub = Arc::new(Sub { id, name, filter, cb: Mutex::new(Box::new(cb)) });
        if let Ok(mut v) = self.subs.lock() {
            v.push(sub);
        }
        Subscription { id, subs: Arc::downgrade(&self.subs) }
    }

    /// Count a queue the bus does not own (the window bridge's outbox, the throttle's waiters) with the bus's own, under `name`, so
    /// [`Bus::queue_depths`] reports it too (#765).
    pub fn adopt_gauge(&self, name: &str, gauge: Arc<Gauge>) {
        self.lanes.lock().unwrap_or_else(|p| p.into_inner()).push((name.into(), gauge));
    }

    /// How many messages are waiting in each queue the bus owns: the dispatcher's, and every request lane's (#765). With `reset`,
    /// each queue's peak starts again from its depth now, so a caller that reads once a second gets the second's maximum.
    pub fn queue_depths(&self, reset: bool) -> Vec<QueueDepth> {
        let (depth, peak) = self.dispatch.gauge.read(reset);
        let mut out = vec![QueueDepth { name: "dispatcher".into(), depth, peak }];
        for (name, gauge) in self.lanes.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            let (depth, peak) = gauge.read(reset);
            out.push(QueueDepth { name: name.to_string(), depth, peak });
        }
        out
    }

    /// A snapshot of the bus's own health counters (drops and slow deliveries).
    pub fn stats(&self) -> BusStats {
        BusStats {
            dropped: self.health.dropped.load(Relaxed),
            slow_callbacks: self.health.slow_callbacks.load(Relaxed),
            slow_requests: self.health.slow_requests.load(Relaxed),
            last_slow: self.health.last_slow.lock().ok().and_then(|l| l.clone()),
            last_slow_subscriber: self.health.last_slow_subscriber.lock().ok().and_then(|l| l.clone()),
            slow_subscribers: {
                let mut v: Vec<(String, u64, u64)> =
                    self.health.slow_by.lock().map(|m| m.iter().map(|(k, (n, w))| (k.clone(), *n, *w)).collect()).unwrap_or_default();
                v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                v
            },
        }
    }
}

/// The dispatcher's queue. Unbounded underneath, so a reply can always be
/// queued without waiting; `queued` is what keeps broadcasts bounded.
struct Dispatch {
    tx: Sender<Message>,
    queued: AtomicUsize,
    /// Messages waiting for the dispatcher, the one being delivered included (#765).
    gauge: Gauge,
}

/// Hand one broadcast to the dispatcher, dropping and counting it when
/// [`CHANNEL_BOUND`] messages are already waiting. Never blocks.
fn broadcast(d: &Dispatch, health: &Health, msg: Message) {
    if d.queued.load(Relaxed) >= CHANNEL_BOUND {
        health.dropped.fetch_add(1, Relaxed);
        return;
    }
    d.queued.fetch_add(1, Relaxed);
    d.gauge.join();
    if d.tx.send(msg).is_err() {
        d.queued.fetch_sub(1, Relaxed);
        d.gauge.leave();
        health.dropped.fetch_add(1, Relaxed);
    }
}

/// Hand a reply to the dispatcher whatever the backlog: never dropped, never
/// waits (the queue is unbounded; replies are one per request, so they can't
/// flood it).
fn deliver(d: &Dispatch, msg: Message) {
    d.queued.fetch_add(1, Relaxed);
    d.gauge.join();
    if d.tx.send(msg).is_err() {
        d.queued.fetch_sub(1, Relaxed);
        d.gauge.leave();
    }
}

impl Default for Bus {
    fn default() -> Bus {
        Bus::new()
    }
}

/// The process-wide bus. Lazily built on first use, then shared for the life of
/// the process — its dispatcher thread and subscriptions live forever, which is
/// why long-lived subscribers can leak their `Subscription` (or store it in a
/// static) without concern. Publishers everywhere reach the bus through this,
/// exactly as they reach the task registry and metrics through their globals.
pub fn bus() -> &'static Bus {
    static BUS: OnceLock<Bus> = OnceLock::new();
    BUS.get_or_init(Bus::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::Duration;

    /// Delivery is asynchronous (a dispatcher thread), so tests hand each
    /// received message back over a channel and wait a bounded time. A real
    /// delivery arrives in well under this; a timeout means it never came.
    const WAIT: Duration = Duration::from_secs(2);

    /// #765: the dispatcher's line is counted. A subscriber that blocks leaves the facts piling up behind it (the one being delivered
    /// counts, the 99 behind it wait), and the line drains to nothing when it lets go.
    #[test]
    fn the_dispatchers_depth_rises_while_a_subscriber_blocks_and_drains_to_zero() {
        let bus = Bus::new();
        let (gate_tx, gate_rx) = channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        let (done_tx, done_rx) = channel::<()>();
        let done_tx = Mutex::new(done_tx);
        let first = std::sync::atomic::AtomicBool::new(true);
        let _sub = bus.subscribe(Filter::All, move |_| {
            if first.swap(false, Relaxed) {
                let _ = gate_rx.lock().unwrap().recv(); // the first message holds the dispatcher until released
            }
            let _ = done_tx.lock().unwrap().send(());
        });
        for _ in 0..100 {
            bus.publish(Message::backend("fact/x", Value::Null));
        }
        let depth = |bus: &Bus| bus.queue_depths(false).into_iter().find(|q| q.name == "dispatcher").unwrap();
        assert_eq!(depth(&bus).depth, 100, "100 facts, one held in the subscriber and 99 behind it");
        assert_eq!(depth(&bus).peak, 100);
        gate_tx.send(()).unwrap();
        for _ in 0..100 {
            done_rx.recv_timeout(WAIT).expect("every fact is delivered");
        }
        let mut now = depth(&bus);
        for _ in 0..200 {
            if now.depth == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            now = depth(&bus);
        }
        assert_eq!(now.depth, 0, "drained");
        assert_eq!(now.peak, 100, "the peak is remembered until it is reset");
        assert_eq!(bus.queue_depths(true).iter().find(|q| q.name == "dispatcher").unwrap().peak, 100);
        assert_eq!(depth(&bus).peak, 0, "reset: the peak starts again from the depth now");
    }

    /// #765: a request records how many were ahead of it in its lane. Behind three others it is fourth in line (ahead = 3), and the
    /// lane's depth is back to 0 when they are all answered.
    #[test]
    fn a_request_behind_three_others_is_fourth_in_line() {
        let bus = Bus::new();
        let (gate_tx, gate_rx) = channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        let first = std::sync::atomic::AtomicBool::new(true);
        let _r = bus.receive("line/do", move |_| {
            if first.swap(false, Relaxed) {
                let _ = gate_rx.lock().unwrap().recv();
            }
            Ok(Value::Null)
        });
        let (tx, rx) = channel::<Timed>();
        let tx = Mutex::new(tx);
        bus.on_timed(move |t| {
            let _ = tx.lock().unwrap().send(t);
        });
        for _ in 0..4 {
            bus.request(Message::backend("line/do", Value::Null)).unwrap();
        }
        let lane = |bus: &Bus| bus.queue_depths(false).into_iter().find(|q| q.name == "lane:line/do").unwrap();
        assert_eq!(lane(&bus).depth, 4, "one being handled and three waiting");
        gate_tx.send(()).unwrap();
        let timed: Vec<Timed> = (0..4).map(|_| rx.recv_timeout(WAIT).expect("answered")).collect();
        let aheads: Vec<usize> = timed.iter().map(|t| t.ahead).collect();
        assert_eq!(aheads, vec![0, 1, 2, 3], "the fourth request had three ahead of it");
        assert!(timed.iter().all(|t| t.lane == "lane:line/do"));
        assert_eq!(bus.wait_idle(WAIT), 0);
        assert_eq!(lane(&bus).depth, 0, "idle: the lane's line is empty");
    }

    /// #1025: a request reports how long it waited in its lane and how long its handler ran. The second of two requests waits for the first.
    #[test]
    fn a_request_reports_its_wait_in_the_lane_and_its_run() {
        let bus = Bus::new();
        let _r = bus.receive("slowlane/do", |_| {
            std::thread::sleep(Duration::from_millis(150));
            Ok(Value::Null)
        });
        let (tx, rx) = channel::<Timed>();
        let tx = Mutex::new(tx);
        bus.on_timed(move |t| {
            let _ = tx.lock().unwrap().send(t);
        });
        bus.request(Message::backend("slowlane/do", Value::Null)).unwrap();
        bus.request(Message::backend("slowlane/do", Value::Null)).unwrap();
        let first = rx.recv_timeout(WAIT).expect("answered");
        let second = rx.recv_timeout(WAIT).expect("answered");
        assert!(first.wait_ms < 100, "the first waited for nobody: {}", first.wait_ms);
        assert!(first.run_ms >= 150, "it ran 150 ms: {}", first.run_ms);
        assert!(second.wait_ms >= 100, "the second waited for the first: {}", second.wait_ms);
    }

    /// #765: an idle bus reports every line empty.
    #[test]
    fn an_idle_bus_has_every_queue_at_zero() {
        let bus = Bus::new();
        let _r = bus.receive("idle/do", |_| Ok(Value::Null));
        let q = bus.queue_depths(false);
        assert_eq!(q.len(), 2, "the dispatcher and the one lane: {q:?}");
        assert!(q.iter().all(|q| q.depth == 0 && q.peak == 0), "{q:?}");
    }

    #[test]
    fn delivers_to_a_subscriber() {
        let bus = Bus::new();
        let (tx, rx) = channel::<String>();
        let _sub = bus.subscribe(Filter::All, move |m| {
            let _ = tx.send(m.topic.clone());
        });
        bus.publish(Message::backend("scan/done", Value::Null));
        assert_eq!(rx.recv_timeout(WAIT).as_deref(), Ok("scan/done"));
    }

    #[test]
    fn prefix_and_exact_filters() {
        let bus = Bus::new();
        let (tx, rx) = channel::<String>();
        let _p = bus.subscribe(Filter::prefix("scan/"), {
            let tx = tx.clone();
            move |m| { let _ = tx.send(format!("prefix:{}", m.topic)); }
        });
        let (etx, erx) = channel::<String>();
        let _e = bus.subscribe(Filter::exact("task/done"), move |m| {
            let _ = etx.send(format!("exact:{}", m.topic));
        });

        bus.publish(Message::backend("scan/start", Value::Null));
        bus.publish(Message::backend("task/done", Value::Null));

        // The prefix subscriber hears scan/start but not task/done.
        assert_eq!(rx.recv_timeout(WAIT).as_deref(), Ok("prefix:scan/start"));
        assert_eq!(rx.recv_timeout(WAIT), Err(RecvTimeoutError::Timeout));
        // The exact subscriber hears task/done only.
        assert_eq!(erx.recv_timeout(WAIT).as_deref(), Ok("exact:task/done"));
    }

    #[test]
    fn dropping_the_subscription_unsubscribes() {
        let bus = Bus::new();
        let (tx, rx) = channel::<String>();
        // Keep a spare sender alive so the channel stays connected after the
        // subscription (which owns its own clone) is dropped — otherwise `recv`
        // reports `Disconnected` and we can't distinguish it from a real
        // delivery miss. With this alive, "nothing delivered" shows up as a
        // clean `Timeout`.
        let _keep = tx.clone();
        let sub = bus.subscribe(Filter::All, move |m| {
            let _ = tx.send(m.topic.clone());
        });
        drop(sub);
        bus.publish(Message::backend("scan/done", Value::Null));
        // Nothing should arrive — the only subscriber is gone.
        assert_eq!(rx.recv_timeout(Duration::from_millis(300)), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn many_subscribers_all_receive() {
        let bus = Bus::new();
        let (tx, rx) = channel::<u32>();
        let mut subs = Vec::new();
        for i in 0..5u32 {
            let tx = tx.clone();
            subs.push(bus.subscribe(Filter::All, move |_m| {
                let _ = tx.send(i);
            }));
        }
        drop(tx); // so the count below terminates
        bus.publish(Message::backend("x", Value::Null));
        let mut got = std::collections::HashSet::new();
        while let Ok(i) = rx.recv_timeout(WAIT) {
            got.insert(i);
            if got.len() == 5 {
                break;
            }
        }
        assert_eq!(got.len(), 5, "every subscriber should have received the message");
    }

    #[test]
    fn a_callback_may_publish_without_deadlock() {
        // A reaction is just another message. The subscriber for `ping` reacts by
        // publishing `pong`; a second subscriber must receive `pong`. If publish
        // from inside a callback could deadlock, this test would hang.
        let bus = Arc::new(Bus::new());
        let bus2 = bus.clone();
        let _reactor = bus.subscribe(Filter::exact("ping"), move |_m| {
            bus2.publish(Message::backend("pong", Value::Null));
        });
        let (tx, rx) = channel::<String>();
        let _listener = bus.subscribe(Filter::exact("pong"), move |m| {
            let _ = tx.send(m.topic.clone());
        });
        bus.publish(Message::backend("ping", Value::Null));
        assert_eq!(rx.recv_timeout(WAIT).as_deref(), Ok("pong"));
    }

    #[test]
    fn a_callback_may_resubscribe_without_deadlock() {
        // Subscribing from within a callback takes the subscriber lock — which the
        // dispatcher must not be holding while it calls us, or this deadlocks.
        let bus = Arc::new(Bus::new());
        let bus2 = bus.clone();
        let (tx, rx) = channel::<String>();
        let held = Arc::new(Mutex::new(Vec::<Subscription>::new()));
        let held2 = held.clone();
        let _s = bus.subscribe(Filter::exact("go"), move |_m| {
            let tx = tx.clone();
            let s = bus2.subscribe(Filter::exact("later"), move |m| {
                let _ = tx.send(m.topic.clone());
            });
            held2.lock().unwrap().push(s);
        });
        bus.publish(Message::backend("go", Value::Null));
        // Give the late subscription time to register, then exercise it.
        std::thread::sleep(Duration::from_millis(100));
        bus.publish(Message::backend("later", Value::Null));
        assert_eq!(rx.recv_timeout(WAIT).as_deref(), Ok("later"));
    }

    #[test]
    fn message_round_trips_through_json() {
        let m = Message::backend("scan/done", serde_json::json!({ "n": 12, "name": "Safari" }));
        let s = serde_json::to_string(&m).unwrap();
        let back: Message = serde_json::from_str(&s).unwrap();
        assert_eq!(back.topic, "scan/done");
        assert_eq!(back.origin, Origin::Backend);
        assert_eq!(back.payload["n"], 12);
        // Origin serializes lowercase for the JS side.
        assert!(s.contains("\"origin\":\"backend\""));
    }

    #[test]
    fn every_message_has_a_unique_id() {
        let a = Message::backend("x", Value::Null);
        let b = Message::backend("x", Value::Null);
        assert_ne!(a.id, b.id);
        assert!(uuid::Uuid::parse_str(&a.id).is_ok());
        // An id survives JSON, and a message without one (older JS) gets one.
        let back: Message = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(back.id, a.id);
        let bare: Message = serde_json::from_str(r#"{"topic":"t","origin":"frontend"}"#).unwrap();
        assert!(!bare.id.is_empty());
    }

    #[test]
    fn call_gets_the_receivers_reply() {
        let bus = Bus::new();
        let _r = bus.receive("math/double", |m| Ok(serde_json::json!(m.payload.as_i64().unwrap() * 2)));
        let reply = bus.call(Message::backend("math/double", serde_json::json!(21)), WAIT);
        assert_eq!(reply, Ok(serde_json::json!(42)));
    }

    #[test]
    fn a_failed_request_replies_failed_and_is_broadcast() {
        let bus = Bus::new();
        let (tx, rx) = channel::<(String, Option<String>)>();
        let _s = bus.subscribe(Filter::prefix("thing/"), move |m| {
            let _ = tx.send((m.topic.clone(), m.reply_to.clone()));
        });
        let _r = bus.receive("thing/do", |_m| Err("nope".into()));
        let pending = bus.request_with_reply(Message::backend("thing/do", Value::Null)).unwrap();
        let id = pending.id.clone();
        assert_eq!(pending.wait(WAIT), Err("nope".into()));
        // Observers see the request itself, then the failed reply naming it.
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), ("thing/do".into(), None));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), ("thing/do/failed".into(), Some(id)));
    }

    /// #763: with the flight recorder on, a request's handler is a span named by its topic, as long as the handler took.
    #[test]
    fn a_handler_is_a_flight_recorder_span_named_by_its_topic() {
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let from = storylight_flight::now_us();
        let bus = Bus::new();
        let _r = bus.receive("flightspan/do", |_m| {
            std::thread::sleep(Duration::from_millis(25));
            Ok(Value::Null)
        });
        let pending = bus.request_with_reply(Message::backend("flightspan/do", Value::Null)).unwrap();
        assert_eq!(pending.wait(WAIT), Ok(Value::Null));
        let span = storylight_flight::between(from, storylight_flight::now_us()).into_iter().find(|s| s.name == "flightspan/do").expect("the handler is a span");
        assert_eq!(span.cat, "handler");
        assert!(span.dur_us >= 25_000, "{} us", span.dur_us);
    }

    /// #378: at exit the app waits for the requests still queued or running, so an edit
    /// the user made a moment before quitting is not lost.
    #[test]
    fn wait_idle_waits_for_queued_and_running_requests() {
        let bus = Bus::new();
        let done = Arc::new(AtomicUsize::new(0));
        let d2 = done.clone();
        let _r = bus.receive("slow/do", move |_m| {
            std::thread::sleep(Duration::from_millis(30));
            d2.fetch_add(1, Relaxed);
            Ok(Value::Null)
        });
        assert_eq!(bus.wait_idle(Duration::from_millis(10)), 0, "nothing outstanding is idle at once");
        for _ in 0..5 {
            bus.request(Message::backend("slow/do", Value::Null)).unwrap();
        }
        assert_eq!(bus.wait_idle(WAIT), 0, "every request was handled when it returns");
        assert_eq!(done.load(Relaxed), 5);
    }

    /// A handler that never returns cannot hold the exit: the wait ends at its bound and
    /// says how many requests were still outstanding.
    #[test]
    fn wait_idle_gives_up_at_its_bound_and_counts_what_is_left() {
        let bus = Bus::new();
        let release = Arc::new(Mutex::new(()));
        let held = release.lock().unwrap();
        let r2 = release.clone();
        let _r = bus.receive("stuck/do", move |_m| {
            let _g = r2.lock().unwrap();
            Ok(Value::Null)
        });
        bus.request(Message::backend("stuck/do", Value::Null)).unwrap();
        bus.request(Message::backend("stuck/do", Value::Null)).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(bus.wait_idle(Duration::from_millis(100)), 2, "one running, one queued behind it");
        assert!(t.elapsed() < Duration::from_secs(2), "it returned at the bound, not when the handler did");
        drop(held);
        assert_eq!(bus.wait_idle(WAIT), 0, "released, the lane drains");
    }

    /// A request nobody receives is not outstanding.
    #[test]
    fn a_refused_request_is_not_counted_as_outstanding() {
        let bus = Bus::new();
        assert!(bus.request(Message::backend("nobody/do", Value::Null)).is_err());
        assert_eq!(bus.wait_idle(Duration::from_millis(10)), 0);
    }

    #[test]
    fn requests_are_handled_in_order() {
        let bus = Bus::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let _r = bus.receive("seq/push", move |m| {
            // Slow enough that out-of-order delivery would show.
            std::thread::sleep(Duration::from_millis(2));
            s2.lock().unwrap().push(m.payload.as_i64().unwrap());
            Ok(Value::Null)
        });
        for i in 0..50 {
            bus.request(Message::backend("seq/push", serde_json::json!(i))).unwrap();
        }
        // The last reply means everything before it was handled.
        bus.call(Message::backend("seq/push", serde_json::json!(50)), WAIT).unwrap();
        assert_eq!(*seen.lock().unwrap(), (0..=50).collect::<Vec<_>>());
    }

    /// Requests on different topics that must not overtake each other share a
    /// lane: one inbox, one thread, so they are handled in the order they were
    /// sent whichever topic they name. Separate receivers could not promise it.
    #[test]
    fn a_lane_handles_its_topics_in_the_order_the_requests_were_sent() {
        let bus = Bus::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let _lane = bus.receive_lane(&["lane/a", "lane/b"], move |m| {
            // The first is slow: on separate threads the second would pass it.
            if m.payload.as_i64() == Some(0) {
                std::thread::sleep(Duration::from_millis(60));
            }
            s2.lock().unwrap().push((m.topic.clone(), std::thread::current().name().map(str::to_string)));
            Ok(Value::Null)
        });
        bus.request(Message::backend("lane/a", serde_json::json!(0))).unwrap();
        bus.request(Message::backend("lane/b", serde_json::json!(1))).unwrap();
        bus.call(Message::backend("lane/a", serde_json::json!(2)), WAIT).unwrap();
        let seen = seen.lock().unwrap().clone();
        let topics: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(topics, ["lane/a", "lane/b", "lane/a"], "sent order, across topics");
        assert!(seen.windows(2).all(|w| w[0].1 == w[1].1), "one thread served the lane: {seen:?}");
    }

    /// Each topic still answers on its own `<topic>/done`, and dropping the
    /// lane's receivers unregisters every topic.
    #[test]
    fn a_lane_replies_on_each_topics_own_reply_and_unregisters_with_its_receivers() {
        let bus = Bus::new();
        let lane = bus.receive_lane(&["lane2/a", "lane2/b"], |m| Ok(serde_json::json!(m.topic)));
        assert_eq!(bus.call(Message::backend("lane2/b", Value::Null), WAIT).unwrap(), serde_json::json!("lane2/b"));
        let (tx, rx) = std::sync::mpsc::channel();
        let _sub = bus.subscribe(Filter::exact("lane2/a/done"), move |m| {
            let _ = tx.send(m.topic.clone());
        });
        bus.request(Message::backend("lane2/a", Value::Null)).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), "lane2/a/done");
        drop(lane);
        assert!(bus.request(Message::backend("lane2/a", Value::Null)).is_err(), "unregistered");
        assert!(bus.request(Message::backend("lane2/b", Value::Null)).is_err());
    }

    #[test]
    fn requests_are_never_dropped_even_past_the_broadcast_bound() {
        let bus = Bus::new();
        let n = Arc::new(AtomicU64::new(0));
        let n2 = n.clone();
        let _r = bus.receive("count/inc", move |_m| {
            n2.fetch_add(1, Relaxed);
            Ok(Value::Null)
        });
        let total = CHANNEL_BOUND as u64 * 3;
        for _ in 0..total {
            bus.request(Message::backend("count/inc", Value::Null)).unwrap();
        }
        bus.call(Message::backend("count/inc", Value::Null), Duration::from_secs(30)).unwrap();
        assert_eq!(n.load(Relaxed), total + 1);
    }

    #[test]
    fn a_panicking_receiver_answers_failed_and_keeps_serving() {
        let bus = Bus::new();
        let _r = bus.receive("fragile/go", |m| {
            if m.payload == serde_json::json!("boom") {
                panic!("boom");
            }
            Ok(serde_json::json!("fine"))
        });
        let r1 = bus.call(Message::backend("fragile/go", serde_json::json!("boom")), WAIT);
        assert!(r1.unwrap_err().contains("panicked"));
        let r2 = bus.call(Message::backend("fragile/go", serde_json::json!("ok")), WAIT);
        assert_eq!(r2, Ok(serde_json::json!("fine")));
    }

    #[test]
    fn a_request_with_no_receiver_is_an_error_not_a_silent_loss() {
        let bus = Bus::new();
        assert_eq!(
            bus.request(Message::backend("nobody/home", Value::Null)),
            Err(RequestError::NoReceiver("nobody/home".into()))
        );
        let r = bus.receive("gone/soon", |_m| Ok(Value::Null));
        drop(r);
        assert!(bus.request(Message::backend("gone/soon", Value::Null)).is_err());
    }

    /// #761 A3: the stats name the slow SUBSCRIBER, not only the topic it was slow on.
    #[test]
    fn the_stats_name_the_slow_subscriber() {
        let bus = Bus::new();
        let (tx, rx) = channel::<()>();
        let _quick = bus.subscribe_named("quick one", Filter::exact("who/slow"), |_m| {});
        let _slow = bus.subscribe_named("the bridge", Filter::exact("who/slow"), move |_m| {
            std::thread::sleep(SLOW_CALLBACK + Duration::from_millis(30));
            let _ = tx.send(());
        });
        let _anon = bus.subscribe(Filter::exact("who/anon"), |_m| std::thread::sleep(SLOW_CALLBACK + Duration::from_millis(10)));
        bus.publish(Message::backend("who/slow", Value::Null));
        rx.recv_timeout(WAIT).unwrap();
        bus.publish(Message::backend("who/slow", Value::Null));
        rx.recv_timeout(WAIT).unwrap();
        bus.publish(Message::backend("who/anon", Value::Null));
        std::thread::sleep(Duration::from_millis(150));
        let s = bus.stats();
        assert_eq!(s.slow_subscribers.len(), 2, "{:?}", s.slow_subscribers);
        assert_eq!((s.slow_subscribers[0].0.as_str(), s.slow_subscribers[0].1), ("the bridge", 2), "the most slow calls first: {:?}", s.slow_subscribers);
        assert!(s.slow_subscribers[0].2 >= 80, "its worst is in ms: {:?}", s.slow_subscribers);
        assert!(s.slow_subscribers[1].0.starts_with("subscriber #"), "an unnamed one still has a name: {:?}", s.slow_subscribers);
        assert_eq!(s.last_slow_subscriber.as_deref(), Some(s.slow_subscribers[1].0.as_str()), "and the latest one is named too");
        assert!(!s.slow_subscribers.iter().any(|x| x.0 == "quick one"), "a quick subscriber is not listed");
    }

    #[test]
    fn slow_callbacks_and_requests_are_counted_with_their_topic() {
        let bus = Bus::new();
        let (tx, rx) = channel::<()>();
        let _s = bus.subscribe(Filter::exact("sloth/cb"), move |_m| {
            std::thread::sleep(SLOW_CALLBACK + Duration::from_millis(20));
            let _ = tx.send(());
        });
        bus.publish(Message::backend("sloth/cb", Value::Null));
        rx.recv_timeout(WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(20)); // let the dispatcher record it
        let s = bus.stats();
        assert_eq!((s.slow_callbacks, s.slow_requests, s.dropped), (1, 0, 0));
        assert_eq!(s.last_slow.as_ref().map(|l| l.0.as_str()), Some("sloth/cb"));

        let _r = bus.receive("sloth/req", |_m| {
            std::thread::sleep(SLOW_REQUEST + Duration::from_millis(20));
            Ok(Value::Null)
        });
        bus.call(Message::backend("sloth/req", Value::Null), WAIT).unwrap();
        let s = bus.stats();
        assert_eq!(s.slow_requests, 1);
        assert_eq!(s.last_slow.map(|l| l.0), Some("sloth/req".to_string()));
    }

    #[test]
    #[should_panic(expected = "two receivers")]
    fn two_receivers_for_one_topic_is_a_wiring_bug() {
        let bus = Bus::new();
        let _a = bus.receive("dup/x", |_m| Ok(Value::Null));
        let _b = bus.receive("dup/x", |_m| Ok(Value::Null));
    }

    /// A reply is never dropped, even when the broadcast queue is flooded past
    /// its bound (a broadcast in that state is dropped and counted): a reply reaches
    /// a waiting sender and the broadcast alike.
    #[test]
    fn a_reply_survives_a_broadcast_flood() {
        let bus = Bus::new();
        // Stall the dispatcher on its first message so the queue fills.
        let (start_signal_tx, start_signal_rx) = std::sync::mpsc::channel::<()>();
        let start_signal_rx = Mutex::new(start_signal_rx);
        let (done_tx, done_rx) = std::sync::mpsc::channel::<String>();
        let done_tx = Mutex::new(done_tx);
        let _sub = bus.subscribe(Filter::All, move |m| {
            if m.topic == "flood/first" {
                let _ = start_signal_rx.lock().unwrap().recv();
            }
            if m.topic == "work/x/done" {
                let _ = done_tx.lock().unwrap().send(m.reply_to.clone().unwrap_or_default());
            }
        });
        let _r = bus.receive("work/x", |_m| Ok(serde_json::json!(1)));
        bus.publish(Message::backend("flood/first", Value::Null));
        std::thread::sleep(Duration::from_millis(50));
        for _ in 0..CHANNEL_BOUND + 100 {
            bus.publish(Message::backend("flood/more", Value::Null));
        }
        assert!(bus.stats().dropped > 0, "the flood overflowed the broadcast bound");
        let id = bus.request(Message::frontend("work/x", Value::Null)).unwrap();
        std::thread::sleep(Duration::from_millis(100)); // the receiver answers
        start_signal_tx.send(()).unwrap();
        let got = done_rx.recv_timeout(Duration::from_secs(10)).expect("the reply arrived");
        assert_eq!(got, id);
    }

    // ------------------------------------------------------- command timing

    /// A receiver that reports each finished request's stamps over a channel.
    fn timed_bus() -> (Bus, std::sync::mpsc::Receiver<Timed>) {
        let bus = Bus::new();
        let (tx, rx) = channel::<Timed>();
        let tx = Mutex::new(tx);
        bus.on_timed(move |t| {
            let _ = tx.lock().unwrap().send(t);
        });
        (bus, rx)
    }

    fn at(t: &Timed, name: &str) -> f64 {
        t.log_events.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name} event in {:?}", t.log_events)).at
    }

    #[test]
    fn a_request_carries_the_initiators_stamp_and_gets_one_if_it_had_none() {
        let (bus, rx) = timed_bus();
        let _r = bus.receive("t.set", |_| Ok(Value::Null));

        // The initiator's own stamp (the key press, a little before the send) is kept.
        let mut m = Message::frontend("t.set", Value::Null);
        let pressed = timing::now() - 0.5;
        m.initiated_at = Some(pressed);
        bus.request(m).unwrap();
        let t = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(t.initiated_at, pressed, "the initiator's stamp is not overwritten");
        assert_eq!(at(&t, "initiated"), pressed);
        assert!(at(&t, "sent") >= pressed + 0.5 - 0.001, "sent is when the bus got it");

        // A sender that stamped nothing (an MCP tool, a test) gets one.
        bus.request(Message::backend("t.set", Value::Null)).unwrap();
        let t = rx.recv_timeout(WAIT).unwrap();
        assert!(t.initiated_at > 1.0e9, "a unix-seconds stamp: {}", t.initiated_at);
        assert_eq!(at(&t, "initiated"), t.initiated_at);
        assert!(at(&t, "sent") >= t.initiated_at);
    }

    #[test]
    fn the_bus_stamps_received_handled_and_replied_per_request() {
        let (bus, rx) = timed_bus();
        let _ok = bus.receive("t.slow", |_| {
            timing::log_event("prepared");
            std::thread::sleep(Duration::from_millis(20));
            Ok(Value::Null)
        });
        let _bad = bus.receive("t.bad", |_| {
            timing::log_event("prepared");
            Err("no".into())
        });

        for (topic, want_ok) in [("t.slow", true), ("t.bad", false)] {
            bus.request(Message::backend(topic, Value::Null)).unwrap();
            let t = rx.recv_timeout(WAIT).unwrap();
            assert_eq!(t.ok, want_ok, "{topic}");
            let names: Vec<&str> = t.log_events.iter().map(|e| e.name).collect();
            assert_eq!(names, ["initiated", "sent", "received", "prepared", "handled", "replied"], "{topic}: in order, each once");
            assert!(at(&t, "received") > 1.0e9, "{topic}: a unix stamp");
            assert!(at(&t, "replied") >= at(&t, "handled"), "{topic}: replied after handled");
            if topic == "t.slow" {
                assert!(at(&t, "handled") - at(&t, "received") >= 0.020, "handler time is between received and handled");
            }
        }
    }

    #[test]
    fn events_outside_a_request_are_dropped_and_scopes_nest() {
        timing::log_event("applied"); // no request open: nothing happens
        assert!(!timing::is_open());
        let (r, events, size) = timing::scope(|| {
            timing::log_event_at("applied", 11.0);
            timing::size(3);
            let (_, inner, _) = timing::scope(|| timing::log_event_at("readback_done", 21.0));
            assert_eq!(inner.len(), 1, "an inner scope keeps its own events");
            7
        });
        assert_eq!((r, size), (7, Some(3)));
        assert_eq!(events, vec![LogEvent { name: "applied", at: 11.0 }]);
        assert!(!timing::is_open());
    }
}

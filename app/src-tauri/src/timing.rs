//! Command timing in dev mode (docs/design/command-timing.md): the collector.
//!
//! The bus hands every finished request's stamps ([`storylight_bus::Timed`]) to
//! [`report`] through its sink; the UI sends its own half (`ui_sync`,
//! `ui_paint`) with the [`timing_report`] command. A `storylight-timing` thread
//! merges the two halves by request id and writes them to the dev store in
//! batches, so the receiver and the dispatcher do no I/O for this.
//!
//! Off dev mode (#763) the collector still sends the bus's half of every request and the page's long frames to the thread, because the
//! flight recorder's ring and its triggers (a slow command, a long frame) run in every build: the thread feeds them and writes NOTHING to
//! a dev store (there is none), does not wait for the page's half of a request (the page sends none), and does not look at the task list.
//! Queue depths and slow inputs stay dev-only.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use storylight_bus::{LogEvent, Origin, Timed};
use storylight_devtools::{timings::Filters, CommandRow, Context, InputRow, LongFrame, QueueSample, StampRow};

/// A request waits this long for its UI half before it is written without it.
const UI_HALF_WAIT: Duration = Duration::from_secs(60);
/// A batch is written at this many requests, or every [`FLUSH_EVERY`].
const BATCH: usize = 100;
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// Requests older than this are deleted at app start.
const KEEP_DAYS: f64 = 30.0;

/// The log events the UI may report (docs/design/command-timing.md section 3.2); a
/// name outside this list is ignored, so a typo in the front end cannot grow
/// the store.
const UI_LOG_EVENTS: [&str; 5] = ["input_handling", "ui_received", "ui_synced", "ui_paint_started", "ui_painted"];

/// Where the window and the user were when the page took a measurement (#762 O3).
#[derive(Debug, Clone, Deserialize)]
pub struct UiContext {
    pub focused: bool,
    pub visible: bool,
    /// Seconds the user had done nothing before this input (or, for a measurement no input started, before now).
    pub idle_s: Option<f64>,
}

impl UiContext {
    /// The stored context: the page's three facts, and the background tasks running (the app's own knowledge).
    fn stored(ctx: &Option<UiContext>, tasks: &str) -> Context {
        Context {
            focused: ctx.as_ref().map(|c| c.focused),
            visible: ctx.as_ref().map(|c| c.visible),
            idle_s: ctx.as_ref().and_then(|c| c.idle_s).filter(|s| s.is_finite()).map(|s| s.max(0.0)),
            tasks: Some(tasks.to_string()),
        }
    }
}

/// The kinds of the background tasks running now, sorted and comma-joined; empty when nothing is. A chore held waiting is not running.
fn tasks_running() -> String {
    let mut kinds: Vec<String> = crate::tasks::list().into_iter().filter(|t| t.state == "running" && !t.waiting).map(|t| t.kind).collect();
    kinds.sort();
    kinds.dedup();
    kinds.join(",")
}

/// The UI's half of a request: the front end's log events for it.
#[derive(Debug, Clone, Deserialize)]
pub struct UiReport {
    pub id: String,
    pub log_events: Vec<UiLogEvent>,
    #[serde(default)]
    pub ctx: Option<UiContext>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiLogEvent {
    pub log_event: String,
    pub at: f64,
}

/// A long frame the page reports (#762): the page's own numbers and the browser's script attribution.
#[derive(Debug, Clone, Deserialize)]
pub struct UiLongFrame {
    pub at: f64,
    pub duration_ms: f64,
    pub blocking_ms: f64,
    pub render_ms: f64,
    pub culprit: String,
    pub scripts: serde_json::Value,
    #[serde(default)]
    pub ctx: Option<UiContext>,
}

/// A slow interaction the page reports (#762 O2b), from the browser's Event Timing.
#[derive(Debug, Clone, Deserialize)]
pub struct UiInput {
    pub page: i64,
    pub interaction: i64,
    pub at: f64,
    pub kind: String,
    pub delay_ms: f64,
    pub processing_ms: f64,
    pub duration_ms: f64,
    #[serde(default)]
    pub ctx: Option<UiContext>,
}

/// The most frames one report may carry and the longest text kept of a frame, so a page gone wrong cannot grow the store.
const LONG_FRAMES_PER_REPORT: usize = 100;
const LONG_FRAME_TEXT: usize = 4000;

enum Msg {
    Bus(Timed, String),
    Ui(UiReport),
    Queues(Vec<QueueSample>),
    LongFrames(Vec<LongFrame>),
    Inputs(Vec<InputRow>),
}

/// The sending side. `on` is dev mode (the dev store takes the rows): off, only the bus half and the long frames are sent, for the flight
/// recorder (#763), and [`Collector::ui`], the queues and the inputs return at once.
pub struct Collector {
    on: AtomicBool,
    tx: Mutex<Sender<Msg>>,
}

impl Collector {
    fn new() -> (Collector, Receiver<Msg>) {
        let (tx, rx) = channel();
        (Collector { on: AtomicBool::new(false), tx: Mutex::new(tx) }, rx)
    }

    pub fn set_on(&self, on: bool) {
        self.on.store(on, Relaxed);
    }

    pub fn report(&self, t: Timed) {
        if let Some(line) = lane_line(&t) {
            crate::applog::sys(&line);
        }
        // the task list is the dev store's context: not looked at when nothing stores it
        let tasks = if self.on.load(Relaxed) { tasks_running() } else { String::new() };
        let _ = self.tx.lock().map(|tx| tx.send(Msg::Bus(t, tasks)));
    }

    pub fn ui(&self, r: UiReport) {
        if self.on.load(Relaxed) {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::Ui(r)));
        }
    }

    /// The page's long frames (#762): stored as they come, one report a second at most from the page.
    pub fn long_frames(&self, frames: Vec<UiLongFrame>) {
        if frames.is_empty() {
            return;
        }
        let tasks = if self.on.load(Relaxed) { tasks_running() } else { String::new() };
        let rows: Vec<LongFrame> = frames
            .into_iter()
            .take(LONG_FRAMES_PER_REPORT)
            .filter(|f| f.at.is_finite() && f.duration_ms.is_finite() && f.duration_ms > 0.0)
            .map(|f| LongFrame {
                at: f.at,
                duration_ms: f.duration_ms,
                blocking_ms: f.blocking_ms.max(0.0),
                render_ms: f.render_ms.max(0.0),
                culprit: f.culprit.chars().take(200).collect(),
                scripts: f.scripts.to_string().chars().take(LONG_FRAME_TEXT).collect(),
                ctx: UiContext::stored(&f.ctx, &tasks),
            })
            .collect();
        if !rows.is_empty() {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::LongFrames(rows)));
        }
    }

    /// The page's slow interactions (#762 O2b), as they come from the page, at most a report's worth.
    pub fn inputs(&self, inputs: Vec<UiInput>) {
        if !self.on.load(Relaxed) {
            return;
        }
        let tasks = tasks_running();
        let rows: Vec<InputRow> = inputs
            .into_iter()
            .take(LONG_FRAMES_PER_REPORT)
            .filter(|i| i.at.is_finite() && i.duration_ms.is_finite() && i.duration_ms > 0.0)
            .map(|i| InputRow {
                page: i.page,
                interaction: i.interaction,
                at: i.at,
                kind: i.kind.chars().take(40).collect(),
                delay_ms: i.delay_ms.max(0.0),
                processing_ms: i.processing_ms.max(0.0),
                duration_ms: i.duration_ms,
                ctx: UiContext::stored(&i.ctx, &tasks),
            })
            .collect();
        if !rows.is_empty() {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::Inputs(rows)));
        }
    }

    /// The bus's queue depths at `at` (#765). A queue with nothing in it, now or since the last look, is not stored: a gap is a zero.
    pub fn queues(&self, at: f64, depths: Vec<storylight_bus::QueueDepth>) {
        if !self.on.load(Relaxed) {
            return;
        }
        let rows: Vec<QueueSample> = depths
            .into_iter()
            .filter(|q| q.peak > 0 || q.depth > 0)
            .map(|q| QueueSample { at, queue: q.name, depth: q.depth as i64, peak: q.peak.max(q.depth) as i64 })
            .collect();
        if !rows.is_empty() {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::Queues(rows)));
        }
    }
}

/// Merges the bus half and the UI half of each request by id.
struct Merger {
    halves: HashMap<String, (Instant, Option<Timed>, Option<UiReport>)>,
    /// The tasks running when each request finished, until its row is made.
    tasks: HashMap<String, String>,
    /// Whether a request made by the UI waits for the UI's half: dev mode on. Off, the page sends none, and the row is made at once.
    wait_ui: bool,
}

impl Merger {
    fn new() -> Merger {
        Merger { halves: HashMap::new(), tasks: HashMap::new(), wait_ui: true }
    }

    /// A request made by the UI has a UI half to wait for (in dev mode); any other origin
    /// (an MCP tool, a test, Rust code) has none.
    fn waits_for_ui(&self, t: &Timed) -> bool {
        self.wait_ui && t.origin == Origin::Frontend
    }

    /// Take the bus half; the finished row if it is complete.
    fn bus(&mut self, t: Timed, now: Instant) -> Option<CommandRow> {
        self.bus_with(t, String::new(), now)
    }

    /// [`Merger::bus`], with the background tasks that were running (#762 O3).
    fn bus_with(&mut self, t: Timed, tasks: String, now: Instant) -> Option<CommandRow> {
        if !self.waits_for_ui(&t) {
            return Some(row(&t, &tasks, None));
        }
        let id = t.id.clone();
        self.tasks.insert(id.clone(), tasks);
        let e = self.halves.entry(id.clone()).or_insert((now, None, None));
        e.1 = Some(t);
        self.take_if_whole(id)
    }

    fn ui(&mut self, r: UiReport, now: Instant) -> Option<CommandRow> {
        let id = r.id.clone();
        let e = self.halves.entry(id.clone()).or_insert((now, None, None));
        e.2 = Some(r);
        self.take_if_whole(id)
    }

    /// Whichever entry just got its second half, finished.
    fn take_if_whole(&mut self, id: String) -> Option<CommandRow> {
        match self.halves.get(&id) {
            Some((_, Some(_), Some(_))) => {}
            _ => return None,
        }
        let (_, t, u) = self.halves.remove(&id)?;
        let tasks = self.tasks.remove(&id).unwrap_or_default();
        Some(row(&t?, &tasks, u.as_ref()))
    }

    /// Requests that have waited long enough for a UI half, written without it.
    /// A UI half whose bus half never came is dropped on the same clock.
    fn expire(&mut self, now: Instant) -> Vec<CommandRow> {
        let old: Vec<String> = self
            .halves
            .iter()
            .filter(|(_, v)| now.duration_since(v.0) >= UI_HALF_WAIT)
            .map(|(k, _)| k.clone())
            .collect();
        old.into_iter()
            .filter_map(|id| {
                let (_, t, u) = self.halves.remove(&id)?;
                let tasks = self.tasks.remove(&id).unwrap_or_default();
                t.map(|t| row(&t, &tasks, u.as_ref()))
            })
            .collect()
    }
}

/// The stored row for a request: its bus log events, then the UI's.
fn row(t: &Timed, tasks: &str, ui: Option<&UiReport>) -> CommandRow {
    let mut log_events: Vec<LogEvent> = t.log_events.clone();
    if let Some(u) = ui {
        for e in &u.log_events {
            if let Some(name) = UI_LOG_EVENTS.iter().copied().find(|n| *n == e.log_event) {
                log_events.push(LogEvent { name, at: e.at });
            }
        }
    }
    CommandRow {
        ctx: UiContext::stored(&ui.and_then(|u| u.ctx.clone()), tasks),
        id: t.id.clone(),
        command: t.command.clone(),
        origin: match t.origin {
            Origin::Frontend => "frontend",
            Origin::Backend => "backend",
        }
        .into(),
        initiated_at: t.initiated_at,
        ok: t.ok,
        size: t.size.map(|n| n as i64),
        lane: t.lane.clone(),
        ahead: t.ahead as i64,
        stamps: log_events.into_iter().map(|e| StampRow { log_event: e.name.to_string(), at: e.at }).collect(),
    }
}

/// The thread's loop: merge, batch, write. Returns when the sending side drops.
fn run(rx: Receiver<Msg>, db: impl Fn() -> Option<PathBuf>) {
    let mut merger = Merger::new();
    let mut ready: Vec<CommandRow> = Vec::new();
    let mut queues: Vec<QueueSample> = Vec::new();
    let mut frames: Vec<LongFrame> = Vec::new();
    let mut inputs: Vec<InputRow> = Vec::new();
    let mut last_flush = Instant::now();
    loop {
        let got = rx.recv_timeout(FLUSH_EVERY);
        let now = Instant::now();
        merger.wait_ui = COLLECTOR.get().map_or(true, |c| c.on.load(Relaxed));
        match got {
            Ok(Msg::Bus(t, tasks)) => ready.extend(merger.bus_with(t, tasks, now).inspect(crate::flight_trace::on_command)),
            Ok(Msg::Ui(r)) => ready.extend(merger.ui(r, now).inspect(crate::flight_trace::on_command)),
            Ok(Msg::Queues(q)) => queues.extend(q),
            Ok(Msg::LongFrames(f)) => {
                f.iter().for_each(crate::flight_trace::on_long_frame); // the recorder's ring, and a trace when one was long (#763)
                frames.extend(f)
            }
            Ok(Msg::Inputs(i)) => inputs.extend(i),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if ready.len() >= BATCH || now.duration_since(last_flush) >= FLUSH_EVERY {
            ready.extend(merger.expire(now));
            flush(&mut ready, &db);
            flush_queues(&mut queues, &db);
            flush_long_frames(&mut frames, &db);
            flush_inputs(&mut inputs, &db);
            last_flush = now;
        }
    }
    flush(&mut ready, &db);
    flush_queues(&mut queues, &db);
    flush_long_frames(&mut frames, &db);
    flush_inputs(&mut inputs, &db);
}

fn flush_inputs(inputs: &mut Vec<InputRow>, db: &impl Fn() -> Option<PathBuf>) {
    if inputs.is_empty() {
        return;
    }
    if let Some(db) = db() {
        if let Err(e) = storylight_devtools::write_inputs(&db, inputs) {
            crate::applog::warn("proc", &format!("slow inputs not written: {e}"));
        }
    }
    inputs.clear();
}

fn flush_long_frames(frames: &mut Vec<LongFrame>, db: &impl Fn() -> Option<PathBuf>) {
    if frames.is_empty() {
        return;
    }
    if let Some(db) = db() {
        if let Err(e) = storylight_devtools::write_long_frames(&db, frames) {
            crate::applog::warn("proc", &format!("long frames not written: {e}"));
        }
    }
    frames.clear();
}

fn flush_queues(queues: &mut Vec<QueueSample>, db: &impl Fn() -> Option<PathBuf>) {
    if queues.is_empty() {
        return;
    }
    if let Some(db) = db() {
        if let Err(e) = storylight_devtools::write_queue_samples(&db, queues) {
            crate::applog::warn("proc", &format!("queue depths not written: {e}"));
        }
    }
    queues.clear();
}

/// The bus's queue depths since the last look, handed to the collector; the health tick calls this (#765).
pub fn queues(at: f64, depths: Vec<storylight_bus::QueueDepth>) {
    if let Some(c) = COLLECTOR.get() {
        c.queues(at, depths);
    }
}

fn flush(ready: &mut Vec<CommandRow>, db: &impl Fn() -> Option<PathBuf>) {
    if ready.is_empty() {
        return;
    }
    if let Some(db) = db() {
        if let Err(e) = storylight_devtools::write_timings(&db, ready) {
            crate::applog::warn("proc", &format!("command timings not written: {e}"));
        }
    }
    ready.clear();
}

static COLLECTOR: OnceLock<Collector> = OnceLock::new();
static DB: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Start the collector thread and install the bus sink. Call once at startup,
/// then [`configure`] with the dev settings.
pub fn init() {
    let (c, rx) = Collector::new();
    if COLLECTOR.set(c).is_err() {
        return;
    }
    let _ = crate::spawn::spawn_named("storylight-timing", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || run(rx, || DB.lock().ok().and_then(|d| d.clone())));
    storylight_bus::bus().on_timed(|t| {
        if let Some(c) = COLLECTOR.get() {
            c.report(t);
        }
    });
}

/// Dev mode on or off, and where its store is: called at startup and whenever
/// Settings save. Turning it on also deletes requests older than 30 days.
pub fn configure(s: &storylight_devtools::DevSettings) {
    crate::diag::set_dev(s.dev_mode); // #1099: the freeze diagnostics run in developer mode only
    crate::bus_bridge::counter().set_log_each(s.dev_mode); // #961: each bus message as its own log line is the dev setting's
    let db = if s.dev_mode { storylight_devtools::resolve(s).ok().map(|p| p.db) } else { None };
    let on = db.is_some();
    if let Ok(mut d) = DB.lock() {
        *d = db.clone();
    }
    if let Some(c) = COLLECTOR.get() {
        c.set_on(on);
    }
    // The flight recorder (#763) records in every build, dev mode or not: its spans are 89 ns each and its triggers need no store.
    storylight_flight::set_enabled(true);
    if let Some(db) = db {
        let cutoff = storylight_bus::timing::now() - KEEP_DAYS * 86_400.0;
        let _ = crate::spawn::spawn_named("storylight-timing-purge", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, move || {
            if let Err(e) = storylight_devtools::purge_timings(&db, cutoff) {
                crate::applog::warn("proc", &format!("old command timings not purged: {e}"));
            }
        });
    }
}

/// The UI's half of a request, sent when it has painted (`Bus.timing.painted`).
#[tauri::command(async)]
pub fn timing_report(report: UiReport) {
    if let Some(c) = COLLECTOR.get() {
        c.ui(report);
    }
}

/// The page's long frames (#762), sent by `Bus.timing` about once a second while there are any.
#[tauri::command(async)]
pub fn long_frames_report(frames: Vec<UiLongFrame>) {
    if let Some(c) = COLLECTOR.get() {
        c.long_frames(frames);
    }
}

/// The page's slow interactions (#762 O2b), sent by `Bus.timing` with the long frames.
#[tauri::command(async)]
pub fn inputs_report(inputs: Vec<UiInput>) {
    if let Some(c) = COLLECTOR.get() {
        c.inputs(inputs);
    }
}

/// The dev store's file, if dev mode is on.
fn store_of(cat: &storylight_catalog::Catalog) -> Result<PathBuf, String> {
    let s = crate::devtools::settings(cat)?;
    if !s.dev_mode {
        return Err("The Efficiency tab needs dev mode, and dev mode is off. Turn it on in Settings > Advanced (Developer mode).".into());
    }
    Ok(storylight_devtools::resolve(&s)?.db)
}

/// The Efficiency tab's table and graph data for one command ("" = all) since
/// `since` (unix seconds, 0 = all time); see `storylight_devtools::timings`.
#[tauri::command(async)]
pub async fn dev_timings(cat: tauri::State<'_, crate::CatalogState>, command: String, since: f64, filters: Option<Vec<String>>) -> Result<serde_json::Value, String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-timings", "Reading command timings"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::report_filtered(&db, &command, since, 2000, &Filters::parse(&filters.unwrap_or_default())).map_err(anyhow::Error::msg)
    })
    .await
}

/// How many messages were waiting in each queue since `since` (the Efficiency tab's "Waiting in line" panel); see
/// `storylight_devtools::timings::queues`.
#[tauri::command(async)]
pub async fn dev_queues(cat: tauri::State<'_, crate::CatalogState>, since: f64) -> Result<serde_json::Value, String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-queues", "Reading queue depths"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::queues(&db, since).map_err(anyhow::Error::msg)
    })
    .await
}

/// The web page's long frames since `since`, for the Efficiency tab; see `storylight_devtools::timings::long_frames`.
#[tauri::command(async)]
pub async fn dev_long_frames(cat: tauri::State<'_, crate::CatalogState>, since: f64, filters: Option<Vec<String>>) -> Result<serde_json::Value, String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-long-frames", "Reading long frames"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::long_frames_filtered(&db, since, &Filters::parse(&filters.unwrap_or_default())).map_err(anyhow::Error::msg)
    })
    .await
}

/// The page's slow inputs since `since` and the share over 200 ms, for the Efficiency tab's headline; see `storylight_devtools::timings::inputs`.
#[tauri::command(async)]
pub async fn dev_inputs(cat: tauri::State<'_, crate::CatalogState>, since: f64, filters: Option<Vec<String>>) -> Result<serde_json::Value, String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-inputs", "Reading slow inputs"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::inputs_filtered(&db, since, &Filters::parse(&filters.unwrap_or_default())).map_err(anyhow::Error::msg)
    })
    .await
}

/// Delete every recorded timing ("Clear timings").
#[tauri::command(async)]
pub async fn dev_timings_clear(cat: tauri::State<'_, crate::CatalogState>) -> Result<(), String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-timings-clear", "Clearing command timings"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::clear(&db).map_err(anyhow::Error::msg)
    })
    .await
}

/// Write the window's requests to a CSV beside the store; returns its path.
#[tauri::command(async)]
pub async fn dev_timings_export(cat: tauri::State<'_, crate::CatalogState>, command: String, since: f64) -> Result<String, String> {
    let cat = cat.0.clone();
    crate::tasks::run_job(timing_job("dev-timings-export", "Exporting command timings"), move || {
        let db = store_of(&cat).map_err(anyhow::Error::msg)?;
        storylight_devtools::timings::export_csv(&db, &command, since).map_err(anyhow::Error::msg)
    })
    .await
}

fn timing_job(kind: &'static str, label: &str) -> crate::tasks::Spec {
    crate::tasks::Spec {
        kind,
        label: label.to_string(),
        resource: crate::tasks::Resource::Io,
        class: crate::tasks::Class::Action,
        total: 1,
        writes_disk: false,
    }
}

/// #1025: the one log line for a bus command that waited in its lane, or ran, for 100 ms or more (None below that): its name, how long it
/// waited, how long it ran, how many were ahead of it. No photo names. One lane serves every bus command in order, so a long run holds up the
/// ones behind it; this is how a JW log shows it.
fn lane_line(t: &Timed) -> Option<String> {
    (t.wait_ms >= 100 || t.run_ms >= 100).then(|| format!("lane: {} waited {} ms, ran {} ms ({} ahead, {})", t.command, t.wait_ms, t.run_ms, t.ahead, t.lane))
}

#[cfg(test)]
mod tests {
    /// #1025: a lane command that waited or ran over 100 ms is one log line with its name, wait and run; nothing below 100 ms.
    #[test]
    fn only_a_lane_command_over_100_ms_is_a_log_line() {
        let t = |wait_ms, run_ms| Timed { id: "i".into(), command: "develop.auto.run".into(), origin: Origin::Frontend, ok: true, initiated_at: 0.0, size: None, lane: "lane:x".into(), ahead: 2, wait_ms, run_ms, log_events: vec![] };
        assert_eq!(lane_line(&t(99, 99)), None, "under 100 ms: nothing");
        let waited = lane_line(&t(240, 3)).expect("a wait over 100 ms");
        assert!(waited.contains("develop.auto.run") && waited.contains("waited 240 ms") && waited.contains("ran 3 ms") && waited.contains("2 ahead"), "{waited}");
        assert!(lane_line(&t(0, 2600)).is_some(), "a long run is a line too");
    }

    use super::*;

    fn timed(id: &str, origin: Origin) -> Timed {
        let ev = |name, at| LogEvent { name, at };
        Timed {
            id: id.into(),
            command: "stack.set".into(),
            origin,
            lane: "lane:stack.set".into(),
            ahead: 0,
            wait_ms: 0,
            run_ms: 0,
            ok: true,
            initiated_at: 100.0,
            size: Some(2),
            log_events: vec![
                ev("initiated", 100.0),
                ev("sent", 100.001),
                ev("received", 100.002),
                ev("prepared", 100.003),
                ev("applied", 100.02),
                ev("handled", 100.03),
                ev("replied", 100.031),
            ],
        }
    }

    fn ui(id: &str) -> UiReport {
        let ev = |log_event: &str, at| UiLogEvent { log_event: log_event.into(), at };
        UiReport {
            id: id.into(),
            log_events: vec![
                ev("ui_received", 100.04),
                ev("ui_synced", 100.045),
                ev("ui_paint_started", 100.046),
                ev("ui_painted", 100.062),
                ev("not_an_event", 100.1),
            ],
            ctx: None,
        }
    }

    #[test]
    fn the_collector_writes_one_commands_row_and_one_stamps_row_per_event_and_merges_the_ui_half_by_id() {
        let now = Instant::now();

        // The bus half first, then the UI's.
        let mut m = Merger::new();
        assert!(m.bus(timed("a", Origin::Frontend), now).is_none(), "a UI request waits for its UI half");
        let r = m.ui(ui("a"), now).expect("complete with the second half");
        assert_eq!(r.id, "a");
        assert_eq!(r.stamps.len(), 11, "seven bus events and four UI events; the unknown name is ignored");
        let painted = r.stamps.last().unwrap();
        assert_eq!((painted.log_event.as_str(), painted.at), ("ui_painted", 100.062));
        assert_eq!((r.command.as_str(), r.origin.as_str(), r.ok, r.size), ("stack.set", "frontend", true, Some(2)));

        // The UI half first, then the bus's.
        assert!(m.ui(ui("b"), now).is_none());
        assert_eq!(m.bus(timed("b", Origin::Frontend), now).expect("complete").stamps.len(), 11);

        // A request that is not the UI's has no UI half to wait for.
        assert_eq!(m.bus(timed("c", Origin::Backend), now).expect("written at once").stamps.len(), 7);

        // The row is the store's: written, one commands row and one stamps row per event.
        let dir = std::env::temp_dir().join(format!("sl-timing-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        storylight_devtools::write_timings(&db, &[r]).unwrap();
        let conn = storylight_devtools::open(&db).unwrap();
        let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n("SELECT COUNT(*) FROM commands WHERE id='a'"), 1);
        assert_eq!(n("SELECT COUNT(*) FROM stamps WHERE id='a'"), 11);

        // A UI request whose UI half never comes is written without it after the wait.
        let mut m = Merger::new();
        assert!(m.bus(timed("d", Origin::Frontend), now).is_none());
        assert!(m.expire(now + Duration::from_secs(59)).is_empty());
        let late = m.expire(now + UI_HALF_WAIT);
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].stamps.len(), 7, "without its UI events");
        assert!(m.halves.is_empty());
    }

    /// #762 O3: a request's row carries the window's focus and visibility and the idle time the page reported, and the tasks that were running
    /// when the bus finished it; a request with no page behind it has the tasks only.
    #[test]
    fn a_commands_row_carries_the_context_it_was_taken_in() {
        let now = Instant::now();
        let mut m = Merger::new();
        assert!(m.bus_with(timed("a", Origin::Frontend), "grouping,quality".into(), now).is_none());
        let mut u = ui("a");
        u.ctx = Some(UiContext { focused: false, visible: true, idle_s: Some(42.5) });
        let r = m.ui(u, now).expect("complete");
        assert_eq!(r.ctx, Context { focused: Some(false), visible: Some(true), idle_s: Some(42.5), tasks: Some("grouping,quality".into()) });
        assert!(m.tasks.is_empty(), "the tasks of a finished row are not kept");
        let t = m.bus_with(timed("b", Origin::Backend), String::new(), now).expect("written at once");
        assert_eq!(t.ctx, Context { focused: None, visible: None, idle_s: None, tasks: Some(String::new()) }, "a tool's request: no window, and no task running");
        // a page that reports no context (an old front end) leaves it unknown, and a nonsense idle time is dropped
        assert_eq!(UiContext::stored(&Some(UiContext { focused: true, visible: true, idle_s: Some(f64::NAN) }), "").idle_s, None);
        assert_eq!(UiContext::stored(&None, "x").focused, None);
        // the running tasks are read from the task list: a task that is waiting (held) is not running
        assert_eq!(tasks_running(), "");
    }

    /// #763: off dev mode the bus half still goes to the thread (the flight recorder's triggers need it) without the task list, the UI's
    /// half is not taken, and the thread does not wait for it: the row is made at once and, with no store, written nowhere.
    #[test]
    fn off_dev_mode_the_bus_half_is_sent_for_the_recorder_but_nothing_is_stored() {
        let (c, rx) = Collector::new();
        c.report(timed("a", Origin::Frontend));
        match rx.try_recv() {
            Ok(Msg::Bus(t, tasks)) => assert_eq!((t.id.as_str(), tasks.as_str()), ("a", ""), "no task list looked at while nothing stores it"),
            _ => panic!("the bus half is sent in every build"),
        }
        c.ui(ui("a"));
        assert!(rx.try_recv().is_err(), "the UI's half is not taken while dev mode is off");
        // the merger of an off-dev collector makes the row at once, even for a request made by the page
        let mut m = Merger::new();
        m.wait_ui = false;
        let r = m.bus_with(timed("a", Origin::Frontend), String::new(), Instant::now()).expect("no UI half to wait for");
        assert_eq!(r.stamps.len(), 7);
        assert!(m.halves.is_empty());
        // ... and so a request slow on the bus side alone is one the recorder's trigger sees
        let total = crate::flight_trace::command_total_s(&r).expect("a total from the bus stamps");
        assert!((total - 0.031).abs() < 1e-6, "{total}");

        c.set_on(true);
        c.report(timed("b", Origin::Frontend));
        assert!(rx.try_recv().is_ok(), "and it is sent once dev mode is on");
        c.set_on(false);
        c.ui(ui("b"));
        assert!(rx.try_recv().is_err());

        // With no store to write to, a flush drops the rows rather than failing.
        let mut ready = vec![row(&timed("e", Origin::Backend), "", None)];
        flush(&mut ready, &|| None);
        assert!(ready.is_empty());
    }

    /// #762: the page's long frames go to the thread in every build (#763: the recorder's trigger), a nonsense frame is dropped, and a
    /// report is capped.
    #[test]
    fn long_frames_are_sent_and_a_report_is_capped_and_cleaned() {
        let (c, rx) = Collector::new();
        let f = |ms: f64| UiLongFrame { at: 5.0, duration_ms: ms, blocking_ms: -3.0, render_ms: 4.0, culprit: "x".repeat(500), scripts: serde_json::json!([{"fn": "paintGridFlags"}]), ctx: None };
        c.long_frames(vec![f(80.0)]);
        match rx.try_recv() {
            Ok(Msg::LongFrames(rows)) => assert_eq!((rows.len(), rows[0].ctx.tasks.clone()), (1, Some(String::new())), "sent with dev mode off, no task list"),
            _ => panic!("a long frame is sent in every build"),
        }
        c.set_on(true);
        c.long_frames(vec![f(0.0), f(f64::NAN)]);
        assert!(rx.try_recv().is_err(), "a frame with no length is not a frame");
        c.long_frames((0..300).map(|i| f(60.0 + i as f64)).collect());
        match rx.try_recv() {
            Ok(Msg::LongFrames(rows)) => {
                assert_eq!(rows.len(), LONG_FRAMES_PER_REPORT);
                assert_eq!(rows[0].culprit.chars().count(), 200);
                assert_eq!(rows[0].blocking_ms, 0.0, "a negative blocking time is clamped");
                assert!(rows[0].scripts.contains("paintGridFlags"));
            }
            _ => panic!("expected the long frames"),
        }
    }

    /// #762 O2b: slow inputs are kept only in dev mode, and the UI may report `input_handling` for a request.
    #[test]
    fn slow_inputs_are_sent_only_in_dev_mode_and_the_input_handling_stamp_is_kept() {
        let (c, rx) = Collector::new();
        let i = |ms: f64| UiInput { page: 1, interaction: 7, at: 5.0, kind: "keydown".into(), delay_ms: -2.0, processing_ms: 3.0, duration_ms: ms, ctx: None };
        c.inputs(vec![i(300.0)]);
        assert!(rx.try_recv().is_err(), "nothing is sent while dev mode is off");
        c.set_on(true);
        c.inputs(vec![i(0.0)]);
        assert!(rx.try_recv().is_err(), "an input with no length is not an input");
        c.inputs(vec![i(300.0)]);
        match rx.try_recv() {
            Ok(Msg::Inputs(rows)) => assert_eq!((rows.len(), rows[0].delay_ms, rows[0].duration_ms), (1, 0.0, 300.0), "a negative wait is clamped"),
            _ => panic!("expected the inputs"),
        }
        let mut u = ui("a");
        u.log_events.push(UiLogEvent { log_event: "input_handling".into(), at: 100.15 });
        let r = row(&timed("a", Origin::Frontend), "", Some(&u));
        assert!(r.stamps.iter().any(|s| s.log_event == "input_handling" && s.at == 100.15), "the page's input_handling stamp is stored");
    }

    /// #763: what the recorder costs a request with dev mode OFF, measured (cargo test ... -- --ignored --nocapture cost_of_a_request_with_dev_mode_off):
    /// the sending side (what the bus's reply path pays: one report, which clones nothing and looks at no task list) and the thread's side
    /// (merge + the recorder's span + the trigger check; nothing is written). Debug-optimised test profile; the printout is the evidence.
    #[test]
    #[ignore]
    fn cost_of_a_request_with_dev_mode_off() {
        let (c, rx) = Collector::new();
        let n = 200_000u32;
        let ts: Vec<Timed> = (0..n).map(|i| timed(&format!("r{i}"), Origin::Frontend)).collect();
        let t = Instant::now();
        for x in ts {
            c.report(x);
        }
        let send = t.elapsed();
        // the thread's side: the same messages, merged without waiting for a UI half, then handed to the recorder's trigger
        let _g = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut m = Merger::new();
        m.wait_ui = false;
        let mut w = crate::flight_trace::Writer::new(std::env::temp_dir().join(format!("sl-cost-{}", std::process::id())), crate::flight_trace::MIN_GAP);
        let now = Instant::now();
        let t = Instant::now();
        let mut rows = 0u32;
        while let Ok(Msg::Bus(t, tasks)) = rx.try_recv() {
            if let Some(r) = m.bus_with(t, tasks, now) {
                crate::flight_trace::handle_command(&mut w, &r, now);
                rows += 1;
            }
        }
        let thread = t.elapsed();
        assert_eq!(rows, n);
        println!("dev mode OFF: sending side {} ns per request, thread side {} ns per request ({} requests)", send.as_nanos() / n as u128, thread.as_nanos() / n as u128, n);
    }

    #[test]
    fn queue_depths_are_sent_only_in_dev_mode_and_only_for_queues_with_something_in_them() {
        let (c, rx) = Collector::new();
        let q = |name: &str, depth: usize, peak: usize| storylight_bus::QueueDepth { name: name.into(), depth, peak };
        c.queues(5.0, vec![q("dispatcher", 1, 4)]);
        assert!(rx.try_recv().is_err(), "nothing is sent while dev mode is off");
        c.set_on(true);
        c.queues(5.0, vec![q("dispatcher", 0, 0), q("lane:a", 0, 0)]);
        assert!(rx.try_recv().is_err(), "all idle: nothing to store");
        c.queues(6.0, vec![q("dispatcher", 0, 7), q("lane:a", 2, 0)]);
        match rx.try_recv() {
            Ok(Msg::Queues(rows)) => {
                let got: Vec<(String, i64, i64)> = rows.into_iter().map(|r| (r.queue, r.depth, r.peak)).collect();
                assert_eq!(got, vec![("dispatcher".into(), 0, 7), ("lane:a".into(), 2, 2)], "a peak is never below the depth");
            }
            _ => panic!("expected the queue rows"),
        }
    }
}

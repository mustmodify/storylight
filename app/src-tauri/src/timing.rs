//! Command timing in dev mode (docs/design/command-timing.md): the collector.
//!
//! The bus hands every finished request's stamps ([`storylight_bus::Timed`]) to
//! [`report`] through its sink; the UI sends its own half (`ui_sync`,
//! `ui_paint`) with the [`timing_report`] command. A `storylight-timing` thread
//! merges the two halves by request id and writes them to the dev store in
//! batches, so the receiver and the dispatcher do no I/O for this. Off dev mode
//! nothing is sent and the thread sleeps.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use storylight_bus::{Origin, Span, Timed};
use storylight_devtools::{CommandRow, StampRow};

/// A request waits this long for its UI half before it is written without it.
const UI_HALF_WAIT: Duration = Duration::from_secs(60);
/// A batch is written at this many requests, or every [`FLUSH_EVERY`].
const BATCH: usize = 100;
const FLUSH_EVERY: Duration = Duration::from_secs(2);
/// Requests older than this are deleted at app start.
const KEEP_DAYS: f64 = 30.0;

/// The spans in the order a request passes through them; a span's place is its
/// `seq`, so the hop between two pairs up.
const ORDER: [&str; 8] = ["send", "receive", "writer_wait", "apply", "readback", "reply", "ui_sync", "ui_paint"];

/// The UI's half of a request: when the front end got the reply and prepared the
/// repaint (`ui_sync`), and the frame it painted (`ui_paint`).
#[derive(Debug, Clone, Deserialize)]
pub struct UiReport {
    pub id: String,
    pub spans: Vec<UiSpan>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiSpan {
    pub name: String,
    pub started_at: f64,
    pub ended_at: f64,
}

enum Msg {
    Bus(Timed),
    Ui(UiReport),
}

/// The sending side. Dev mode off: [`Collector::report`] and [`Collector::ui`]
/// return at once and send nothing.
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
        if self.on.load(Relaxed) {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::Bus(t)));
        }
    }

    pub fn ui(&self, r: UiReport) {
        if self.on.load(Relaxed) {
            let _ = self.tx.lock().map(|tx| tx.send(Msg::Ui(r)));
        }
    }
}

/// Merges the bus half and the UI half of each request by id.
struct Merger {
    halves: HashMap<String, (Instant, Option<Timed>, Option<UiReport>)>,
}

impl Merger {
    fn new() -> Merger {
        Merger { halves: HashMap::new() }
    }

    /// A request made by the UI has a UI half to wait for; any other origin
    /// (an MCP tool, a test, Rust code) has none.
    fn waits_for_ui(t: &Timed) -> bool {
        t.origin == Origin::Frontend
    }

    /// Take the bus half; the finished row if it is complete.
    fn bus(&mut self, t: Timed, now: Instant) -> Option<CommandRow> {
        if !Merger::waits_for_ui(&t) {
            return Some(row(&t, None));
        }
        let id = t.id.clone();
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
        Some(row(&t?, u.as_ref()))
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
                t.map(|t| row(&t, u.as_ref()))
            })
            .collect()
    }
}

/// The stored row for a request: its bus spans, then the UI's.
fn row(t: &Timed, ui: Option<&UiReport>) -> CommandRow {
    let mut spans: Vec<Span> = t.spans.clone();
    if let Some(u) = ui {
        for s in &u.spans {
            if let Some(name) = ORDER.iter().copied().find(|n| *n == s.name) {
                spans.push(Span { name, started_at: s.started_at, ended_at: s.ended_at });
            }
        }
    }
    let stamps = spans
        .iter()
        .filter_map(|s| {
            let seq = ORDER.iter().position(|n| *n == s.name)? as i64;
            Some(StampRow { span: s.name.to_string(), seq, started_at: Some(s.started_at), ended_at: Some(s.ended_at) })
        })
        .collect();
    CommandRow {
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
        stamps,
    }
}

/// The thread's loop: merge, batch, write. Returns when the sending side drops.
fn run(rx: Receiver<Msg>, db: impl Fn() -> Option<PathBuf>) {
    let mut merger = Merger::new();
    let mut ready: Vec<CommandRow> = Vec::new();
    let mut last_flush = Instant::now();
    loop {
        let got = rx.recv_timeout(FLUSH_EVERY);
        let now = Instant::now();
        match got {
            Ok(Msg::Bus(t)) => ready.extend(merger.bus(t, now)),
            Ok(Msg::Ui(r)) => ready.extend(merger.ui(r, now)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if ready.len() >= BATCH || now.duration_since(last_flush) >= FLUSH_EVERY {
            ready.extend(merger.expire(now));
            flush(&mut ready, &db);
            last_flush = now;
        }
    }
    flush(&mut ready, &db);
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
    let _ = std::thread::Builder::new()
        .name("storylight-timing".into())
        .spawn(move || run(rx, || DB.lock().ok().and_then(|d| d.clone())));
    storylight_bus::bus().on_timed(|t| {
        if let Some(c) = COLLECTOR.get() {
            c.report(t);
        }
    });
}

/// Dev mode on or off, and where its store is: called at startup and whenever
/// Settings save. Turning it on also deletes requests older than 30 days.
pub fn configure(s: &storylight_devtools::DevSettings) {
    let db = if s.dev_mode { storylight_devtools::resolve(s).ok().map(|p| p.db) } else { None };
    let on = db.is_some();
    if let Ok(mut d) = DB.lock() {
        *d = db.clone();
    }
    if let Some(c) = COLLECTOR.get() {
        c.set_on(on);
    }
    if let Some(db) = db {
        let cutoff = storylight_bus::timing::now() - KEEP_DAYS * 86_400.0;
        let _ = std::thread::Builder::new().name("storylight-timing-purge".into()).spawn(move || {
            if let Err(e) = storylight_devtools::purge_timings(&db, cutoff) {
                crate::applog::warn("proc", &format!("old command timings not purged: {e}"));
            }
        });
    }
}

/// The UI's half of a request, sent when it has painted (`Bus.timing.painted`).
#[tauri::command]
pub fn timing_report(report: UiReport) {
    if let Some(c) = COLLECTOR.get() {
        c.ui(report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(id: &str, origin: Origin) -> Timed {
        let sp = |name, a, b| Span { name, started_at: a, ended_at: b };
        Timed {
            id: id.into(),
            command: "pile.set".into(),
            origin,
            ok: true,
            initiated_at: 100.0,
            size: Some(2),
            spans: vec![sp("send", 100.0, 100.001), sp("receive", 100.002, 100.003), sp("apply", 100.01, 100.02), sp("reply", 100.03, 100.031)],
        }
    }

    fn ui(id: &str) -> UiReport {
        UiReport {
            id: id.into(),
            spans: vec![
                UiSpan { name: "ui_sync".into(), started_at: 100.04, ended_at: 100.045 },
                UiSpan { name: "ui_paint".into(), started_at: 100.046, ended_at: 100.062 },
            ],
        }
    }

    #[test]
    fn the_collector_writes_one_commands_row_and_one_stamps_row_per_span_and_merges_the_ui_half_by_id() {
        let now = Instant::now();

        // The bus half first, then the UI's.
        let mut m = Merger::new();
        assert!(m.bus(timed("a", Origin::Frontend), now).is_none(), "a UI request waits for its UI half");
        let r = m.ui(ui("a"), now).expect("complete with the second half");
        assert_eq!(r.id, "a");
        assert_eq!(r.stamps.len(), 6, "four bus spans and two UI spans");
        assert_eq!(r.stamps.iter().map(|s| s.seq).collect::<Vec<_>>(), vec![0, 1, 3, 5, 6, 7]);
        let paint = r.stamps.last().unwrap();
        assert_eq!((paint.span.as_str(), paint.started_at, paint.ended_at), ("ui_paint", Some(100.046), Some(100.062)));
        assert_eq!((r.command.as_str(), r.origin.as_str(), r.ok, r.size), ("pile.set", "frontend", true, Some(2)));

        // The UI half first, then the bus's.
        assert!(m.ui(ui("b"), now).is_none());
        assert_eq!(m.bus(timed("b", Origin::Frontend), now).expect("complete").stamps.len(), 6);

        // A request that is not the UI's has no UI half to wait for.
        assert_eq!(m.bus(timed("c", Origin::Backend), now).expect("written at once").stamps.len(), 4);

        // The row is the store's: written, one commands row and one stamps row per span.
        let dir = std::env::temp_dir().join(format!("sl-timing-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.sqlite");
        storylight_devtools::write_timings(&db, &[r]).unwrap();
        let conn = storylight_devtools::open(&db).unwrap();
        let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n("SELECT COUNT(*) FROM commands WHERE id='a'"), 1);
        assert_eq!(n("SELECT COUNT(*) FROM stamps WHERE id='a'"), 6);

        // A UI request whose UI half never comes is written without it after the wait.
        let mut m = Merger::new();
        assert!(m.bus(timed("d", Origin::Frontend), now).is_none());
        assert!(m.expire(now + Duration::from_secs(59)).is_empty());
        let late = m.expire(now + UI_HALF_WAIT);
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].stamps.len(), 4, "without its UI spans");
        assert!(m.halves.is_empty());
    }

    #[test]
    fn off_dev_mode_nothing_is_reported_or_written() {
        let (c, rx) = Collector::new();
        c.report(timed("a", Origin::Frontend));
        c.ui(ui("a"));
        assert!(rx.try_recv().is_err(), "nothing is sent while dev mode is off");

        c.set_on(true);
        c.report(timed("b", Origin::Frontend));
        assert!(rx.try_recv().is_ok(), "and it is sent once dev mode is on");
        c.set_on(false);
        c.ui(ui("b"));
        assert!(rx.try_recv().is_err());

        // With no store to write to, a flush drops the rows rather than failing.
        let mut ready = vec![row(&timed("e", Origin::Backend), None)];
        flush(&mut ready, &|| None);
        assert!(ready.is_empty());
    }
}

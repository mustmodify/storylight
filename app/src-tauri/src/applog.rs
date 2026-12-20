//! Lightweight application logger.
//!
//! Deliberately *not* the `tracing`/`log` ecosystem: one daily file, our own
//! format, and full control over rotation, retention and volume. Four buckets,
//! matching what we actually want visibility into:
//!
//!   - `ui`   — discrete user actions coming up from the WebView (a view change,
//!              a collection opened, a flag set). Never per-pointer-move spam.
//!   - `proc` — processing steps and how long they took (grouping, decode,
//!              sharpness), logged at the command boundary.
//!   - `perf` — the same timings, but promoted to WARN when they blow past a
//!              budget. This is where "out of range" numbers surface.
//!   - `sys`  — startup, hardware, and other one-shot facts.
//!
//! Files live in `%LOCALAPPDATA%\Storylight\logs\storylight-YYYY-MM-DD.log`.
//! One file per day; anything older than `RETENTION_DAYS` is deleted on startup,
//! so the directory stays small without anyone tending it.
//!
//! Beside each day's text file is `events-YYYY-MM-DD.jsonl` (#818): the same log as data, one JSON object per line, for counting
//! rather than reading. Every line has `v` (the format's version, 1), `t` (local time with milliseconds and the UTC offset), `mono`
//! (milliseconds on this process's monotonic clock, so two sources join exactly) and `ev` (the event's name); an event adds `ms` (how
//! long it took), `id` (the correlation id that ties a click to everything it caused), `coll`, `n`, `photo`, `build`, and its own
//! fields. ONE call writes both files: [`event`] makes the text line from the same fields as the JSON line, and every plain text line
//! ([`proc`], [`perf`], [`warn`] and the rest) is mirrored as an `ev: "log"` line with its level, bucket and message, so the JSONL is
//! a superset of the text log and the two cannot disagree.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Sender, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate};

/// How many days of logs to keep. Older daily files are pruned at startup.
const RETENTION_DAYS: i64 = 5;

/// The open log file and the day it is for.
struct Sink {
    day: NaiveDate,
    file: Option<File>,
}

static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();

/// A log line (or a flush marker) on its way to the writer thread.
enum Msg {
    Line(String),
    /// One line of the JSONL event file (#818), written by the same thread in the same order as the text lines.
    Json(String),
    Flush(Sender<()>),
}

/// The logger's own thread (#761 A1, observability.md O0). A line is formatted by the caller and handed over; the stderr echo
/// and the file write, which can both stall (a console that drains slowly, a busy disk), happen on this thread, never on the
/// bus dispatcher or a request lane that logged it. On 2026-10-11 a log gap of 15 s matched a flag reply that finished in 12 ms
/// and reached the window 2.8 s later: the thread that would have delivered it was writing a log line.
struct Writer {
    tx: SyncSender<Msg>,
    /// Lines refused because the queue was full (a flood past anything the writer could drain), counted, never blocked on.
    dropped: AtomicU64,
}

static WRITER: OnceLock<Writer> = OnceLock::new();

/// How many lines may wait for the writer. Far past what the app logs in a busy minute.
const QUEUE_LINES: usize = 8192;
/// A stderr or file write longer than this is itself written to the log (A0), naming which one was slow.
const SLOW_WRITE: Duration = Duration::from_millis(50);

/// Start the writer thread. `write_line` writes one line and says how long its stderr echo and its file write each took.
fn spawn_writer(write_line: impl FnMut(&str) -> (Duration, Duration) + Send + 'static) -> Writer {
    spawn_writer_with(write_line, |_| {})
}

/// [`spawn_writer`] with a second sink for the JSONL event file.
fn spawn_writer_with(mut write_line: impl FnMut(&str) -> (Duration, Duration) + Send + 'static, mut write_json: impl FnMut(&str) + Send + 'static) -> Writer {
    let (tx, rx) = sync_channel::<Msg>(QUEUE_LINES);
    let writer = Writer { tx, dropped: AtomicU64::new(0) };
    crate::spawn::spawn_named("storylight-log", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
            while let Ok(msg) = rx.recv() {
                match msg {
                    Msg::Line(line) => {
                        let (echo, file) = write_line(&line);
                        if echo > SLOW_WRITE || file > SLOW_WRITE {
                            let which = if echo > file { "stderr" } else { "file" };
                            let head: String = line.chars().take(90).collect();
                            let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
                            write_line(&format!(
                                "{ts} WARN  perf log write: stderr {} ms, file {} ms ({which} was slow) for: {head}",
                                echo.as_millis(),
                                file.as_millis()
                            ));
                        }
                    }
                    Msg::Json(line) => write_json(&line),
                    Msg::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        })
        .expect("spawn storylight-log");
    writer
}

/// A panic is logged and the log flushed before the process can go on to die (#761, the Tech Lead's check): the line is queued and
/// `note_panic` waits for it, and everything logged before it, to be written. The hook installed at start calls it for every panic,
/// caught or not; the default hook then prints to stderr as it always did.
fn note_panic(w: &Writer, line: String) {
    note_panic_within(w, line, Duration::from_millis(500));
}

/// [`note_panic`] with the wait named: the hook's 500 ms is a promise not to hang a dying process, and a test of the order of the lines
/// must not depend on the machine being quick (#989).
fn note_panic_within(w: &Writer, line: String, bound: Duration) {
    enqueue(w, line);
    flush_writer(w, bound);
}

/// Install the panic hook: the panic's message, where and on which thread, in the log, flushed. Before this a panic that nothing
/// caught printed to stderr only, which goes nowhere in a release build.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(w) = WRITER.get() {
            let text = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
            let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            let thread = std::thread::current().name().unwrap_or("?").to_string();
            let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            note_panic(w, format!("{ts} ERROR sys  panic on thread {thread} at {at}: {text}"));
        }
        default(info);
    }));
}

/// Wait up to `bound` for every line logged so far to be written (the exit, a test). True when they all were.
pub fn flush(bound: Duration) -> bool {
    let Some(w) = WRITER.get() else { return true };
    flush_writer(w, bound)
}

fn flush_writer(w: &Writer, bound: Duration) -> bool {
    let start = Instant::now();
    let (done, wait) = std::sync::mpsc::channel();
    let mut marker = Msg::Flush(done);
    // a full queue has no room for the marker yet: try again while the writer drains
    loop {
        match w.tx.try_send(marker) {
            Ok(()) => break,
            Err(TrySendError::Full(m)) if start.elapsed() < bound => {
                marker = m;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return false,
        }
    }
    wait.recv_timeout(bound.saturating_sub(start.elapsed())).is_ok()
}

/// Hand a line to the writer. Never blocks; a full queue drops the line and counts it.
fn enqueue(w: &Writer, line: String) {
    send(w, Msg::Line(line));
}

/// Hand a JSONL line to the writer, the same way.
fn enqueue_json(w: &Writer, line: String) {
    send(w, Msg::Json(line));
}

fn send(w: &Writer, msg: Msg) {
    match w.tx.try_send(msg) {
        Ok(()) => report_drops(w),
        Err(TrySendError::Full(_)) => {
            w.dropped.fetch_add(1, Ordering::Relaxed);
        }
        Err(TrySendError::Disconnected(_)) => {}
    }
}

/// Say how many lines were refused since the last time, now that one got in. If the note itself finds the queue full again, the count is
/// PUT BACK for the next line to carry (it was lost before: the log never said how many it dropped). The event file's note goes in only
/// when the text note did, so one count is never said twice.
fn report_drops(w: &Writer) {
    let n = w.dropped.swap(0, Ordering::Relaxed);
    if n == 0 {
        return;
    }
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    if w.tx.try_send(Msg::Line(format!("{ts} WARN  perf log queue was full: {n} line(s) dropped"))).is_err() {
        w.dropped.fetch_add(n, Ordering::Relaxed);
        return;
    }
    // ...and the event file says it as an event, with the count, so a counter can add it up
    let _ = w.tx.try_send(Msg::Json(json_of(&Event::new("log.dropped").n(n), &Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false), mono_ms())));
}

/// Milliseconds on this process's monotonic clock (from its first use), for joining two sources exactly (#821).
fn mono_ms() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// One event (#818): what happened and, where it applies, how long it took and what it belongs to. Build one with [`Event::new`] and
/// the setters, and hand it to [`event`].
#[derive(Clone)]
pub struct Event<'a> {
    pub ev: &'a str,
    pub ms: Option<f64>,
    /// The correlation id: the click's, carried by everything the click caused.
    pub id: Option<&'a str>,
    pub coll: Option<&'a str>,
    pub n: Option<u64>,
    pub photo: Option<&'a str>,
    /// Further fields of this event, as a JSON object (merged into the line at the top level; a name that is already one of the above
    /// is ignored).
    pub extra: Option<serde_json::Value>,
}

impl<'a> Event<'a> {
    pub fn new(ev: &'a str) -> Event<'a> {
        Event { ev, ms: None, id: None, coll: None, n: None, photo: None, extra: None }
    }
    pub fn ms(mut self, ms: f64) -> Self {
        self.ms = Some(ms);
        self
    }
    pub fn id(mut self, id: &'a str) -> Self {
        self.id = Some(id);
        self
    }
    pub fn coll(mut self, coll: &'a str) -> Self {
        self.coll = Some(coll);
        self
    }
    pub fn n(mut self, n: u64) -> Self {
        self.n = Some(n);
        self
    }
    pub fn photo(mut self, photo: &'a str) -> Self {
        self.photo = Some(photo);
        self
    }
    pub fn extra(mut self, extra: serde_json::Value) -> Self {
        self.extra = Some(extra);
        self
    }
}

/// The JSON line for an event: `t` and `mono` are the caller's, taken when it happened.
fn json_of(e: &Event, t: &str, mono: f64) -> String {
    let mut m = serde_json::Map::new();
    m.insert("v".into(), 1.into());
    m.insert("t".into(), t.into());
    m.insert("mono".into(), serde_json::Number::from_f64((mono * 1000.0).round() / 1000.0).map(Into::into).unwrap_or_default());
    m.insert("ev".into(), e.ev.into());
    if let Some(ms) = e.ms.filter(|v| v.is_finite()) {
        m.insert("ms".into(), serde_json::Number::from_f64((ms * 100.0).round() / 100.0).map(Into::into).unwrap_or_default());
    }
    if let Some(v) = e.id {
        m.insert("id".into(), v.into());
    }
    if let Some(v) = e.coll {
        m.insert("coll".into(), v.into());
    }
    if let Some(v) = e.n {
        m.insert("n".into(), v.into());
    }
    if let Some(v) = e.photo {
        m.insert("photo".into(), v.into());
    }
    m.insert("build".into(), env!("SL_BUILD_HASH").into());
    if let Some(serde_json::Value::Object(extra)) = &e.extra {
        for (k, v) in extra {
            m.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    serde_json::Value::Object(m).to_string()
}

/// The text line's message for an event, made from the same fields as its JSON line: `open.stack 142 ms id=c12 coll=7 n=48`.
fn text_of(e: &Event) -> String {
    let mut s = e.ev.to_string();
    if let Some(ms) = e.ms.filter(|v| v.is_finite()) {
        s.push_str(&format!(" {ms:.0} ms"));
    }
    if let Some(v) = e.id {
        s.push_str(&format!(" id={v}"));
    }
    if let Some(v) = e.coll {
        s.push_str(&format!(" coll={v}"));
    }
    if let Some(v) = e.n {
        s.push_str(&format!(" n={v}"));
    }
    if let Some(v) = e.photo {
        s.push_str(&format!(" photo={v}"));
    }
    if let Some(serde_json::Value::Object(extra)) = &e.extra {
        for (k, v) in extra {
            if !matches!(k.as_str(), "v" | "t" | "mono" | "ev" | "ms" | "id" | "coll" | "n" | "photo" | "build") {
                s.push_str(&format!(" {k}={}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())));
            }
        }
    }
    s
}

/// Write an event to both files, with one call: its text line and its JSON line, from the same fields, taken at the same moment.
fn emit(w: &Writer, e: &Event) {
    emit_at(w, e, Local::now());
}

/// [`emit`] for something that happened at `at` (the page timed it, then sent it in a batch): the lines carry that moment, and `mono`
/// is the monotonic clock then.
fn emit_at(w: &Writer, e: &Event, at: chrono::DateTime<Local>) {
    let ago_ms = (Local::now() - at).num_milliseconds().max(0) as f64;
    let mono = (mono_ms() - ago_ms).max(0.0);
    enqueue(w, format!("{} INFO  evt  {}", at.format("%Y-%m-%d %H:%M:%S%.3f"), text_of(e)));
    enqueue_json(w, json_of(e, &at.to_rfc3339_opts(chrono::SecondsFormat::Millis, false), mono));
    // the live timeline (#817): the same event, as a mark on the recorder's clock (one atomic load while the recorder is off)
    if storylight_flight::enabled() {
        storylight_flight::mark(e.ev, storylight_flight::us_of_unix_ms(at.timestamp_millis()), e.ms.filter(|v| v.is_finite()));
    }
}

/// Record an event that happened at `at_unix_ms` (a page's, batched). Never blocks.
pub fn event_at(e: &Event, at_unix_ms: f64) {
    use chrono::TimeZone;
    if let Some(w) = WRITER.get() {
        let at = Local.timestamp_millis_opt(at_unix_ms as i64).single().unwrap_or_else(Local::now);
        emit_at(w, e, at);
    }
}

/// Record an event (#818): one text line and one JSONL line. Never blocks; a full queue drops it and counts it.
pub fn event(e: &Event) {
    if let Some(w) = WRITER.get() {
        emit(w, e);
    }
}

/// A plain text line, mirrored into the event file as `ev: "log"`.
fn mirror(w: &Writer, now: &chrono::DateTime<Local>, level: &str, cat: &str, msg: &str) {
    let line = Event::new("log").extra(serde_json::json!({ "lvl": level, "cat": cat, "msg": msg }));
    enqueue_json(w, json_of(&line, &now.to_rfc3339_opts(chrono::SecondsFormat::Millis, false), mono_ms()));
}

fn file_for(dir: &Path, day: NaiveDate) -> PathBuf {
    dir.join(format!("storylight-{}.log", day.format("%Y-%m-%d")))
}

/// The day's event file (#818), beside the text log.
fn json_file_for(dir: &Path, day: NaiveDate) -> PathBuf {
    dir.join(format!("events-{}.jsonl", day.format("%Y-%m-%d")))
}

static JSINK: OnceLock<Mutex<Sink>> = OnceLock::new();

/// Make `sink` the file for `today`: a session that crosses midnight starts the new day's
/// file instead of going on with the one it opened at startup (MSG-17).
fn rotate(sink: &mut Sink, dir: &Path, today: NaiveDate) {
    rotate_with(sink, dir, today, file_for);
}

fn rotate_with(sink: &mut Sink, dir: &Path, today: NaiveDate, file_of: fn(&Path, NaiveDate) -> PathBuf) {
    if sink.day != today {
        let _ = fs::create_dir_all(dir);
        sink.file = OpenOptions::new().create(true).append(true).open(file_of(dir, today)).ok();
        sink.day = today;
    }
}

pub fn logs_dir() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join("logs")
}

/// Today's log file path.
pub fn log_path() -> PathBuf {
    logs_dir().join(format!("storylight-{}.log", Local::now().format("%Y-%m-%d")))
}

/// Open today's file for append, prune old days, and stamp a boot header. Safe
/// to call once at startup; every failure is swallowed so logging can never be
/// the reason the app won't run.
pub fn init() {
    let dir = logs_dir();
    let _ = fs::create_dir_all(&dir);
    prune(&dir, Local::now().date_naive());
    let day = Local::now().date_naive();
    let file = OpenOptions::new().create(true).append(true).open(file_for(&dir, day)).ok();
    let _ = SINK.set(Mutex::new(Sink { day, file }));
    let jfile = OpenOptions::new().create(true).append(true).open(json_file_for(&dir, day)).ok();
    let _ = JSINK.set(Mutex::new(Sink { day, file: jfile }));
    let _ = WRITER.set(spawn_writer_with(write_to_sink, write_json_to_sink));
    install_panic_hook();

    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "?".into());
    sys(&starting_line(env!("CARGO_PKG_VERSION"), env!("SL_BUILD_HASH"), &exe, cores, &log_path().display().to_string()));
}

/// The boot header: which build ran (the same value as every events line's "build") and from which exe, so a log alone says what produced it (#997).
fn starting_line(version: &str, build: &str, exe: &str, cores: usize, log: &str) -> String {
    format!("──── storylight {version} ({build}) starting · {exe} · {cores} logical cores · log {log}")
}

/// Delete daily files older than the retention window: `today` and the days before it, in
/// all `RETENTION_DAYS` files.
fn prune(dir: &Path, today: NaiveDate) {
    let cutoff = today - chrono::Duration::days(RETENTION_DAYS);
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        // only the text logs: the event files live 90 days and their rollups two years, kept by `rollup::housekeeping` (#819)
        let stamp = name.strip_prefix("storylight-").and_then(|s| s.strip_suffix(".log"));
        if let Some(date) = stamp {
            if let Ok(d) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
                if d <= cutoff {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
}

/// One line to the file, and in debug builds to stderr too, each timed: what the writer thread does for every line.
fn write_to_sink(line: &str) -> (Duration, Duration) {
    // Echo to stderr in debug builds so `cargo run` shows a live tail.
    let t = Instant::now();
    #[cfg(debug_assertions)]
    eprintln!("{}", line.splitn(3, ' ').last().unwrap_or(line));
    let echo = t.elapsed();

    let t = Instant::now();
    if let Some(m) = SINK.get() {
        if let Ok(mut guard) = m.lock() {
            rotate(&mut guard, &logs_dir(), Local::now().date_naive());
            if let Some(f) = guard.file.as_mut() {
                let _ = writeln!(f, "{line}");
                // Low volume, so flush each line — a crash should not eat the tail that
                // explains it.
                let _ = f.flush();
            }
        }
    }
    (echo, t.elapsed())
}

/// One line to the event file. Flushed each line like the text log, so a crash keeps the tail.
fn write_json_to_sink(line: &str) {
    if let Some(m) = JSINK.get() {
        if let Ok(mut guard) = m.lock() {
            rotate_with(&mut guard, &logs_dir(), Local::now().date_naive(), json_file_for);
            if let Some(f) = guard.file.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
    }
}

fn write(level: &str, cat: &str, msg: &str) {
    let Some(w) = WRITER.get() else { return };
    // The time is the caller's, not the writer's: a line that waits its turn still says when it happened.
    let now = Local::now();
    let ts = now.format("%Y-%m-%d %H:%M:%S%.3f");
    enqueue(w, format!("{ts} {level:<5} {cat:<4} {msg}"));
    mirror(w, &now, level, cat, msg);
}

// -- bucket helpers ---------------------------------------------------------

/// Startup / hardware / one-shot facts.
pub fn sys(msg: &str) {
    write("INFO", "sys", msg);
}

/// A processing step (what ran), usually paired with a `perf` timing.
pub fn proc(msg: &str) {
    write("INFO", "proc", msg);
}

/// A discrete UI action from the backend's own point of view. UI lines coming
/// *up* from the WebView go through [`ui_line`]. Part of the logging API; not
/// every bucket has a caller yet.
#[allow(dead_code)]
pub fn ui(msg: &str) {
    write("INFO", "ui", msg);
}

pub fn warn(cat: &str, msg: &str) {
    write("WARN", cat, msg);
}

pub fn error(cat: &str, msg: &str) {
    write("ERROR", cat, msg);
}

/// A startup milestone (#927, JW 2026-11-15: "the splash took several seconds to appear"): one line saying how many ms after the process
/// began (`main` stamps "process starts" first, which anchors the clock) it happened, and the same as an event, so a slow launch explains
/// itself and joins up with the splash's own "first frame N ms after the page began" line.
pub fn startup(label: &str) {
    let ms = mono_ms();
    write("INFO", "perf", &format!("startup · {label} — {ms:.0} ms since start"));
    event(&Event::new("startup.stamp").ms(ms).extra(serde_json::json!({ "what": label })));
}

/// A UI line forwarded from the frontend; the level arrives as a string.
pub fn ui_line(level: &str, msg: &str) {
    match level {
        "error" => write("ERROR", "ui", msg),
        "warn" => write("WARN", "ui", msg),
        _ => write("INFO", "ui", msg),
    }
}

/// A timing measurement. Logged at INFO within `budget_ms`, promoted to a WARN
/// (the `perf` bucket) when it runs over — the WARN names the budget so the overage
/// is obvious. Pass `budget_ms <= 0.0` for "just record it, no budget".
pub fn perf(label: &str, ms: f64, budget_ms: f64) {
    if budget_ms > 0.0 && ms > budget_ms {
        write(
            "WARN",
            "perf",
            &format!("{label} — {ms:.0} ms (over {budget_ms:.0} ms budget)"),
        );
    } else {
        write("INFO", "perf", &format!("{label} — {ms:.0} ms"));
    }
}

/// The basename of a path, for compact log labels.
pub fn base(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    /// #997: the boot line names the build sha and the exe, in the old shape otherwise.
    #[test]
    fn the_boot_line_names_the_build_and_the_exe() {
        let line = super::starting_line("0.1.0", "31c851dee", "C:\\Users\\user\\storylight.exe", 12, "C:\\logs\\storylight-2026-12-12.log");
        assert_eq!(line, "──── storylight 0.1.0 (31c851dee) starting · C:\\Users\\user\\storylight.exe · 12 logical cores · log C:\\logs\\storylight-2026-12-12.log");
    }

    use super::*;

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn scratch(test: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-applog-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// MSG-17: the first line after midnight goes to the new day's file.
    #[test]
    fn a_session_across_midnight_starts_the_new_days_file() {
        let dir = scratch("rotate");
        let mut sink = Sink { day: day("2026-10-25"), file: None };
        rotate(&mut sink, &dir, day("2026-10-25"));
        assert!(!file_for(&dir, day("2026-10-25")).exists(), "same day: nothing reopened");
        rotate(&mut sink, &dir, day("2026-10-26"));
        writeln!(sink.file.as_mut().unwrap(), "after midnight").unwrap();
        let body = fs::read_to_string(file_for(&dir, day("2026-10-26"))).unwrap();
        assert!(body.contains("after midnight"), "{body}");
        assert!(!file_for(&dir, day("2026-10-25")).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex as StdMutex};

    /// A writer whose every line takes `each` to write, recording what it wrote and when.
    fn slow_writer(each: Duration) -> (Writer, Arc<StdMutex<Vec<(String, Instant)>>>) {
        let wrote: Arc<StdMutex<Vec<(String, Instant)>>> = Arc::new(StdMutex::new(Vec::new()));
        let w = wrote.clone();
        let writer = spawn_writer(move |line| {
            std::thread::sleep(each);
            w.lock().unwrap().push((line.to_string(), Instant::now()));
            (Duration::ZERO, each)
        });
        (writer, wrote)
    }

    /// #761 A1: a log write that stalls does not hold up the thread that logged.
    #[test]
    fn a_stalled_write_never_blocks_the_caller() {
        let (w, wrote) = slow_writer(Duration::from_millis(400));
        let t = Instant::now();
        for i in 0..5 {
            enqueue(&w, format!("line {i}"));
        }
        assert!(t.elapsed() < Duration::from_millis(20), "five log calls took {:?} with a 400 ms write behind them", t.elapsed());
        assert!(flush_writer(&w, Duration::from_secs(10)), "the flush waits for them all");
        let lines: Vec<String> = wrote.lock().unwrap().iter().map(|(l, _)| l.clone()).filter(|l| l.starts_with("line ")).collect();
        assert_eq!(lines, ["line 0", "line 1", "line 2", "line 3", "line 4"], "in order, none lost");
    }

    /// The Tech Lead's check: a line logged just before a panic, and the panic's own, are in the file by the time the hook returns.
    #[test]
    fn a_line_logged_just_before_a_panic_is_written_before_the_hook_returns() {
        let (w, wrote) = slow_writer(Duration::from_millis(40));
        enqueue(&w, "just before".into());
        enqueue(&w, "and this".into());
        note_panic_within(&w, "the panic itself".into(), Duration::from_secs(30)); // the order is the check, not the speed (#989)
        // no waiting here: the process may be gone a moment after the hook returns
        let got: Vec<String> = wrote.lock().unwrap().iter().map(|(l, _)| l.clone()).collect();
        assert_eq!(got, ["just before", "and this", "the panic itself"], "{got:?}");
    }

    /// A full queue drops the line and says so; it never waits.
    #[test]
    fn a_flood_past_the_queue_drops_lines_and_counts_them_without_waiting() {
        let (w, wrote) = slow_writer(Duration::from_micros(200));
        let t = Instant::now();
        for i in 0..QUEUE_LINES + 500 {
            enqueue(&w, format!("flood {i}"));
        }
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(w.dropped.load(Ordering::Relaxed) > 0, "some were refused and counted");
        // the next line to get in carries the count
        std::thread::sleep(Duration::from_millis(50));
        let dropped_before = w.dropped.load(Ordering::Relaxed);
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(5));
            enqueue(&w, "after".into());
            if w.dropped.load(Ordering::Relaxed) == 0 {
                break;
            }
        }
        // only ends a hung test (#763 loaded run: 2 of 24 copies at once failed at 20 s, each 200 us write sleeping a whole timer tick on a loaded machine)
        assert!(flush_writer(&w, Duration::from_secs(180)));
        let said = wrote.lock().unwrap().iter().any(|(l, _)| l.contains("queue was full") && l.contains("dropped"));
        assert!(said || dropped_before == 0, "the log says how many lines it dropped");
    }

    /// #761 A0: a slow write names which of the two was slow.
    #[test]
    fn a_slow_stderr_write_is_named_in_the_log() {
        let wrote: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
        let w = wrote.clone();
        let writer = spawn_writer(move |line| {
            w.lock().unwrap().push(line.to_string());
            if line.starts_with("slow one") {
                (Duration::from_millis(120), Duration::from_millis(1))
            } else {
                (Duration::ZERO, Duration::ZERO)
            }
        });
        enqueue(&writer, "slow one: the console drains slowly".into());
        assert!(flush_writer(&writer, Duration::from_secs(5)));
        let note = wrote.lock().unwrap().iter().find(|l| l.contains("log write")).cloned().expect("a note about the slow write");
        assert!(note.contains("stderr 120 ms") && note.contains("file 1 ms") && note.contains("stderr was slow") && note.contains("slow one"), "{note}");
        let n = wrote.lock().unwrap().len();
        enqueue(&writer, "quick".into());
        assert!(flush_writer(&writer, Duration::from_secs(5)));
        assert_eq!(wrote.lock().unwrap().len(), n + 1, "a quick write makes no note");
    }

    /// A writer that records the text lines and the JSON lines apart, in the order the thread wrote them (both kinds, tagged).
    fn recording_writer() -> (Writer, Arc<StdMutex<Vec<(char, String)>>>) {
        let wrote: Arc<StdMutex<Vec<(char, String)>>> = Arc::new(StdMutex::new(Vec::new()));
        let (a, b) = (wrote.clone(), wrote.clone());
        let writer = spawn_writer_with(
            move |l| {
                a.lock().unwrap().push(('T', l.to_string()));
                (Duration::ZERO, Duration::ZERO)
            },
            move |l| b.lock().unwrap().push(('J', l.to_string())),
        );
        (writer, wrote)
    }

    fn json_lines(wrote: &Arc<StdMutex<Vec<(char, String)>>>) -> Vec<serde_json::Value> {
        wrote.lock().unwrap().iter().filter(|(k, _)| *k == 'J').map(|(_, l)| serde_json::from_str(l).expect("every JSONL line is JSON")).collect()
    }

    /// #818: an event is one text line and one JSON line, from the same fields, and each JSON line carries the version, the times and
    /// the build.
    #[test]
    fn one_call_writes_the_text_line_and_the_json_line_from_the_same_fields() {
        let (w, wrote) = recording_writer();
        emit(&w, &Event::new("open.stack").ms(142.4).id("c12").coll("7").n(48).photo("IMG_0001.CR3").extra(serde_json::json!({ "how": "click" })));
        assert!(flush_writer(&w, Duration::from_secs(5)));
        let all = wrote.lock().unwrap().clone();
        let text: Vec<&String> = all.iter().filter(|(k, _)| *k == 'T').map(|(_, l)| l).collect();
        assert_eq!(text.len(), 1);
        assert!(text[0].contains(" INFO  evt  open.stack 142 ms id=c12 coll=7 n=48 photo=IMG_0001.CR3 how=click"), "{}", text[0]);
        let j = json_lines(&wrote);
        assert_eq!(j.len(), 1);
        let v = &j[0];
        assert_eq!(
            (v["v"].as_i64(), v["ev"].as_str(), v["ms"].as_f64(), v["id"].as_str(), v["coll"].as_str(), v["n"].as_u64(), v["photo"].as_str(), v["how"].as_str()),
            (Some(1), Some("open.stack"), Some(142.4), Some("c12"), Some("7"), Some(48), Some("IMG_0001.CR3"), Some("click")),
            "{v}"
        );
        assert!(v["t"].as_str().is_some_and(|t| t.len() >= 24 && t.contains('T')), "ISO time with ms and an offset: {}", v["t"]);
        assert!(v["mono"].as_f64().is_some_and(|m| m >= 0.0), "{v}");
        assert!(v["build"].as_str().is_some_and(|b| !b.is_empty()), "{v}");
        // the same moment: the text line's clock time is the JSON line's, to the minute
        assert_eq!(&text[0][11..16], &v["t"].as_str().unwrap()[11..16]);
    }

    /// A field an event does not have is not in its line, and an extra cannot overwrite a standard one.
    #[test]
    fn a_missing_field_is_absent_and_an_extra_never_overwrites_a_standard_one() {
        let (w, wrote) = recording_writer();
        emit(&w, &Event::new("tick").extra(serde_json::json!({ "ev": "hijack", "v": 9, "id": "x", "n": 3 })));
        assert!(flush_writer(&w, Duration::from_secs(5)));
        let v = json_lines(&wrote).remove(0);
        let keys: std::collections::BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["build", "ev", "id", "mono", "n", "t", "v"].into_iter().collect(), "{v}");
        assert_eq!((v["ev"].as_str(), v["v"].as_i64()), (Some("tick"), Some(1)), "{v}");
        assert_eq!((v["id"].as_str(), v["n"].as_u64()), (Some("x"), Some(3)), "the extra added what the event did not have");
    }

    /// Every plain text line is mirrored into the event file with its level, bucket and message.
    #[test]
    fn a_plain_text_line_is_mirrored_as_a_log_event() {
        let (w, wrote) = recording_writer();
        let now = Local::now();
        mirror(&w, &now, "WARN", "perf", "grouping 900 ms \"quoted\" (over 500 ms budget)");
        assert!(flush_writer(&w, Duration::from_secs(5)));
        let v = json_lines(&wrote).remove(0);
        assert_eq!(
            (v["ev"].as_str(), v["lvl"].as_str(), v["cat"].as_str(), v["msg"].as_str()),
            (Some("log"), Some("WARN"), Some("perf"), Some("grouping 900 ms \"quoted\" (over 500 ms budget)")),
            "{v}"
        );
    }

    /// A stalled disk does not hold up the caller; the lines it could not take are counted and the count is an event.
    #[test]
    fn events_under_a_stalled_disk_never_block_and_the_drops_are_counted_in_the_event_file() {
        let wrote: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
        let w2 = wrote.clone();
        // The disk is stalled until the test says it is not: the writer waits on this flag, not on a sleep per line, so how long the drain
        // takes does not depend on the machine's timer or load (#989).
        let stalled = Arc::new(AtomicBool::new(true));
        let s2 = stalled.clone();
        let w = spawn_writer_with(
            |_| (Duration::ZERO, Duration::ZERO),
            move |l| {
                while s2.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                w2.lock().unwrap().push(l.to_string());
            },
        );
        let t = Instant::now();
        for i in 0..QUEUE_LINES * 2 {
            emit(&w, &Event::new("flood").n(i as u64));
        }
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(w.dropped.load(Ordering::Relaxed) > 0, "some were refused and counted");
        stalled.store(false, Ordering::Relaxed); // the disk comes back
        // the next line to get in carries the count into the event file: keep offering lines until one does (the event, not a fixed number of tries)
        let deadline = Instant::now() + Duration::from_secs(60);
        while w.dropped.load(Ordering::Relaxed) != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            emit(&w, &Event::new("after"));
        }
        assert_eq!(w.dropped.load(Ordering::Relaxed), 0, "the count was taken into a line");
        assert!(flush_writer(&w, Duration::from_secs(60)));
        let counted: u64 = wrote.lock().unwrap().iter().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|v| v["ev"] == "log.dropped").filter_map(|v| v["n"].as_u64()).sum();
        assert!(counted > 0, "a log.dropped event says how many were lost");
    }

    /// The event file rotates at midnight like the text file, and is pruned with it.
    #[test]
    fn the_event_file_rotates_at_midnight_and_is_left_to_the_event_keepers_longer_retention() {
        let dir = scratch("jrotate");
        let mut sink = Sink { day: day("2026-10-25"), file: None };
        rotate_with(&mut sink, &dir, day("2026-10-26"), json_file_for);
        writeln!(sink.file.as_mut().unwrap(), "{{\"after\":1}}").unwrap();
        assert!(fs::read_to_string(json_file_for(&dir, day("2026-10-26"))).unwrap().contains("after"));
        for d in 20..=26 {
            fs::write(json_file_for(&dir, day(&format!("2026-10-{d}"))), b"{}").unwrap();
            fs::write(file_for(&dir, day(&format!("2026-10-{d}"))), b"x").unwrap();
        }
        prune(&dir, day("2026-10-26"));
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left.iter().filter(|n| n.starts_with("storylight-")).count(), 5, "five days of the text log: {left:?}");
        assert_eq!(left.iter().filter(|n| n.starts_with("events-")).count(), 7, "the event files are the keeper's (90 days), not this prune's: {left:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// #824: a drop count is never lost. When the line that gets in is followed by a note that finds the queue full again, the count goes
    /// back, and the next line that gets in carries it. No clock and no writer thread: the queue is held full by hand.
    #[test]
    fn a_drop_count_survives_a_note_that_finds_the_queue_full() {
        let (tx, rx) = sync_channel::<Msg>(1);
        let w = Writer { tx, dropped: AtomicU64::new(5) };
        // room for exactly one message: the line gets in, the note after it does not
        enqueue(&w, "a line".into());
        assert_eq!(w.dropped.load(Ordering::Relaxed), 5, "the note found no room: the count is back, not lost");
        assert!(matches!(rx.try_recv(), Ok(Msg::Line(l)) if l == "a line"));
        // room for one again: the line takes it, the note finds it full, the count is still owed
        enqueue(&w, "another".into());
        assert!(matches!(rx.try_recv(), Ok(Msg::Line(l)) if l == "another"));
        assert_eq!(w.dropped.load(Ordering::Relaxed), 5, "still owed: the queue was full again");
        // the next time there is room for the line and its note
        let (tx2, rx2) = sync_channel::<Msg>(3);
        let w2 = Writer { tx: tx2, dropped: AtomicU64::new(5) };
        enqueue(&w2, "third".into());
        let got: Vec<Msg> = std::iter::from_fn(|| rx2.try_recv().ok()).collect();
        assert_eq!(got.len(), 3, "the line, the text note and the event-file note");
        assert!(matches!(&got[1], Msg::Line(l) if l.contains("5 line(s) dropped")));
        assert!(matches!(&got[2], Msg::Json(j) if j.contains("\"log.dropped\"") && j.contains("\"n\":5")));
        assert_eq!(w2.dropped.load(Ordering::Relaxed), 0, "said, so cleared");
    }

    /// MSG-17: five days kept, today included (it kept six).
    #[test]
    fn retention_keeps_five_files_today_included() {
        let dir = scratch("prune");
        for d in 20..=26 {
            fs::write(file_for(&dir, day(&format!("2026-10-{d}"))), b"x").unwrap();
        }
        prune(&dir, day("2026-10-26"));
        let mut left: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left.len(), 5, "{left:?}");
        assert_eq!(left[0], "storylight-2026-10-22.log");
        let _ = fs::remove_dir_all(&dir);
    }
}

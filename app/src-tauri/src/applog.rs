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
fn spawn_writer(mut write_line: impl FnMut(&str) -> (Duration, Duration) + Send + 'static) -> Writer {
    let (tx, rx) = sync_channel::<Msg>(QUEUE_LINES);
    let writer = Writer { tx, dropped: AtomicU64::new(0) };
    std::thread::Builder::new()
        .name("storylight-log".into())
        .spawn(move || {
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
    enqueue(w, line);
    flush_writer(w, Duration::from_millis(500));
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
    match w.tx.try_send(Msg::Line(line)) {
        Ok(()) => {
            let n = w.dropped.swap(0, Ordering::Relaxed);
            if n > 0 {
                let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
                let _ = w.tx.try_send(Msg::Line(format!("{ts} WARN  perf log queue was full: {n} line(s) dropped")));
            }
        }
        Err(TrySendError::Full(_)) => {
            w.dropped.fetch_add(1, Ordering::Relaxed);
        }
        Err(TrySendError::Disconnected(_)) => {}
    }
}

fn file_for(dir: &Path, day: NaiveDate) -> PathBuf {
    dir.join(format!("storylight-{}.log", day.format("%Y-%m-%d")))
}

/// Make `sink` the file for `today`: a session that crosses midnight starts the new day's
/// file instead of going on with the one it opened at startup (MSG-17).
fn rotate(sink: &mut Sink, dir: &Path, today: NaiveDate) {
    if sink.day != today {
        let _ = fs::create_dir_all(dir);
        sink.file = OpenOptions::new().create(true).append(true).open(file_for(dir, today)).ok();
        sink.day = today;
    }
}

fn logs_dir() -> PathBuf {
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
    let _ = WRITER.set(spawn_writer(write_to_sink));
    install_panic_hook();

    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    sys(&format!(
        "──── storylight {} starting · {} logical cores · log {}",
        env!("CARGO_PKG_VERSION"),
        cores,
        log_path().display()
    ));
}

/// Delete daily files older than the retention window: `today` and the days before it, in
/// all `RETENTION_DAYS` files.
fn prune(dir: &Path, today: NaiveDate) {
    let cutoff = today - chrono::Duration::days(RETENTION_DAYS);
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if let Some(date) = name.strip_prefix("storylight-").and_then(|s| s.strip_suffix(".log")) {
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

fn write(level: &str, cat: &str, msg: &str) {
    let Some(w) = WRITER.get() else { return };
    // The time is the caller's, not the writer's: a line that waits its turn still says when it happened.
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    enqueue(w, format!("{ts} {level:<5} {cat:<4} {msg}"));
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
        note_panic(&w, "the panic itself".into());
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
        assert!(flush_writer(&w, Duration::from_secs(20)));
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

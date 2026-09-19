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
use std::sync::{Mutex, OnceLock};

use chrono::{Local, NaiveDate};

/// How many days of logs to keep. Older daily files are pruned at startup.
const RETENTION_DAYS: i64 = 5;

/// The open log file and the day it is for.
struct Sink {
    day: NaiveDate,
    file: Option<File>,
}

static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();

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

fn write(level: &str, cat: &str, msg: &str) {
    // Echo to stderr in debug builds so `cargo run` shows a live tail.
    #[cfg(debug_assertions)]
    eprintln!("{level:<5} {cat:<4} {msg}");

    let Some(m) = SINK.get() else { return };
    let Ok(mut guard) = m.lock() else { return };
    rotate(&mut guard, &logs_dir(), Local::now().date_naive());
    if let Some(f) = guard.file.as_mut() {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(f, "{ts} {level:<5} {cat:<4} {msg}");
        // Low volume, so flush each line — a crash should not eat the tail that
        // explains it.
        let _ = f.flush();
    }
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

//! Lightweight application logger.
//!
//! Deliberately *not* the `tracing`/`log` ecosystem: one daily file, our own
//! format, and full control over rotation, retention and volume. Three buckets,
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

use chrono::Local;

/// How many days of logs to keep. Older daily files are pruned at startup.
const RETENTION_DAYS: i64 = 5;

static SINK: OnceLock<Mutex<Option<File>>> = OnceLock::new();

fn logs_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight").join("logs")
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
    prune(&dir);
    let file = OpenOptions::new().create(true).append(true).open(log_path()).ok();
    let _ = SINK.set(Mutex::new(file));

    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    sys(&format!(
        "──── storylight {} starting · {} logical cores · log {}",
        env!("CARGO_PKG_VERSION"),
        cores,
        log_path().display()
    ));
}

/// Delete daily files older than the retention window.
fn prune(dir: &Path) {
    let cutoff = Local::now().date_naive() - chrono::Duration::days(RETENTION_DAYS);
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if let Some(date) = name.strip_prefix("storylight-").and_then(|s| s.strip_suffix(".log")) {
            if let Ok(d) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
                if d < cutoff {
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
    if let Some(f) = guard.as_mut() {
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

#[allow(dead_code)]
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
/// (bucket **c**) when it runs over — the WARN names the budget so the overage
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

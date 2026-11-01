//! The flight recorder's triggers (#763 S3, docs/design/observability.md O4): when something was slow, write what ran around it.
//!
//! The ring itself is `storylight_flight` (the last two minutes of spans, in memory), on in EVERY build, dev mode or not (#763). Here the
//! timing collector feeds it the commands it merges and the page's long frames as spans, and a slow one writes the ring's last 30 s as a
//! Chrome-trace file in the app's own data folder (`<local data>/traces`, never beside photos). A storm of slow events writes one file,
//! not one each: at most one automatic trace per [`MIN_GAP`] (a trace asked for is never limited). The folder keeps the newest
//! [`storylight_flight::KEEP_FILES`] files or [`storylight_flight::KEEP_BYTES`], automatic ones deleted first, pruned at startup and
//! after each write. Nothing is written when nothing was slow.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use storylight_devtools::{CommandRow, LongFrame};

/// A command that took longer than this from its start to its last stamp (the paint), end to end, writes a trace.
pub const SLOW_COMMAND_S: f64 = 0.5;
/// A page frame this long writes a trace (shorter ones are only recorded as spans).
pub const LONG_FRAME_MS: f64 = 250.0;
/// How much of the ring a trace holds, back from the slow moment.
pub const WINDOW: Duration = Duration::from_secs(30);
/// The least time between two automatic traces.
pub const MIN_GAP: Duration = Duration::from_secs(60);

/// Writes traces into one folder, at most one per `min_gap`.
pub struct Writer {
    dir: PathBuf,
    min_gap: Duration,
    last: Option<Instant>,
    /// Slow events that came inside the gap and wrote nothing, since the last trace.
    pub suppressed: u32,
}

impl Writer {
    pub fn new(dir: PathBuf, min_gap: Duration) -> Writer {
        Writer { dir, min_gap, last: None, suppressed: 0 }
    }

    /// Write the last [`WINDOW`] of the ring as a trace, saying `reason`, unless one was written within the gap. The path, or None.
    pub fn trigger(&mut self, reason: &str, now: Instant) -> Option<PathBuf> {
        if self.last.is_some_and(|l| now.duration_since(l) < self.min_gap) {
            self.suppressed += 1;
            return None;
        }
        let to = storylight_flight::now_us();
        let from = to.saturating_sub(WINDOW.as_micros() as u64);
        match storylight_flight::write_trace(&self.dir, from, to, &[], reason) {
            Ok(p) => {
                self.last = Some(now);
                self.suppressed = 0;
                crate::applog::proc(&format!("flight trace written: {} ({reason})", p.display()));
                Some(p)
            }
            Err(e) => {
                crate::applog::warn("proc", &format!("flight trace not written: {e}"));
                None
            }
        }
    }
}

impl Writer {
    /// Write a trace now, whatever came before (the on-demand button): the gap does not apply.
    pub fn force(&mut self, reason: &str, now: Instant) -> Option<PathBuf> {
        self.last = None;
        self.trigger(reason, now)
    }
}

/// The folder the traces go to: the app's own data folder, never beside photos.
pub fn traces_dir() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join("traces")
}

/// The reason a trace file says it was written for, read from the head of the file (the writer puts it first).
fn reason_of(path: &std::path::Path) -> String {
    use std::io::Read;
    let mut head = [0u8; 600];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..n]).into_owned();
    head.find("\"reason\":")
        .and_then(|i| serde_json::Deserializer::from_str(&head[i + 9..]).into_iter::<String>().next())
        .and_then(|r| r.ok())
        .unwrap_or_default()
}

/// The newest `limit` trace files in `dir`, newest first: name, path, size, when (unix seconds) and why.
pub fn list_traces(dir: &std::path::Path, limit: usize) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(String, std::fs::Metadata)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?)))
        .filter(|(n, _)| n.starts_with("trace-") && n.ends_with(".json"))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0)); // names sort oldest first, so newest first is the reverse
    files
        .into_iter()
        .take(limit)
        .map(|(name, md)| {
            let path = dir.join(&name);
            let at = md.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            serde_json::json!({ "name": name, "path": path.to_string_lossy(), "bytes": md.len(), "at": at, "reason": reason_of(&path) })
        })
        .collect()
}

/// Delete the traces beyond the folder's caps (at startup; each write prunes too). Traces are caches: nothing to back up.
pub fn prune_at_startup() {
    storylight_flight::prune(&traces_dir(), storylight_flight::KEEP_FILES, storylight_flight::KEEP_BYTES);
}

/// Write a trace on demand now (any build, dev mode or not): the last 30 s of the ring, whatever came before. The path, or why not.
pub fn write_now() -> Result<PathBuf, String> {
    if !storylight_flight::enabled() {
        return Err("The flight recorder is off.".into());
    }
    with_writer(|w| w.force("on demand", Instant::now())).ok_or_else(|| "The trace could not be written (the log says why).".to_string())
}

/// The Efficiency tab's Traces list (dev mode): the newest trace files, and whether the recorder is on.
#[tauri::command]
pub async fn flight_traces_list() -> Result<serde_json::Value, String> {
    crate::tasks::blocking(|| Ok(serde_json::json!({ "on": storylight_flight::enabled(), "dir": traces_dir().to_string_lossy(), "traces": list_traces(&traces_dir(), 20) }))).await
}

/// "Write a trace now": the last 30 s of the ring, whatever came before. The new file's path.
#[tauri::command]
pub async fn flight_trace_now() -> Result<serde_json::Value, String> {
    crate::tasks::blocking(|| {
        let path = write_now()?;
        Ok(serde_json::json!({ "path": path.to_string_lossy(), "name": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }))
    })
    .await
}

/// A request's end-to-end time in seconds: from its start to its last stamp (the UI's paint when it has one). None without stamps.
pub fn command_total_s(row: &CommandRow) -> Option<f64> {
    let last = row.stamps.iter().map(|s| s.at).filter(|a| a.is_finite()).fold(f64::NEG_INFINITY, f64::max);
    (last.is_finite() && row.initiated_at.is_finite()).then(|| (last - row.initiated_at).max(0.0))
}

/// Record `row` as a span in the ring; a slow one writes a trace through `w`. The path written, if one was.
pub fn handle_command(w: &mut Writer, row: &CommandRow, now: Instant) -> Option<PathBuf> {
    let total = command_total_s(row)?;
    storylight_flight::record(
        storylight_flight::intern(&row.command),
        "command",
        storylight_flight::us_of_unix_ms((row.initiated_at * 1000.0) as i64),
        (total * 1e6) as u64,
    );
    (total >= SLOW_COMMAND_S).then(|| w.trigger(&format!("slow command {} ({:.0} ms)", row.command, total * 1000.0), now)).flatten()
}

/// Record the page's long frame as a span; one of [`LONG_FRAME_MS`] or more writes a trace through `w`.
pub fn handle_long_frame(w: &mut Writer, f: &LongFrame, now: Instant) -> Option<PathBuf> {
    if !f.at.is_finite() || !f.duration_ms.is_finite() || f.duration_ms <= 0.0 {
        return None;
    }
    storylight_flight::record("ui.long-frame", "ui", storylight_flight::us_of_unix_ms((f.at * 1000.0) as i64), (f.duration_ms * 1000.0) as u64);
    (f.duration_ms >= LONG_FRAME_MS).then(|| w.trigger(&format!("long frame ({:.0} ms)", f.duration_ms), now)).flatten()
}

static WRITER: Mutex<Option<Writer>> = Mutex::new(None);

fn with_writer<T>(f: impl FnOnce(&mut Writer) -> T) -> T {
    let mut g = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let w = g.get_or_insert_with(|| Writer::new(traces_dir(), MIN_GAP));
    f(w)
}

/// The timing collector's merged command: recorded, and a slow one writes a trace.
pub fn on_command(row: &CommandRow) {
    with_writer(|w| handle_command(w, row, Instant::now()));
}

/// The timing collector's page long frame: recorded, and a long one writes a trace.
pub fn on_long_frame(f: &LongFrame) {
    with_writer(|w| handle_long_frame(w, f, Instant::now()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_devtools::{Context, StampRow};

    fn row(command: &str, took_s: f64) -> CommandRow {
        let start = storylight_bus::timing::now() - took_s;
        CommandRow {
            ctx: Context { focused: None, visible: None, idle_s: None, tasks: None },
            id: format!("id-{command}"),
            command: command.into(),
            origin: "frontend".into(),
            initiated_at: start,
            ok: true,
            size: None,
            lane: "interactive".into(),
            ahead: 0,
            stamps: vec![StampRow { log_event: "input_handling".into(), at: start }, StampRow { log_event: "ui_painted".into(), at: start + took_s }],
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-flight-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn files(dir: &std::path::Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default()
    }

    fn names_in(path: &std::path::Path) -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["traceEvents"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_string()).collect()
    }

    /// #763 S3 (fail first): a forced 400 ms stall writes ONE trace file holding the stalled span and the commands around it.
    #[test]
    fn a_forced_stall_writes_one_trace_with_the_stalled_span_and_the_commands_around_it() {
        let dir = scratch("stall");
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut w = Writer::new(dir.clone(), Duration::from_secs(30));
        let t0 = Instant::now();
        // a command just before, the stall itself (a span that ran 400 ms), a command just after
        assert!(handle_command(&mut w, &row("test.s3.before", 0.05), t0).is_none(), "a quick command writes nothing");
        let started = storylight_flight::now_us().saturating_sub(400_000);
        storylight_flight::record("test.s3.stalled-400ms", "test", started, 400_000);
        assert!(files(&dir).is_empty(), "nothing slow has been reported yet: nothing is written");
        let path = handle_command(&mut w, &row("test.s3.slow", 0.6), t0).expect("a 600 ms command writes a trace");
        assert!(handle_command(&mut w, &row("test.s3.after", 0.04), t0).is_none());
        let names = names_in(&path);
        for want in ["test.s3.stalled-400ms", "test.s3.before", "test.s3.slow"] {
            assert!(names.iter().any(|n| n == want), "{want} is in the trace: {names:?}");
        }
        assert_eq!(files(&dir).len(), 1, "one file");
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(v["otherData"]["reason"].as_str().unwrap().contains("test.s3.slow"), "the file says why it was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With no slow event, nothing is written, however many commands and frames go by.
    #[test]
    fn with_no_slow_event_nothing_is_written() {
        let dir = scratch("quiet");
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut w = Writer::new(dir.clone(), Duration::from_secs(30));
        for i in 0..20 {
            assert!(handle_command(&mut w, &row(&format!("test.s3.fast{i}"), 0.1 + i as f64 * 0.01), Instant::now()).is_none());
        }
        let frame = LongFrame { at: storylight_bus::timing::now(), duration_ms: 120.0, blocking_ms: 100.0, render_ms: 10.0, culprit: "x".into(), scripts: "[]".into(), ctx: Context { focused: None, visible: None, idle_s: None, tasks: None } };
        assert!(handle_long_frame(&mut w, &frame, Instant::now()).is_none(), "a 120 ms frame is recorded, not a trigger");
        assert!(!dir.exists() || files(&dir).is_empty());
        assert_eq!(command_total_s(&CommandRow { stamps: vec![], ..row("test.s3.nostamps", 1.0) }), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #763 S5: "Write a trace now" writes whatever came before, and the list shows the newest first with the reason each was written for.
    #[test]
    fn a_trace_on_demand_ignores_the_gap_and_the_list_names_the_reasons_newest_first() {
        let dir = scratch("ondemand");
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut w = Writer::new(dir.clone(), Duration::from_secs(30));
        let t0 = Instant::now();
        let slow = w.trigger("slow command test.s5.slow (700 ms)", t0).expect("the first writes");
        assert!(w.trigger("again", t0).is_none(), "inside the gap");
        let forced = w.force("on demand", t0).expect("on demand ignores the gap");
        assert_ne!(slow, forced);
        let list = list_traces(&dir, 20);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["reason"], "on demand", "newest first");
        assert_eq!(list[1]["reason"], "slow command test.s5.slow (700 ms)");
        assert_eq!(list[0]["path"].as_str().unwrap(), forced.to_string_lossy());
        assert!(list[0]["bytes"].as_u64().unwrap() > 0);
        assert!(list_traces(&dir.join("nothing-here"), 20).is_empty(), "no folder, no traces");
        assert_eq!(list_traces(&dir, 1).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #763 (the Tech Lead's condition 1): ten slow commands in five seconds, on a fake clock, write ONE trace; a minute later the next
    /// one writes; "Write a trace now" is never limited.
    #[test]
    fn ten_slow_commands_in_five_seconds_write_one_trace_and_one_a_minute_later_writes_another() {
        let dir = scratch("ratelimit");
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut w = Writer::new(dir.clone(), MIN_GAP);
        let t0 = Instant::now();
        let written: usize = (0..10u64).filter(|i| handle_command(&mut w, &row(&format!("test.rate{i}"), 0.8), t0 + Duration::from_millis(500 * i)).is_some()).count();
        assert_eq!(written, 1, "ten slow commands in 5 s: one trace");
        assert_eq!(w.suppressed, 9);
        assert_eq!(files(&dir).len(), 1);
        assert!(handle_command(&mut w, &row("test.rate.late", 0.8), t0 + Duration::from_secs(59)).is_none(), "59 s later is still inside the minute");
        assert!(handle_command(&mut w, &row("test.rate.after", 0.8), t0 + Duration::from_secs(61)).is_some(), "a minute later writes again");
        assert!(w.force("on demand", t0 + Duration::from_secs(62)).is_some(), "on demand is never limited");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A storm of slow events writes one trace, not one each; the next one after the gap writes again. A long page frame triggers too.
    #[test]
    fn a_storm_of_slow_events_writes_one_trace_and_the_gap_lets_the_next_through() {
        let dir = scratch("storm");
        let _recorder = storylight_flight::test_lock();
        storylight_flight::set_enabled(true);
        let mut w = Writer::new(dir.clone(), Duration::from_secs(30));
        let t0 = Instant::now();
        assert!(handle_command(&mut w, &row("test.s3.storm1", 0.7), t0).is_some());
        assert!(handle_command(&mut w, &row("test.s3.storm2", 0.9), t0 + Duration::from_secs(1)).is_none());
        let frame = LongFrame { at: storylight_bus::timing::now(), duration_ms: 400.0, blocking_ms: 380.0, render_ms: 10.0, culprit: "x".into(), scripts: "[]".into(), ctx: Context { focused: None, visible: None, idle_s: None, tasks: None } };
        assert!(handle_long_frame(&mut w, &frame, t0 + Duration::from_secs(2)).is_none(), "inside the gap");
        assert_eq!(w.suppressed, 2);
        assert_eq!(files(&dir).len(), 1);
        let later = handle_long_frame(&mut w, &frame, t0 + Duration::from_secs(31)).expect("after the gap a long frame writes");
        assert!(names_in(&later).iter().any(|n| n == "ui.long-frame"), "recorder enabled now: {}; names: {:?}", storylight_flight::enabled(), names_in(&later));
        assert_eq!(w.suppressed, 0);
        assert_eq!(files(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

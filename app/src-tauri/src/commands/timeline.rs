//! The live timeline's read API (#817 S3): what the flight recorder holds of the last seconds, for the Gantt panel (`/gantt`).
//!
//! `flight.timeline.get { seconds?, after_us? }`: the spans and the marks (events) of the last `seconds` (default 30, at most 120), or only
//! those that ended or happened after `after_us` (the `now_us` of the last answer: the panel asks for what is new and keeps the rest it has).
//! Times are microseconds on the recorder's clock; `now_us` is when this answer was made. Read only; nothing here touches the catalog.
//! `on` says whether the recorder is on: with it off the answer is empty and the panel says so.
//!
//! `builds: true` adds the Builds lane: the dev tools' lease store's runs in the window, read-only, only on a machine in dev mode and only
//! when the store exists (#821, S6): any other machine, and a store that is missing or unreadable, gives no builds and no error.

use serde_json::{json, Value};
use storylight_devtools::BuildRun;

use crate::commands::{Ctx, Run};

/// The most spans one answer carries (the newest); `truncated` says some older ones were left out.
pub const MAX_SPANS: usize = 4_000;

pub fn get(c: &Ctx) -> Result<Run, String> {
    let now = storylight_flight::now_us();
    let mut out = answer(&c.msg.payload, now);
    if c.msg.payload.get("builds").and_then(Value::as_bool) == Some(true) && out["on"] == true {
        let (from_us, now_ms) = (out["from_us"].as_u64().unwrap_or(0), storylight_flight::now_unix_ms());
        let from_s = now_ms / 1000 - (now.saturating_sub(from_us) / 1_000_000) as i64 - 1;
        let runs = crate::event_read::runs_between(c.cat, from_s, now_ms / 1000 + 1);
        out["builds"] = builds_json(&runs, now_ms);
    }
    Ok(Run::Done(out))
}

/// The builds as bars on the recorder's clock: `who` (the lease's holder), the command, `s` and `e` in microseconds; a run still going ends now.
pub fn builds_json(runs: &[BuildRun], now_ms: i64) -> Value {
    builds_json_with(runs, now_ms, storylight_flight::us_of_unix_ms)
}

/// [`builds_json`] with the clock conversion passed in (a Unix millisecond to the recorder's microseconds), so a test is not at the mercy of how long
/// the process has been running (a moment before it started is 0).
pub fn builds_json_with(runs: &[BuildRun], now_ms: i64, us_of: impl Fn(i64) -> u64) -> Value {
    Value::Array(
        runs.iter()
            .map(|r| {
                let s = us_of(r.start * 1000);
                let e = us_of(r.end.unwrap_or(now_ms / 1000) * 1000).max(s);
                json!({ "who": r.who, "command": r.command, "s": s, "e": e })
            })
            .collect(),
    )
}

/// The answer for `payload` at `now_us`. Split from [`get`] so a test can fix the clock.
pub fn answer(payload: &Value, now_us: u64) -> Value {
    let seconds = payload.get("seconds").and_then(Value::as_f64).filter(|s| s.is_finite()).unwrap_or(30.0).clamp(1.0, 120.0);
    let from = now_us.saturating_sub((seconds * 1e6) as u64);
    let after = payload.get("after_us").and_then(Value::as_u64);
    let on = storylight_flight::enabled();
    if !on {
        return json!({ "on": false, "now_us": now_us, "from_us": from, "spans": [], "marks": [], "truncated": false });
    }
    let start = after.map_or(from, |a| a.max(from));
    let mut spans = storylight_flight::between(start, now_us);
    if after.is_some() {
        // what is new: spans that ended after the last answer (a span still running was not in the ring then)
        spans.retain(|s| s.end_us() > start);
    }
    let truncated = spans.len() > MAX_SPANS;
    if truncated {
        spans.drain(..spans.len() - MAX_SPANS);
    }
    let marks = storylight_flight::marks_between(if after.is_some() { start.saturating_add(1) } else { start }, now_us);
    json!({
        "on": true,
        "now_us": now_us,
        "from_us": from,
        "spans": spans.iter().map(|s| json!({ "n": s.name, "c": s.cat, "t": s.tid, "s": s.start_us, "d": s.dur_us })).collect::<Vec<_>>(),
        "marks": marks.iter().map(|m| json!({ "n": m.name, "at": m.at_us, "ms": m.ms })).collect::<Vec<_>>(),
        "truncated": truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #817 S6: a fake lease store makes a Builds bar named by its holder; a missing store makes none and no error.
    #[test]
    fn the_builds_lane_reads_the_lease_store_and_a_missing_store_is_no_builds() {
        let dir = std::env::temp_dir().join(format!("sl-timeline-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("dev.db");
        let now_s = storylight_flight::now_unix_ms() / 1000;
        {
            let conn = storylight_devtools::open(&db).expect("the store");
            conn.execute("INSERT INTO leases(agent, worktree_path, command, estimate_min, state, created_at) VALUES ('Dev-9', 'w', 'cargo test', 5, 'released', 1)", []).unwrap();
            conn.execute(&format!("INSERT INTO lease_runs(lease_id, command, started_at, ended_at) VALUES ((SELECT MAX(id) FROM leases), 'cargo test -p storylight', {}, {})", now_s - 20, now_s - 5), []).unwrap();
            conn.execute(&format!("INSERT INTO lease_runs(lease_id, command, started_at) VALUES ((SELECT MAX(id) FROM leases), 'cargo build', {})", now_s - 3), []).unwrap();
        }
        let runs = storylight_devtools::build_runs(&db, now_s - 30, now_s);
        let base = (now_s - 100) * 1000;
        let bars = builds_json_with(&runs, now_s * 1000, |ms| ((ms - base).max(0) as u64) * 1000);
        let bars = bars.as_array().unwrap();
        assert_eq!(bars.len(), 2, "both runs are bars: {bars:?}");
        assert_eq!(bars[0]["who"], "Dev-9");
        assert!(bars[0]["e"].as_u64().unwrap() > bars[0]["s"].as_u64().unwrap() + 10_000_000, "a run's bar is as long as the run");
        assert!(bars[1]["e"].as_u64().unwrap() >= bars[1]["s"].as_u64().unwrap(), "a run still going ends now");
        let none = storylight_devtools::build_runs(&dir.join("missing.db"), 0, i64::MAX / 4);
        assert!(none.is_empty(), "no store, no builds");
        assert_eq!(builds_json(&none, 0), json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #817 S3: the answer holds the spans and marks of the window asked for, only what is new after `after_us`, and is empty with the recorder off.
    #[test]
    fn the_timeline_answers_the_window_what_is_new_and_nothing_when_off() {
        let _lock = storylight_flight::test_lock();
        let was = storylight_flight::enabled();
        storylight_flight::set_enabled(true);
        let now = storylight_flight::now_us() + 60_000_000; // a clock far enough on that the test's own spans are the only ones near it
        let t = now - 10_000_000;
        storylight_flight::record("tl.test.a", "catalog", t, 1_000);
        storylight_flight::record("tl.test.b", "decode", t + 4_000_000, 2_000_000);
        storylight_flight::mark("tl.test.mark", t + 5_000_000, Some(12.0));
        let all = answer(&json!({ "seconds": 20 }), now);
        let named = |v: &Value, key: &str, name: &str| v[key].as_array().unwrap().iter().filter(|x| x["n"] == name).count();
        assert_eq!(all["on"], true);
        assert_eq!((named(&all, "spans", "tl.test.a"), named(&all, "spans", "tl.test.b"), named(&all, "marks", "tl.test.mark")), (1, 1, 1));
        let b = all["spans"].as_array().unwrap().iter().find(|x| x["n"] == "tl.test.b").unwrap();
        assert_eq!((b["c"].as_str(), b["s"].as_u64(), b["d"].as_u64()), (Some("decode"), Some(t + 4_000_000), Some(2_000_000)));
        let short = answer(&json!({ "seconds": 3 }), now);
        assert_eq!(named(&short, "spans", "tl.test.a"), 0, "the window is the seconds asked for");
        let fresh = answer(&json!({ "seconds": 20, "after_us": t + 5_500_000 }), now);
        assert_eq!((named(&fresh, "spans", "tl.test.a"), named(&fresh, "spans", "tl.test.b"), named(&fresh, "marks", "tl.test.mark")), (0, 1, 0), "after the last answer: the span still running at it ended later, the earlier ones and the mark are not sent again");
        assert!(answer(&json!({ "seconds": 9999 }), now)["from_us"].as_u64().unwrap() >= now.saturating_sub(120_000_000), "at most two minutes");
        storylight_flight::set_enabled(false);
        let off = answer(&json!({}), now);
        assert_eq!((off["on"].clone(), off["spans"].as_array().unwrap().len(), off["marks"].as_array().unwrap().len()), (json!(false), 0, 0));
        storylight_flight::set_enabled(was);
    }
}

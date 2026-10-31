//! Reading the event log (#818) for what builds on it: the nightly rollups (#819) and the live timeline (#817).
//!
//! `events-YYYY-MM-DD.jsonl` is one JSON object per line. Here a day's text becomes values, a bad or blank line is skipped, and each event
//! is marked `dev_build` (true when a developer build or test run was going at its time) by joining its time with the dev tools' lease
//! store WHEN READING (#821): the log itself never says it, and the store is only read, only if it exists, only on a machine in dev mode.

use serde_json::Value;
use storylight_catalog::Catalog;
use storylight_devtools::{build_running_at, build_runs, BuildRun};

/// The events of one day's file text, in order; a line that is blank or not a JSON object is skipped, never an error (a crash can leave
/// the last line cut short).
#[allow(dead_code)] // read by the rollups and the timeline (#819, #817)
pub fn parse_lines(text: &str) -> Vec<Value> {
    text.lines().filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).filter(Value::is_object).collect()
}

/// Unix seconds of an event's `t` (an ISO time with an offset), or None.
fn seconds_of(e: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(e.get("t")?.as_str()?).ok().map(|t| t.timestamp())
}

/// Set `dev_build` on every event that has a readable time: whether a run in `runs` was going then (a run still going counts until
/// `now`). With no runs every event reads `false`.
#[allow(dead_code)] // read by the rollups and the timeline (#819, #817)
pub fn mark_dev_build(events: &mut [Value], runs: &[BuildRun], now: i64) {
    for e in events {
        if let (Some(at), Some(o)) = (seconds_of(e), e.as_object_mut()) {
            o.insert("dev_build".into(), Value::Bool(build_running_at(runs, at, now)));
        }
    }
}

/// The dev tools' build and test runs between `from` and `to` (Unix seconds), read from the lease store: empty unless this machine is in
/// dev mode and the store exists. Read-only; nothing is made, nothing in the build script changes (#709).
#[allow(dead_code)] // read by the rollups and the timeline (#819, #817)
pub fn runs_between(cat: &Catalog, from: i64, to: i64) -> Vec<BuildRun> {
    let Ok(s) = crate::devtools::settings(cat) else { return Vec::new() };
    if !s.dev_mode {
        return Vec::new();
    }
    match storylight_devtools::resolve(&s) {
        Ok(p) => build_runs(&p.db, from, to),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(start: i64, end: Option<i64>) -> BuildRun {
        BuildRun { who: "Dev-1".into(), command: "build test".into(), start, end }
    }

    /// A day's text: each JSON object is an event, a blank line, a cut-off last line and a non-object are skipped.
    #[test]
    fn a_days_text_is_its_events_and_a_bad_line_is_skipped() {
        let text = "{\"v\":1,\"ev\":\"a\"}\n\n{\"v\":1,\"ev\":\"b\"}\n[1,2]\n{\"v\":1,\"ev\":\"cut";
        let ev: Vec<String> = parse_lines(text).iter().map(|e| e["ev"].as_str().unwrap().to_string()).collect();
        assert_eq!(ev, ["a", "b"]);
    }

    /// #821: an event whose time is inside a run is marked true, one outside false, one with no readable time is left unmarked; a run
    /// still going counts until now; no runs at all reads false everywhere.
    #[test]
    fn events_are_marked_from_the_runs_when_read() {
        let at = |sec: i64| chrono::DateTime::from_timestamp(sec, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mk = |sec: i64| serde_json::json!({ "ev": "x", "t": at(sec) });
        let mut events = vec![mk(990), mk(1000), mk(1090), mk(1200), mk(1600), serde_json::json!({ "ev": "no time" }), serde_json::json!({ "ev": "bad", "t": "yesterday" })];
        mark_dev_build(&mut events, &[run(1000, Some(1100)), run(1500, None)], 1700);
        let marks: Vec<Option<bool>> = events.iter().map(|e| e.get("dev_build").and_then(Value::as_bool)).collect();
        assert_eq!(marks, [Some(false), Some(true), Some(true), Some(false), Some(true), None, None]);
        let mut none = vec![mk(1050)];
        mark_dev_build(&mut none, &[], 1700);
        assert_eq!(none[0]["dev_build"], Value::Bool(false), "no store, no runs: no builds");
    }
}

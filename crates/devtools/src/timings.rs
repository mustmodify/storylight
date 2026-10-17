//! Reading the command timings back (docs/design/command-timing.md section 3.5):
//! per span, per hop and end to end, the count, median, 95th percentile and
//! worst case in milliseconds, plus the per-request numbers the Efficiency tab
//! draws its graphs from. Spans and hops are pairs of log events computed here,
//! never stored. A negative gap is returned as it is.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::open;

/// Which measurements the Efficiency tab shows (#762 O3): all of them, or only those taken in a context. They add up: the rows
/// shown are those that satisfy every one switched on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Filters {
    /// The first input after 10 s or more of the user doing nothing.
    pub idle_10s: bool,
    /// The window was not focused.
    pub unfocused: bool,
    /// A background task was running.
    pub task_running: bool,
}

impl Filters {
    /// The filter words the UI sends: `idle10`, `unfocused`, `task`; an unknown word is ignored.
    pub fn parse(words: &[String]) -> Filters {
        let has = |w: &str| words.iter().any(|x| x == w);
        Filters { idle_10s: has("idle10"), unfocused: has("unfocused"), task_running: has("task") }
    }

    /// The SQL conditions (each starting ` AND `) on the context columns of a table, `prefix` before each column name.
    fn sql(&self, prefix: &str) -> String {
        let mut s = String::new();
        if self.idle_10s {
            s.push_str(&format!(" AND {prefix}idle_s >= 10"));
        }
        if self.unfocused {
            s.push_str(&format!(" AND {prefix}focused = 0"));
        }
        if self.task_running {
            s.push_str(&format!(" AND {prefix}tasks IS NOT NULL AND {prefix}tasks <> ''"));
        }
        s
    }
}

/// What a row of the table measures.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Span,
    Hop,
    EndToEnd,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Span => "span",
            Kind::Hop => "hop",
            Kind::EndToEnd => "end_to_end",
        }
    }
}

/// The table's rows in the order a command passes through them: `(name, kind,
/// from log event, to log event)`. A span is named for its work; a hop for the
/// two log events it lies between.
const ROWS: [(&str, Kind, &str, &str); 15] = [
    ("input delay", Kind::Hop, "initiated", "input_handling"),
    ("send", Kind::Span, "input_handling", "sent"),
    ("bus transit and inbox wait", Kind::Hop, "sent", "received"),
    ("receive", Kind::Span, "received", "prepared"),
    ("prepared to writer request", Kind::Hop, "prepared", "writer_requested"),
    ("writer wait", Kind::Span, "writer_requested", "writer_acquired"),
    ("apply", Kind::Span, "writer_acquired", "applied"),
    ("applied to read back", Kind::Hop, "applied", "readback_started"),
    ("read back", Kind::Span, "readback_started", "readback_done"),
    ("read back to handled", Kind::Hop, "readback_done", "handled"),
    ("reply", Kind::Span, "handled", "replied"),
    ("bridge to the UI", Kind::Hop, "replied", "ui_received"),
    ("ui sync", Kind::Span, "ui_received", "ui_synced"),
    ("sync to paint", Kind::Hop, "ui_synced", "ui_paint_started"),
    ("ui paint", Kind::Span, "ui_paint_started", "ui_painted"),
];

const END_TO_END: &str = "end to end";

/// Nearest-rank percentile of an ascending list: the value at rank
/// `ceil(p / 100 * n)`. The 95th of 20 is the 19th.
pub fn nearest_rank(sorted: &[f64], p: f64) -> f64 {
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

struct Request {
    id: String,
    command: String,
    initiated_at: f64,
    ok: bool,
    size: Option<i64>,
    lane: Option<String>,
    ahead: Option<i64>,
    at: BTreeMap<String, f64>,
}

impl Request {
    /// `to - from` in ms. A request the page started with no key press or click before it (a timer, Claude, a test) has no
    /// `input_handling`, and its `send` runs from `initiated`: the handler began the moment it was decided.
    fn gap_ms(&self, from: &str, to: &str) -> Option<f64> {
        let start = self.at.get(from).or_else(|| if from == "input_handling" { self.at.get("initiated") } else { None })?;
        Some((self.at.get(to)? - start) * 1000.0)
    }

    /// `ui_painted - initiated`, or `replied - initiated` when the UI half is missing.
    fn end_to_end_ms(&self) -> Option<f64> {
        self.gap_ms("initiated", "ui_painted").or_else(|| self.gap_ms("initiated", "replied"))
    }
}

fn read(db: &Path, command: &str, since: f64, filters: &Filters) -> Result<(Vec<String>, Vec<Request>), String> {
    let conn = open(db)?;
    let mut commands: Vec<String> = Vec::new();
    {
        let mut st = conn.prepare("SELECT DISTINCT command FROM commands ORDER BY command").map_err(|e| e.to_string())?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        for r in rows {
            commands.push(r.map_err(|e| e.to_string())?);
        }
    }
    let mut requests: Vec<Request> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut st = conn
            .prepare(&format!(
                "SELECT id, command, initiated_at, ok, size, lane, ahead FROM commands
                 WHERE (?1 = '' OR command = ?1) AND initiated_at >= ?2{} ORDER BY initiated_at",
                filters.sql("")
            ))
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(rusqlite::params![command, since], |r| {
                Ok(Request {
                    id: r.get(0)?,
                    command: r.get(1)?,
                    initiated_at: r.get(2)?,
                    ok: r.get::<_, i64>(3)? != 0,
                    size: r.get(4)?,
                    lane: r.get(5)?,
                    ahead: r.get(6)?,
                    at: BTreeMap::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let r = r.map_err(|e| e.to_string())?;
            index.insert(r.id.clone(), requests.len());
            requests.push(r);
        }
    }
    let mut st = conn
        .prepare(&format!(
            "SELECT s.id, s.log_event, s.at FROM stamps s JOIN commands c ON c.id = s.id
             WHERE (?1 = '' OR c.command = ?1) AND c.initiated_at >= ?2{}",
            filters.sql("c.")
        ))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params![command, since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?)))
        .map_err(|e| e.to_string())?;
    for r in rows {
        let (id, event, at) = r.map_err(|e| e.to_string())?;
        if let Some(&i) = index.get(&id) {
            requests[i].at.insert(event, at);
        }
    }
    Ok((commands, requests))
}

/// The Efficiency tab's data for `command` ("" = every command) since `since`
/// (unix seconds, 0 = all time): the table, and the newest `last_n` requests
/// with their numbers for the graphs.
pub fn report(db: &Path, command: &str, since: f64, last_n: usize) -> Result<Value, String> {
    report_filtered(db, command, since, last_n, &Filters::default())
}

/// [`report`] of the requests that satisfy `filters`.
pub fn report_filtered(db: &Path, command: &str, since: f64, last_n: usize, filters: &Filters) -> Result<Value, String> {
    let (commands, requests) = read(db, command, since, filters)?;
    let mut rows = Vec::new();
    let mut names: Vec<(&str, Kind, Option<(&str, &str)>)> = ROWS.iter().map(|(n, k, a, b)| (*n, *k, Some((*a, *b)))).collect();
    names.push((END_TO_END, Kind::EndToEnd, None));
    for (name, kind, pair) in &names {
        let mut ms: Vec<f64> = requests
            .iter()
            .filter_map(|r| match pair {
                Some((a, b)) => r.gap_ms(a, b),
                None => r.end_to_end_ms(),
            })
            .collect();
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (median, p95, max) = if ms.is_empty() {
            (Value::Null, Value::Null, Value::Null)
        } else {
            (json!(nearest_rank(&ms, 50.0)), json!(nearest_rank(&ms, 95.0)), json!(ms[ms.len() - 1]))
        };
        rows.push(json!({
            "name": name, "kind": kind.word(),
            "from": pair.map(|p| p.0), "to": pair.map(|p| p.1),
            "count": ms.len(), "median_ms": median, "p95_ms": p95, "max_ms": max,
        }));
    }
    let skip = requests.len().saturating_sub(last_n);
    let recent: Vec<Value> = requests[skip..]
        .iter()
        .map(|r| {
            let mut values = serde_json::Map::new();
            for (name, _, pair) in &names {
                let v = match pair {
                    Some((a, b)) => r.gap_ms(a, b),
                    None => r.end_to_end_ms(),
                };
                values.insert(name.to_string(), v.map_or(Value::Null, |v| json!(v)));
            }
            json!({ "id": r.id, "command": r.command, "initiated_at": r.initiated_at, "ok": r.ok, "size": r.size, "lane": r.lane, "ahead": r.ahead, "values": values })
        })
        .collect();
    Ok(json!({ "commands": commands, "count": requests.len(), "rows": rows, "requests": recent }))
}

/// The most points one queue's series keeps for the graph; a longer window keeps the highest peak of each stretch.
const QUEUE_POINTS: usize = 300;

/// How many messages were waiting in each queue since `since` (#765), the longest-getting queue first: `{queues: [{name, max_peak,
/// last_depth, series: [[at, peak], ...]}]}`. A tick with nothing waiting is not stored, so a gap in a series is a zero.
pub fn queues(db: &Path, since: f64) -> Result<Value, String> {
    let conn = open(db)?;
    let mut st = conn
        .prepare("SELECT at, queue, depth, peak FROM queue_samples WHERE at >= ?1 ORDER BY at")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([since], |r| Ok((r.get::<_, f64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))
        .map_err(|e| e.to_string())?;
    let mut by: Vec<(String, i64, Vec<(f64, i64)>)> = Vec::new();
    for row in rows {
        let (at, queue, depth, peak) = row.map_err(|e| e.to_string())?;
        let i = match by.iter().position(|b| b.0 == queue) {
            Some(i) => i,
            None => {
                by.push((queue, 0, Vec::new()));
                by.len() - 1
            }
        };
        by[i].1 = depth;
        by[i].2.push((at, peak));
    }
    by.sort_by_key(|b| std::cmp::Reverse(b.2.iter().map(|p| p.1).max().unwrap_or(0)));
    let queues: Vec<Value> = by
        .into_iter()
        .map(|(name, last_depth, series)| {
            let max_peak = series.iter().map(|p| p.1).max().unwrap_or(0);
            let step = series.len().div_ceil(QUEUE_POINTS).max(1);
            let points: Vec<Value> = series
                .chunks(step)
                .map(|c| {
                    let top = c.iter().max_by_key(|p| p.1).unwrap();
                    json!([top.0, top.1])
                })
                .collect();
            json!({ "name": name, "max_peak": max_peak, "last_depth": last_depth, "series": points })
        })
        .collect();
    Ok(json!({ "queues": queues }))
}

/// The most slow inputs the Efficiency tab lists.
const INPUTS_LISTED: usize = 10;

/// The page's slow inputs since `since` (#762 O2b), the INP headline: `{count, over_200_ms, over_500_ms, worst_ms, per_hour_over_200,
/// rows: [the slowest ten: {at, kind, delay_ms, processing_ms, duration_ms}]}`. The browser reports only interactions over 16 ms, so
/// `count` is of slow ones. web.dev's INP: good up to 200 ms to the next paint, poor over 500. `per_hour_over_200` is over the hours
/// between the first and the last input or command in the window (null under a quarter of an hour: too short to be a rate).
pub fn inputs(db: &Path, since: f64) -> Result<Value, String> {
    inputs_filtered(db, since, &Filters::default())
}

/// [`inputs`] of those that satisfy `filters`.
pub fn inputs_filtered(db: &Path, since: f64, filters: &Filters) -> Result<Value, String> {
    let conn = open(db)?;
    let mut st = conn
        .prepare(&format!("SELECT at, kind, delay_ms, processing_ms, duration_ms FROM inputs WHERE at >= ?1{} ORDER BY duration_ms DESC, at", filters.sql("")))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([since], |r| Ok((r.get::<_, f64>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?, r.get::<_, f64>(4)?)))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let over = |ms: f64| rows.iter().filter(|r| r.4 > ms).count();
    let (first, last): (Option<f64>, Option<f64>) = conn
        .query_row(
            "SELECT min(t), max(t) FROM (SELECT at AS t FROM inputs WHERE at >= ?1 UNION ALL SELECT initiated_at FROM commands WHERE initiated_at >= ?1)",
            [since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    let hours = match (first, last) {
        (Some(a), Some(b)) => (b - a) / 3600.0,
        _ => 0.0,
    };
    let per_hour = if hours >= 0.25 { json!(over(200.0) as f64 / hours) } else { Value::Null };
    let listed: Vec<Value> = rows
        .iter()
        .take(INPUTS_LISTED)
        .map(|(at, kind, delay, processing, total)| json!({ "at": at, "kind": kind, "delay_ms": delay, "processing_ms": processing, "duration_ms": total }))
        .collect();
    Ok(json!({
        "count": rows.len(), "over_200_ms": over(200.0), "over_500_ms": over(500.0),
        "worst_ms": rows.first().map(|r| r.4).unwrap_or(0.0), "per_hour_over_200": per_hour, "rows": listed,
    }))
}

/// The most frames the long-frames table lists.
const LONG_FRAMES_LISTED: usize = 30;

/// The web page's long frames since `since` (#762): `{count, worst_ms, frames: [the worst 30, longest first], by_culprit:
/// [{culprit, count, total_ms, worst_ms}]}`, the script that held up most frames first.
pub fn long_frames(db: &Path, since: f64) -> Result<Value, String> {
    long_frames_filtered(db, since, &Filters::default())
}

/// [`long_frames`] of those that satisfy `filters`.
pub fn long_frames_filtered(db: &Path, since: f64, filters: &Filters) -> Result<Value, String> {
    let conn = open(db)?;
    let mut st = conn
        .prepare(&format!("SELECT at, duration_ms, blocking_ms, render_ms, culprit, scripts FROM long_frames WHERE at >= ?1{} ORDER BY duration_ms DESC, at", filters.sql("")))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([since], |r| {
            Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let mut by: Vec<(String, i64, f64, f64)> = Vec::new();
    for (_, ms, _, _, culprit, _) in &rows {
        match by.iter_mut().find(|b| &b.0 == culprit) {
            Some(b) => {
                b.1 += 1;
                b.2 += ms;
                b.3 = b.3.max(*ms);
            }
            None => by.push((culprit.clone(), 1, *ms, *ms)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.total_cmp(&a.2)));
    let frames: Vec<Value> = rows
        .iter()
        .take(LONG_FRAMES_LISTED)
        .map(|(at, ms, blocking, render, culprit, scripts)| {
            let scripts: Value = serde_json::from_str(scripts).unwrap_or(Value::Null);
            json!({ "at": at, "duration_ms": ms, "blocking_ms": blocking, "render_ms": render, "culprit": culprit, "scripts": scripts })
        })
        .collect();
    let by_culprit: Vec<Value> = by.into_iter().map(|(c, n, total, worst)| json!({ "culprit": c, "count": n, "total_ms": total, "worst_ms": worst })).collect();
    Ok(json!({ "count": rows.len(), "worst_ms": rows.first().map(|r| r.1).unwrap_or(0.0), "frames": frames, "by_culprit": by_culprit }))
}

/// Delete every timing, queue sample, long frame and input.
pub fn clear(db: &Path) -> Result<(), String> {
    let conn = open(db)?;
    conn.execute_batch("DELETE FROM stamps; DELETE FROM commands; DELETE FROM queue_samples; DELETE FROM long_frames; DELETE FROM inputs;").map_err(|e| e.to_string())
}

/// Write the window's requests to a CSV next to the store, one line per request
/// with every log event as a column (stamps in unix seconds), for a Claude
/// session to read. Returns the file's path.
pub fn export_csv(db: &Path, command: &str, since: f64) -> Result<String, String> {
    let (_, requests) = read(db, command, since, &Filters::default())?;
    let mut events: Vec<String> = requests.iter().flat_map(|r| r.at.keys().cloned()).collect();
    events.sort();
    events.dedup();
    let mut out = String::from("id,command,initiated_at,ok,size,lane,ahead");
    for e in &events {
        out.push(',');
        out.push_str(e);
    }
    out.push('\n');
    for r in &requests {
        out.push_str(&format!(
            "{},{},{},{},{},{},{}",
            r.id,
            r.command,
            r.initiated_at,
            r.ok as i32,
            r.size.map_or(String::new(), |s| s.to_string()),
            r.lane.clone().unwrap_or_default(),
            r.ahead.map_or(String::new(), |s| s.to_string())
        ));
        for e in &events {
            out.push(',');
            if let Some(at) = r.at.get(e) {
                out.push_str(&at.to_string());
            }
        }
        out.push('\n');
    }
    let path = db.with_file_name("command-timings.csv");
    std::fs::write(&path, out).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{write_timings, CommandRow, StampRow};

    fn request(id: &str, at: f64, gaps: &[(&str, f64)]) -> CommandRow {
        CommandRow {
            ctx: crate::Context::default(),
            id: id.into(),
            command: "stack.set".into(),
            origin: "frontend".into(),
            initiated_at: at,
            ok: true,
            size: None,
            lane: "lane:stack.set".into(),
            ahead: 3,
            stamps: gaps.iter().map(|(e, t)| StampRow { log_event: (*e).into(), at: at + t }).collect(),
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-timings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("dev.sqlite")
    }

    /// #762 O2b: a key press handled 150 ms late shows an "input delay" hop of about 150 ms before "send"; a request with no key press before
    /// it has no such hop, and its send runs from `initiated` as before.
    #[test]
    fn a_key_press_handled_late_shows_an_input_delay_hop_before_send() {
        let db = scratch("input-delay");
        write_timings(
            &db,
            &[
                request("late", 1000.0, &[("initiated", 0.0), ("input_handling", 0.150), ("sent", 0.152), ("received", 0.153), ("replied", 0.200)]),
                request("timer", 1001.0, &[("initiated", 0.0), ("sent", 0.002), ("received", 0.003), ("replied", 0.050)]),
            ],
        )
        .unwrap();
        let v = report(&db, "stack.set", 0.0, 100).unwrap();
        let row = |name: &str| v["rows"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
        let near = |a: &Value, b: f64| (a.as_f64().unwrap() - b).abs() < 1e-6;
        let delay = row("input delay");
        assert_eq!((delay["kind"].as_str(), delay["count"].as_i64()), (Some("hop"), Some(1)), "only the request a key press started has it");
        assert!(near(&delay["max_ms"], 150.0), "{delay}");
        let send = row("send");
        assert_eq!(send["count"], 2);
        assert!(near(&send["max_ms"], 2.0) && near(&send["median_ms"], 2.0), "send starts at the handler, not at the key press: {send}");
        assert!(near(&row("end to end")["max_ms"], 200.0), "end to end still runs from the key press");
        assert_eq!(v["rows"][0]["name"], "input delay", "the first hop");
    }

    #[test]
    fn nearest_rank_takes_the_ceiling_rank() {
        let v: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(nearest_rank(&v, 95.0), 19.0, "the 95th of 20 is the 19th");
        assert_eq!(nearest_rank(&v, 50.0), 10.0);
        assert_eq!(nearest_rank(&v, 100.0), 20.0);
        assert_eq!(nearest_rank(&[7.0], 95.0), 7.0);
    }

    /// Test 7 of the plan: known stamps give known gaps. A span is a pair of log
    /// events, a hop the gap between two spans, end to end `ui_painted -
    /// initiated` (or `replied - initiated` without the UI half), and a negative
    /// gap comes back as it is.
    #[test]
    fn dev_timings_returns_count_median_p95_max_per_span_hop_and_end_to_end() {
        let db = scratch("report");
        // 20 requests: request i has an apply span of i ms (writer_acquired at 10 ms,
        // applied at 10 + i ms), a bus transit hop of 1 ms, a UI half, and a bridge hop of 5 ms.
        let mut rows = Vec::new();
        for i in 1..=20 {
            let ap = 0.010 + i as f64 / 1000.0;
            rows.push(request(
                &format!("r{i}"),
                1000.0 + i as f64,
                &[
                    ("initiated", 0.0),
                    ("sent", 0.001),
                    ("received", 0.002),
                    ("writer_acquired", 0.010),
                    ("applied", ap),
                    ("replied", ap + 0.001),
                    ("ui_received", ap + 0.006),
                    ("ui_painted", ap + 0.020),
                ],
            ));
        }
        // One without a UI half: its end to end is `replied - initiated`; and one with a
        // negative hop (received before sent), shown as it is.
        rows.push(request("no-ui", 2000.0, &[("initiated", 0.0), ("sent", 0.001), ("received", 0.002), ("replied", 0.050)]));
        rows.push(request("neg", 2001.0, &[("initiated", 0.0), ("sent", 0.010), ("received", 0.004)]));
        write_timings(&db, &rows).unwrap();

        let v = report(&db, "stack.set", 0.0, 100).unwrap();
        assert_eq!(v["count"], 22);
        let row = |name: &str| v["rows"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
        let near = |a: &Value, b: f64| (a.as_f64().unwrap() - b).abs() < 1e-6;

        let apply = row("apply");
        assert_eq!(apply["kind"], "span");
        assert_eq!(apply["count"], 20, "the two requests without the pair are not counted");
        assert!(near(&apply["median_ms"], 10.0) && near(&apply["p95_ms"], 19.0) && near(&apply["max_ms"], 20.0), "{apply}");

        let transit = row("bus transit and inbox wait");
        assert_eq!(transit["kind"], "hop");
        assert_eq!(transit["count"], 22);
        assert!(near(&transit["max_ms"], 1.0), "{transit}");
        let sorted_min = v["requests"].as_array().unwrap().iter().filter_map(|r| r["values"]["bus transit and inbox wait"].as_f64()).fold(f64::MAX, f64::min);
        assert!(near(&json!(sorted_min), -6.0), "a negative gap is returned as it is: {sorted_min}");

        assert!(near(&row("bridge to the UI")["median_ms"], 5.0));
        let e2e = row("end to end");
        assert_eq!(e2e["kind"], "end_to_end");
        assert_eq!(e2e["count"], 21, "20 with the UI half and one that ends at replied");
        assert!(near(&e2e["max_ms"], 50.0), "the no-UI request ends at replied: {e2e}");

        // The newest requests come back for the graphs, capped.
        let v = report(&db, "", 0.0, 5).unwrap();
        assert_eq!(v["requests"].as_array().unwrap().len(), 5);
        assert_eq!(v["requests"][4]["id"], "neg");
        assert_eq!((v["requests"][4]["lane"].as_str(), v["requests"][4]["ahead"].as_i64()), (Some("lane:stack.set"), Some(3)), "#765: which line it waited in, and how far back");
        assert_eq!(v["commands"], json!(["stack.set"]));
        // The window: nothing before `since`.
        assert_eq!(report(&db, "", 1500.0, 100).unwrap()["count"], 2);
        assert_eq!(report(&db, "photo.flag.set", 0.0, 100).unwrap()["count"], 0);
    }

    #[test]
    fn clear_empties_both_tables_and_the_csv_has_a_column_per_log_event() {
        let db = scratch("clear");
        write_timings(&db, &[request("a", 1.0, &[("initiated", 0.0), ("replied", 0.01)]), request("b", 2.0, &[("initiated", 0.0), ("applied", 0.005)])]).unwrap();
        let path = export_csv(&db, "", 0.0).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next().unwrap(), "id,command,initiated_at,ok,size,lane,ahead,applied,initiated,replied");
        assert_eq!(lines.count(), 2);
        clear(&db).unwrap();
        assert_eq!(report(&db, "", 0.0, 10).unwrap()["count"], 0);
    }
}

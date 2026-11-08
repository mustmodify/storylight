//! What the thumb:// protocol did, as one event every few seconds while tiles are being asked for (#871).
//!
//! JW (2026-11-08): scrolling up a collection, "the thumbnails are drawing as they are exposed", where he expected them well ahead. The log had
//! no per-thumbnail timing, so a cause could only be guessed. Each answer is timed here from the moment the request reaches the handler to the
//! moment its bytes are ready (the wait for a decode permit included), by how it was answered:
//!
//! - `rendered`: the tile made from the photo's own render (#645);
//! - `cache`: the camera's picture, already in the thumbnail cache;
//! - `decode`: made now from the photo (a miss: it waited for a permit and decoded);
//! - `none`: no picture (an unreadable file, a known-bad one).
//!
//! One `thumb.served` line comes out when a request arrives and the last was [`WINDOW`] ago: the count and the p50, p90 and slowest answer
//! of each kind, so "the cache answered 400 tiles in 3 ms and 12 decodes took 900 ms" is a line, not a guess. A single answer slower than
//! [`SLOW_MS`] also says so (a `perf` line). The page's own view of the same requests (`ui.thumbs.served`, from its resource timings)
//! includes the wait before the handler: the two together show where a tile's time went.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How the answer was made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Rendered,
    Cache,
    Decode,
    None,
}

/// How long answers are gathered before a line is written.
pub const WINDOW: Duration = Duration::from_secs(5);

/// An answer slower than this is a line of its own.
pub const SLOW_MS: f64 = 250.0;

#[derive(Default)]
struct Gathered {
    since: Option<Instant>,
    ms: [Vec<f32>; 4],
}

static GATHERED: Mutex<Gathered> = Mutex::new(Gathered { since: None, ms: [Vec::new(), Vec::new(), Vec::new(), Vec::new()] });

fn slot(how: How) -> usize {
    match how {
        How::Rendered => 0,
        How::Cache => 1,
        How::Decode => 2,
        How::None => 3,
    }
}

const NAMES: [&str; 4] = ["rendered", "cache", "decode", "none"];

/// `{ n, p50, p90, max }` (ms) of one kind's answers, or `None` when there were none. Sorts `v`.
fn summary(v: &mut [f32]) -> Option<Value> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    let at = |q: f64| v[(((v.len() - 1) as f64) * q).round() as usize];
    let r = |x: f32| (f64::from(x) * 10.0).round() / 10.0;
    Some(json!({ "n": v.len(), "p50": r(at(0.5)), "p90": r(at(0.9)), "max": r(v[v.len() - 1]) }))
}

/// The event's fields for what was gathered, and the total.
fn line_of(mut ms: [Vec<f32>; 4], window: Duration) -> (u64, Value) {
    let total: usize = ms.iter().map(Vec::len).sum();
    let mut extra = serde_json::Map::new();
    for (i, name) in NAMES.iter().enumerate() {
        if let Some(s) = summary(&mut ms[i]) {
            extra.insert((*name).into(), s);
        }
    }
    extra.insert("window_ms".into(), json!(window.as_millis() as u64));
    (total as u64, Value::Object(extra))
}

/// Count one answer that began at `since`. Writes the window's line when it is due and the answer itself when it was slow.
pub fn note(how: How, since: Instant) {
    let ms = since.elapsed().as_secs_f64() * 1000.0;
    if ms > SLOW_MS {
        crate::applog::perf(&format!("thumb answer ({})", NAMES[slot(how)]), ms, SLOW_MS);
    }
    let due = {
        let Ok(mut g) = GATHERED.lock() else { return };
        let now = Instant::now();
        let start = *g.since.get_or_insert(now);
        g.ms[slot(how)].push(ms as f32);
        if now.saturating_duration_since(start) >= WINDOW {
            g.since = None;
            Some((std::mem::take(&mut g.ms), now.saturating_duration_since(start)))
        } else {
            None
        }
    };
    if let Some((gathered, window)) = due {
        let (n, extra) = line_of(gathered, window);
        crate::page_events::event(crate::applog::Event::new("thumb.served").n(n).extra(extra));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_with_no_answers_is_left_out_and_the_rest_say_count_and_percentiles() {
        let mut v = vec![5.0f32, 1.0, 3.0, 2.0, 4.0, 100.0, 7.0, 6.0, 8.0, 9.0];
        let s = summary(&mut v).unwrap();
        assert_eq!(s["n"], json!(10));
        assert_eq!(s["max"], json!(100.0));
        assert_eq!(s["p50"], json!(5.0), "the middle of ten sorted answers, rounded to the nearer");
        assert!(summary(&mut []).is_none());
        let (n, extra) = line_of([vec![1.0, 2.0], vec![], vec![300.0], vec![]], Duration::from_millis(5100));
        assert_eq!(n, 3);
        assert!(extra.get("cache").is_none() && extra.get("none").is_none(), "{extra}");
        assert_eq!(extra["rendered"]["n"], json!(2));
        assert_eq!(extra["decode"]["max"], json!(300.0));
        assert_eq!(extra["window_ms"], json!(5100));
    }

    #[test]
    fn answers_are_gathered_until_the_window_is_over_and_then_start_again() {
        let mut g = Gathered::default();
        g.ms[slot(How::Cache)].push(2.0);
        g.ms[slot(How::Decode)].push(80.0);
        assert_eq!(slot(How::Rendered), 0);
        assert_eq!(slot(How::None), 3);
        let taken = std::mem::take(&mut g.ms);
        assert!(g.ms.iter().all(Vec::is_empty), "what was taken is gone");
        assert_eq!(taken[1], vec![2.0] as Vec<f32>);
    }
}

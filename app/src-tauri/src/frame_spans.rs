//! Where a Develop frame's time goes (#920, measure only): the stages of one slider edit from the finger to the screen and back, counted
//! in fixed quarter-octave buckets (sched_wait's) and written to the event log as one roll-up about every second, never a line per frame.
//!
//! The stages, in order of a frame's life:
//!
//! * `input`: the slider moved, until the page called `set_params` (the page's own work before it, and the wait for the one frame it
//!   allows in flight). Reported by the page with its NEXT call, with the next three.
//! * `pre`: the command started, until its message was handed to the render thread.
//! * `queue`: the message sat in the render thread's queue (the thread was busy with an earlier batch, or a load).
//! * `apply`: from the thread picking the batch up to the start of the draw (applying the edit, any other message in the batch).
//! * `acquire`, `encode`, `submit`, `present`: the draw itself. `acquire` is the wait for the window's next texture, which is where the
//!   previous frame's GPU work shows up (the surface holds one frame).
//! * `wake`: the render thread sent the reply, until the command was running again.
//! * `ipc`: the page's round trip less the command's own time: the webview's messages out and back and the page's turn to run.
//! * `thread`, `handler`, `page`: the three totals: the render thread's (the number `render.slow` always had), the command's, and the
//!   page's (finger to reply). Their `over_16_7` and `over_40` are the frames that were slow.
//!
//! Hot path: an `Instant` read per boundary, then `count` below: one `log2` and a handful of relaxed atomic adds. Nothing is allocated,
//! formatted or locked on the render thread; the roll-up is read and zeroed by the health monitor's tick. A frame over [`SLOW_MS`] also
//! gets a line of its own, `render.slow`, with its split and the slider's name (it replaces the old line of that name; it is rare).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::sched_wait::{bucket_of, quantile_ms, BUCKETS};

/// A frame at or over this gets its own line.
pub const SLOW_MS: f32 = 40.0;
/// One 60 Hz frame.
const FRAME_MS: f32 = 1000.0 / 60.0;

pub const INPUT: usize = 0;
pub const PRE: usize = 1;
pub const QUEUE: usize = 2;
pub const APPLY: usize = 3;
pub const ACQUIRE: usize = 4;
pub const ENCODE: usize = 5;
pub const SUBMIT: usize = 6;
pub const PRESENT: usize = 7;
pub const WAKE: usize = 8;
pub const IPC: usize = 9;
pub const THREAD: usize = 10;
pub const HANDLER: usize = 11;
pub const PAGE: usize = 12;
pub const STAGES: [&str; 13] = ["input", "pre", "queue", "apply", "acquire", "encode", "submit", "present", "wake", "ipc", "thread", "handler", "page"];

/// How a draw's own time split (what `Target::render` reports).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawSplit {
    pub acquire_ms: f32,
    pub encode_ms: f32,
    pub submit_ms: f32,
    pub present_ms: f32,
}

impl DrawSplit {
    /// From the pipeline's numbers: encoding is what is left of the call once the other three are taken out.
    pub fn from_stats(s: &storylight_pipeline::RenderStats) -> DrawSplit {
        DrawSplit { acquire_ms: s.acquire_ms, encode_ms: (s.cpu_encode_ms - s.acquire_ms - s.submit_ms - s.present_ms).max(0.0), submit_ms: s.submit_ms, present_ms: s.present_ms }
    }
}

/// What the render thread knows of one frame: how long its message queued, how long before the draw, the draw's split, and the thread's
/// total (the old `render.slow` number: from picking the batch up to the end of the draw).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThreadFrame {
    pub queue_ms: f32,
    pub apply_ms: f32,
    pub draw: DrawSplit,
    pub total_ms: f32,
}

/// What the page reports of the frame before: its slider-to-call time, its whole round trip, and the command's own time it was told.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
pub struct PageSpans {
    pub input_ms: f32,
    pub rt_ms: f32,
    pub handler_ms: f32,
}

struct Stage {
    count: AtomicU32,
    over_frame: AtomicU32,
    over_slow: AtomicU32,
    /// The longest, in tenths of a millisecond.
    max_tenths: AtomicU32,
    buckets: [AtomicU32; BUCKETS],
}

impl Stage {
    const fn new() -> Stage {
        Stage { count: AtomicU32::new(0), over_frame: AtomicU32::new(0), over_slow: AtomicU32::new(0), max_tenths: AtomicU32::new(0), buckets: [const { AtomicU32::new(0) }; BUCKETS] }
    }
}

pub struct Spans {
    stages: [Stage; STAGES.len()],
}

impl Spans {
    pub const fn new() -> Spans {
        Spans { stages: [const { Stage::new() }; STAGES.len()] }
    }

    /// Count one stage of one frame. Allocation-free.
    pub fn count(&self, stage: usize, ms: f32) {
        let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
        let s = &self.stages[stage];
        s.count.fetch_add(1, Relaxed);
        if ms > FRAME_MS {
            s.over_frame.fetch_add(1, Relaxed);
        }
        if ms >= SLOW_MS {
            s.over_slow.fetch_add(1, Relaxed);
        }
        s.max_tenths.fetch_max((ms * 10.0) as u32, Relaxed);
        s.buckets[bucket_of(f64::from(ms))].fetch_add(1, Relaxed);
    }

    /// The render thread's frame: every stage it knows.
    pub fn record_thread(&self, f: &ThreadFrame) {
        self.count(QUEUE, f.queue_ms);
        self.count(APPLY, f.apply_ms);
        self.count(ACQUIRE, f.draw.acquire_ms);
        self.count(ENCODE, f.draw.encode_ms);
        self.count(SUBMIT, f.draw.submit_ms);
        self.count(PRESENT, f.draw.present_ms);
        self.count(THREAD, f.total_ms);
    }

    /// The command's own: before the hand-off, the wake after the reply, and its whole time.
    pub fn record_command(&self, pre_ms: f32, wake_ms: f32, handler_ms: f32) {
        self.count(PRE, pre_ms);
        self.count(WAKE, wake_ms);
        self.count(HANDLER, handler_ms);
    }

    /// The page's report of the frame before.
    pub fn record_page(&self, p: &PageSpans) {
        self.count(INPUT, p.input_ms);
        self.count(IPC, (p.rt_ms - p.handler_ms).max(0.0));
        self.count(PAGE, p.input_ms + p.rt_ms);
    }

    /// The roll-up of everything since the last one, zeroing it; None when nothing was counted.
    pub fn take_rollup(&self, span: Duration) -> Option<serde_json::Value> {
        let mut stages = serde_json::Map::new();
        for (name, s) in STAGES.iter().zip(&self.stages) {
            let count = s.count.swap(0, Relaxed);
            let (over_frame, over_slow, max) = (s.over_frame.swap(0, Relaxed), s.over_slow.swap(0, Relaxed), s.max_tenths.swap(0, Relaxed));
            let mut buckets = [0u32; BUCKETS];
            for (b, a) in buckets.iter_mut().zip(&s.buckets) {
                *b = a.swap(0, Relaxed);
            }
            if count == 0 {
                continue;
            }
            stages.insert(
                (*name).to_string(),
                serde_json::json!({
                    "count": count, "over_16_7": over_frame, "over_40": over_slow,
                    "p50_ms": quantile_ms(&buckets, 0.5), "p90_ms": quantile_ms(&buckets, 0.9), "p99_ms": quantile_ms(&buckets, 0.99),
                    "max_ms": f64::from(max) / 10.0,
                }),
            );
        }
        if stages.is_empty() {
            return None;
        }
        Some(serde_json::json!({ "span_ms": span.as_millis() as u64, "stages": stages }))
    }
}

static SPANS: Spans = Spans::new();

pub fn spans() -> &'static Spans {
    &SPANS
}

/// The fields of a slow frame's line: its split, the slider that moved and how many edits the frame carried.
pub fn slow_extra(f: &ThreadFrame, slider: &str) -> serde_json::Value {
    serde_json::json!({
        "slider": slider, "queue_ms": f.queue_ms, "apply_ms": f.apply_ms, "acquire_ms": f.draw.acquire_ms, "encode_ms": f.draw.encode_ms,
        "submit_ms": f.draw.submit_ms, "present_ms": f.draw.present_ms,
    })
}

/// A process-wide monotonic stamp in nanoseconds: the render thread writes it just before it replies, and the command reads it when it
/// runs again, which is the `wake`. One frame is in flight at a time, so the last stamp is the frame's own.
pub fn stamp_reply() {
    LAST_REPLY_NS.store(now_ns(), Relaxed);
}

static LAST_REPLY_NS: AtomicU64 = AtomicU64::new(0);

fn now_ns() -> u64 {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}

/// Nanoseconds since [`stamp_reply`] was last called, in ms.
pub fn since_reply_ms() -> f32 {
    let at = LAST_REPLY_NS.load(Relaxed);
    if at == 0 {
        return 0.0;
    }
    now_ns().saturating_sub(at) as f32 / 1.0e6
}

/// Write the roll-up if a second has passed since the last (called from the health monitor's tick).
pub fn flush_if_due() {
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let now = Instant::now();
    let span = {
        let Ok(mut last) = LAST.lock() else { return };
        let since = last.map(|t| now.saturating_duration_since(t));
        if since.is_some_and(|s| s < Duration::from_secs(1)) {
            return;
        }
        *last = Some(now);
        since.unwrap_or_default()
    };
    if let Some(line) = SPANS.take_rollup(span) {
        crate::applog::event(&crate::applog::Event::new("develop.frame.rollup").extra(line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(queue: f32, apply: f32, acquire: f32, encode: f32, submit: f32, present: f32) -> ThreadFrame {
        ThreadFrame { queue_ms: queue, apply_ms: apply, draw: DrawSplit { acquire_ms: acquire, encode_ms: encode, submit_ms: submit, present_ms: present }, total_ms: apply + acquire + encode + submit + present }
    }

    fn stage<'a>(line: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
        &line["stages"][name]
    }

    #[test]
    fn a_second_of_frames_is_one_roll_up_with_the_counts_and_the_slow_ones() {
        let s = Spans::new();
        for _ in 0..58 {
            s.record_thread(&frame(0.2, 0.3, 2.4, 1.8, 0.4, 0.1));
        }
        s.record_thread(&frame(0.2, 0.3, 20.0, 1.8, 0.4, 0.1)); // over a 60 Hz frame
        s.record_thread(&frame(30.0, 0.3, 40.0, 1.8, 0.4, 0.1)); // over 40
        let line = s.take_rollup(Duration::from_millis(1000)).expect("frames were counted");
        assert_eq!(line["span_ms"], 1000);
        let thread = stage(&line, "thread");
        assert_eq!(thread["count"], 60);
        assert_eq!(thread["over_16_7"], 2);
        assert_eq!(thread["over_40"], 1);
        assert_eq!(stage(&line, "acquire")["count"], 60);
        assert!(stage(&line, "acquire")["max_ms"].as_f64().unwrap() >= 29.9);
        let p50 = stage(&line, "encode")["p50_ms"].as_f64().unwrap();
        assert!((1.8..=1.8 * 1.19 + 0.01).contains(&p50), "a p50 within one bucket of the truth, got {p50}");
        assert!(stage(&line, "input").is_null(), "a stage nothing counted is left out");
        assert!(s.take_rollup(Duration::from_millis(1000)).is_none(), "taking it zeroes it");
    }

    #[test]
    fn the_command_and_the_pages_report_fill_their_own_stages() {
        let s = Spans::new();
        s.record_command(0.1, 0.4, 9.0);
        s.record_page(&PageSpans { input_ms: 6.0, rt_ms: 20.0, handler_ms: 9.0 });
        let line = s.take_rollup(Duration::from_secs(1)).unwrap();
        assert_eq!(stage(&line, "pre")["count"], 1);
        assert_eq!(stage(&line, "wake")["count"], 1);
        assert_eq!(stage(&line, "handler")["count"], 1);
        assert_eq!(stage(&line, "input")["count"], 1);
        // the round trip less the command's time is the webview's share
        let ipc = stage(&line, "ipc")["max_ms"].as_f64().unwrap();
        assert!((10.9..=11.1).contains(&ipc), "20 - 9 = 11 ms of ipc, got {ipc}");
        // finger to reply: the input and the round trip
        assert!((25.9..=26.1).contains(&stage(&line, "page")["max_ms"].as_f64().unwrap()));
    }

    #[test]
    fn a_page_that_reports_a_command_longer_than_its_round_trip_counts_no_negative_ipc() {
        let s = Spans::new();
        s.record_page(&PageSpans { input_ms: 1.0, rt_ms: 5.0, handler_ms: 8.0 });
        let line = s.take_rollup(Duration::from_secs(1)).unwrap();
        assert_eq!(stage(&line, "ipc")["max_ms"].as_f64().unwrap(), 0.0);
    }

    #[test]
    fn a_slow_frames_line_names_the_slider_and_every_stage() {
        let f = frame(12.0, 0.5, 31.0, 2.0, 0.6, 0.2);
        let x = slow_extra(&f, "exposure");
        assert_eq!(x["slider"], "exposure");
        for (k, v) in [("queue_ms", 12.0), ("apply_ms", 0.5), ("acquire_ms", 31.0), ("encode_ms", 2.0), ("submit_ms", 0.6), ("present_ms", 0.2)] {
            assert!((x[k].as_f64().unwrap() - v).abs() < 1e-5, "{k}");
        }
    }

    #[test]
    #[ignore = "a short-window timing test (a 20 ms sleep): it fails when other builds load the machine (337 ms seen); run by hand with --ignored"]
    fn the_wake_is_measured_from_the_stamp_the_render_thread_left() {
        stamp_reply();
        std::thread::sleep(Duration::from_millis(20));
        let w = since_reply_ms();
        assert!((19.0..200.0).contains(&w), "about 20 ms, got {w}");
    }
}

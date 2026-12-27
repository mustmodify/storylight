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

/// The render thread's messages, by kind: how long each held the thread (#1006: which of them are short enough to run above normal).
pub const MSG_KINDS: [&str; 20] = [
    "rect", "redraw", "blank", "preview", "load", "params", "fills", "crop", "frame", "lens", "crop_tool", "panes", "mask_overlay", "spot_guides",
    "mask_overlay_style", "deep_source", "tile", "mask_coverage", "mask_thumbs", "histogram",
];

/// Who asked for a histogram read (#1024): the page's own triggers, by name, as `refreshHistogram` passes them. Anything else counts under
/// the last entry. A read holds the render thread for tens of milliseconds, so the roll-up says how many each trigger asked for.
pub const HISTOGRAM_WHY: [&str; 8] = ["third", "trailing", "again", "retry", "ready", "open", "profile", "other"];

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
    fn count_one(&self, ms: f32) {
        let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
        self.count.fetch_add(1, Relaxed);
        if ms > FRAME_MS {
            self.over_frame.fetch_add(1, Relaxed);
        }
        if ms >= SLOW_MS {
            self.over_slow.fetch_add(1, Relaxed);
        }
        self.max_tenths.fetch_max((ms * 10.0) as u32, Relaxed);
        self.buckets[bucket_of(f64::from(ms))].fetch_add(1, Relaxed);
    }

    /// Read and zero this stage's roll-up entry; None when nothing was counted.
    fn take(&self) -> Option<serde_json::Value> {
        let count = self.count.swap(0, Relaxed);
        let (over_frame, over_slow, max) = (self.over_frame.swap(0, Relaxed), self.over_slow.swap(0, Relaxed), self.max_tenths.swap(0, Relaxed));
        let mut buckets = [0u32; BUCKETS];
        for (b, a) in buckets.iter_mut().zip(&self.buckets) {
            *b = a.swap(0, Relaxed);
        }
        if count == 0 {
            return None;
        }
        Some(serde_json::json!({
            "count": count, "over_16_7": over_frame, "over_40": over_slow,
            "p50_ms": quantile_ms(&buckets, 0.5), "p90_ms": quantile_ms(&buckets, 0.9), "p99_ms": quantile_ms(&buckets, 0.99),
            "max_ms": f64::from(max) / 10.0,
        }))
    }

    const fn new() -> Stage {
        Stage { count: AtomicU32::new(0), over_frame: AtomicU32::new(0), over_slow: AtomicU32::new(0), max_tenths: AtomicU32::new(0), buckets: [const { AtomicU32::new(0) }; BUCKETS] }
    }
}

pub struct Spans {
    stages: [Stage; STAGES.len()],
    /// How long each kind of render-thread message held the thread, wall time and the thread's own CPU time (the same buckets).
    messages: [Stage; MSG_KINDS.len()],
    messages_cpu: [Stage; MSG_KINDS.len()],
    /// The render thread's own CPU time since the last roll-up, in 100 ns units (GetThreadTimes).
    render_cpu_100ns: AtomicU64,
    /// How many histogram reads each trigger asked for since the last roll-up (by [`HISTOGRAM_WHY`]).
    histogram_asks: [AtomicU32; HISTOGRAM_WHY.len()],
}

impl Spans {
    pub const fn new() -> Spans {
        Spans { stages: [const { Stage::new() }; STAGES.len()], messages: [const { Stage::new() }; MSG_KINDS.len()], messages_cpu: [const { Stage::new() }; MSG_KINDS.len()], render_cpu_100ns: AtomicU64::new(0), histogram_asks: [const { AtomicU32::new(0) }; HISTOGRAM_WHY.len()] }
    }

    /// Count one render-thread message of `kind` (an index into [`MSG_KINDS`]) that held the thread for `wall_ms`, of which the thread
    /// itself ran for `cpu_ms` (the rest was waiting: a poll, a present, an acquire). Allocation-free.
    pub fn count_message(&self, kind: usize, wall_ms: f32, cpu_ms: f32) {
        self.messages[kind].count_one(wall_ms);
        self.messages_cpu[kind].count_one(cpu_ms);
    }

    /// Count one histogram read asked for by `why` (a name from [`HISTOGRAM_WHY`]; any other counts as "other"). One relaxed add.
    pub fn count_histogram_ask(&self, why: &str) {
        let i = HISTOGRAM_WHY.iter().position(|w| *w == why).unwrap_or(HISTOGRAM_WHY.len() - 1);
        self.histogram_asks[i].fetch_add(1, Relaxed);
    }

    /// Add the render thread's CPU time since its last reading.
    pub fn add_render_cpu(&self, units_100ns: u64) {
        self.render_cpu_100ns.fetch_add(units_100ns, Relaxed);
    }

    /// Count one stage of one frame. Allocation-free.
    pub fn count(&self, stage: usize, ms: f32) {
        self.stages[stage].count_one(ms);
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
            if let Some(v) = s.take() {
                stages.insert((*name).to_string(), v);
            }
        }
        let mut messages = serde_json::Map::new();
        for ((name, wall), cpu) in MSG_KINDS.iter().zip(&self.messages).zip(&self.messages_cpu) {
            let (wall, cpu) = (wall.take(), cpu.take());
            if let Some(wall) = wall {
                messages.insert((*name).to_string(), serde_json::json!({ "wall": wall, "cpu": cpu }));
            }
        }
        // 100 ns units to ms
        let render_cpu_ms = self.render_cpu_100ns.swap(0, Relaxed) as f64 / 10_000.0;
        let mut asks = serde_json::Map::new();
        for (name, n) in HISTOGRAM_WHY.iter().zip(&self.histogram_asks) {
            let n = n.swap(0, Relaxed);
            if n > 0 {
                asks.insert((*name).to_string(), n.into());
            }
        }
        if stages.is_empty() && messages.is_empty() && asks.is_empty() {
            return None;
        }
        Some(serde_json::json!({ "span_ms": span.as_millis() as u64, "stages": stages, "messages": messages, "histogram_asks": asks, "render_cpu_ms": render_cpu_ms }))
    }
}

/// Times one render-thread message from here to where it is dropped (a `continue` or a return included): two clock reads and a few relaxed
/// adds, nothing allocated or locked. It changes nothing the thread does.
pub struct MsgTimer(usize, Instant, u64);

impl MsgTimer {
    pub fn new(kind: usize) -> MsgTimer {
        MsgTimer(kind, Instant::now(), thread_cycles())
    }
}

impl Drop for MsgTimer {
    fn drop(&mut self) {
        let cpu_ms = thread_cycles().saturating_sub(self.2) as f64 / cycles_per_ms();
        SPANS.count_message(self.0, self.1.elapsed().as_secs_f32() * 1000.0, cpu_ms as f32);
    }
}

/// The calling thread's CPU cycles (QueryThreadCycleTime: exact per call, unlike GetThreadTimes, which ticks at about 15.6 ms); 0 where it
/// cannot be read.
#[cfg(windows)]
pub fn thread_cycles() -> u64 {
    use windows::Win32::System::Threading::GetCurrentThread;
    // Declared here rather than taken from the windows crate, whose binding sits behind a feature (Win32_System_WindowsProgramming) that
    // would rebuild the crate for one call. kernel32 exports it; the handle is passed as the pointer-sized value it is.
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0u64;
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread; `cycles` is a live local.
    if unsafe { QueryThreadCycleTime(GetCurrentThread().0, &mut cycles) } == 0 {
        return 0;
    }
    cycles
}

#[cfg(not(windows))]
pub fn thread_cycles() -> u64 {
    0
}

static CYCLES_PER_MS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// How many of the thread's cycles make a millisecond of CPU on this machine, measured once by running the calling thread for 5 ms (the
/// render thread does it before its first message, so no message pays for it). A turbo clock moves it by tens of percent either way: the
/// CPU column is an estimate, good enough against an 8 ms line, and says so here. 1 until calibrated, so an uncalibrated column reads
/// huge rather than small.
pub fn calibrate_cycles() {
    CYCLES_PER_MS.get_or_init(|| {
        let (t, c0) = (Instant::now(), thread_cycles());
        let mut x = 0u64;
        while t.elapsed() < Duration::from_millis(5) {
            x = x.wrapping_add(std::hint::black_box(1));
        }
        std::hint::black_box(x);
        let per_ms = thread_cycles().saturating_sub(c0) as f64 / (t.elapsed().as_secs_f64() * 1000.0);
        if per_ms.is_finite() && per_ms > 1000.0 { per_ms } else { 1.0 }
    });
}

fn cycles_per_ms() -> f64 {
    CYCLES_PER_MS.get().copied().unwrap_or(1.0)
}

/// The calling thread's CPU time (kernel and user), in 100 ns units; 0 where it cannot be read.
#[cfg(windows)]
pub fn thread_cpu_100ns() -> u64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread and the four out-pointers are live locals.
    if unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) }.is_err() {
        return 0;
    }
    let as_u64 = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    as_u64(kernel) + as_u64(user)
}

#[cfg(not(windows))]
pub fn thread_cpu_100ns() -> u64 {
    0
}

/// Called by the render thread as it goes round: at most once a second it adds the CPU time it has used since the last reading to the
/// roll-up (one clock read the rest of the time).
pub fn sample_render_cpu() {
    thread_local! {
        static LAST: std::cell::Cell<Option<(Instant, u64)>> = const { std::cell::Cell::new(None) };
    }
    LAST.with(|last| {
        let now = Instant::now();
        match last.get() {
            None => last.set(Some((now, thread_cpu_100ns()))),
            Some((at, cpu)) if now.saturating_duration_since(at) >= Duration::from_secs(1) => {
                let cpu_now = thread_cpu_100ns();
                SPANS.add_render_cpu(cpu_now.saturating_sub(cpu));
                last.set(Some((now, cpu_now)));
            }
            _ => {}
        }
    });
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
    crate::slider_timing::flush(); // #1170: a slider drag that is over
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
    fn each_kind_of_message_is_counted_under_its_name_and_the_cpu_is_rolled_up_and_zeroed() {
        let s = Spans::new();
        let (params, load) = (MSG_KINDS.iter().position(|k| *k == "params").unwrap(), MSG_KINDS.iter().position(|k| *k == "load").unwrap());
        for _ in 0..30 {
            s.count_message(params, 1.5, 1.2);
        }
        s.count_message(load, 90.0, 3.0); // long in wall time, mostly waiting
        s.add_render_cpu(25_000_000); // 2.5 s in 100 ns units
        let line = s.take_rollup(Duration::from_millis(1000)).expect("messages were counted");
        assert_eq!(line["messages"]["params"]["wall"]["count"], 30);
        assert_eq!(line["messages"]["load"]["wall"]["count"], 1);
        assert_eq!(line["messages"]["load"]["wall"]["over_40"], 1, "a long message shows");
        assert_eq!(line["messages"]["load"]["cpu"]["over_40"], 0, "but its own CPU is short: it was waiting");
        assert!(line["messages"]["load"]["cpu"]["max_ms"].as_f64().unwrap() < 8.0);
        assert!(line["messages"].get("rect").is_none(), "a kind that did not occur is left out");
        assert_eq!(line["render_cpu_ms"], 2500.0);
        assert!(s.take_rollup(Duration::from_millis(1000)).is_none(), "everything was zeroed");
    }

    #[test]
    fn each_histogram_read_is_counted_under_who_asked_and_what_is_not_a_known_trigger_is_other() {
        let s = Spans::new();
        for _ in 0..3 {
            s.count_histogram_ask("third");
        }
        s.count_histogram_ask("trailing");
        s.count_histogram_ask("not a trigger");
        let line = s.take_rollup(Duration::from_millis(1000)).expect("asks alone make a roll-up");
        assert_eq!(line["histogram_asks"]["third"], 3);
        assert_eq!(line["histogram_asks"]["trailing"], 1);
        assert_eq!(line["histogram_asks"]["other"], 1, "an unknown name is counted, not dropped");
        assert!(line["histogram_asks"].get("ready").is_none(), "a trigger that did not ask is left out");
        assert!(s.take_rollup(Duration::from_millis(1000)).is_none(), "everything was zeroed");
    }

    #[test]
    fn every_trigger_the_page_names_has_its_own_count() {
        for why in ["third", "trailing", "again", "retry", "ready", "open", "profile"] {
            let s = Spans::new();
            s.count_histogram_ask(why);
            let line = s.take_rollup(Duration::from_millis(1000)).unwrap();
            assert_eq!(line["histogram_asks"][why], 1, "{why}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_threads_cpu_time_grows_with_the_work_it_does() {
        let before = thread_cpu_100ns();
        let t = Instant::now();
        let mut x = 0u64;
        while t.elapsed() < Duration::from_millis(100) {
            x = x.wrapping_add(std::hint::black_box(1));
        }
        std::hint::black_box(x);
        let used_ms = (thread_cpu_100ns() - before) as f64 / 10_000.0;
        assert!((40.0..400.0).contains(&used_ms), "{used_ms} ms of CPU for 100 ms of spinning");
    }

    /// A message that waits (a sleep stands for a poll or a present) costs wall time and next to no CPU; one that spins costs both.
    #[cfg(windows)]
    #[test]
    fn a_waiting_message_is_long_in_wall_time_and_short_in_cpu_and_a_spinning_one_is_both() {
        calibrate_cycles();
        let cycles = |work: &dyn Fn()| {
            let (t, c0) = (Instant::now(), thread_cycles());
            work();
            (t.elapsed().as_secs_f64() * 1000.0, thread_cycles().saturating_sub(c0) as f64 / cycles_per_ms())
        };
        let (wall, cpu) = cycles(&|| std::thread::sleep(Duration::from_millis(60)));
        assert!(wall >= 55.0 && cpu < 8.0, "waiting: wall {wall} ms, cpu {cpu} ms");
        let (wall, cpu) = cycles(&|| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(60) {
                std::hint::black_box(0u64);
            }
        });
        assert!(wall >= 55.0 && cpu > 20.0, "spinning: wall {wall} ms, cpu {cpu} ms");
    }

    #[test]
    fn a_dropped_timer_counts_its_message() {
        let kind = MSG_KINDS.iter().position(|k| *k == "panes").unwrap();
        let before = SPANS.messages[kind].count.load(Relaxed);
        drop(MsgTimer::new(kind));
        assert!(SPANS.messages[kind].count.load(Relaxed) > before, "counted"); // other tests may count a pane too, so not an exact +1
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

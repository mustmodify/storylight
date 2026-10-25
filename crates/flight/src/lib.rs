//! The flight recorder's ring (#763, observability O4): spans of the last two minutes, kept in memory only.
//!
//! `let _s = flight::span("catalog.write", "catalog");` records the span (name, category, thread, start, length) when the guard drops,
//! into a bounded ring: nothing older than [`WINDOW`] and never more than [`CAP`] spans. There is no file and no network here; a later
//! slice writes the ring's last 30 s as Chrome-trace JSON when something was slow. A global off switch ([`set_enabled`]) makes every
//! span a no-op (one atomic load), so the recorder can be off outside dev mode if its cost asks for it.
//!
//! Times are microseconds since the first use in this process ([`now_us`]), from the monotonic clock.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How far back the ring reaches.
pub const WINDOW: Duration = Duration::from_secs(120);
/// The most spans the ring holds, whatever their age: the oldest go first. A span is 40 bytes, so this is about 8 MB at most.
pub const CAP: usize = 200_000;

/// One finished span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub name: &'static str,
    /// The part of the app it belongs to ("catalog", "decode", "command" ...): a Perfetto track group.
    pub cat: &'static str,
    /// A small number for the thread it ran on (1 for the first thread that recorded, and so on).
    pub tid: u32,
    pub start_us: u64,
    pub dur_us: u64,
}

impl Span {
    pub fn end_us(&self) -> u64 {
        self.start_us.saturating_add(self.dur_us)
    }
}

/// The bounded buffer, with its limits passed in so a test can use small ones.
#[derive(Debug)]
pub struct Ring {
    spans: VecDeque<Span>,
    window_us: u64,
    cap: usize,
}

impl Ring {
    pub fn new(window: Duration, cap: usize) -> Ring {
        Ring { spans: VecDeque::new(), window_us: window.as_micros() as u64, cap: cap.max(1) }
    }

    /// Keep `span`, as of `now_us`: spans that ended more than the window ago are dropped, then the oldest while over the cap.
    pub fn push(&mut self, span: Span, now_us: u64) {
        let oldest = now_us.saturating_sub(self.window_us);
        while self.spans.front().is_some_and(|s| s.end_us() < oldest) {
            self.spans.pop_front();
        }
        self.spans.push_back(span);
        while self.spans.len() > self.cap {
            self.spans.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The spans that overlap `[from_us, to_us]`, oldest start first.
    pub fn between(&self, from_us: u64, to_us: u64) -> Vec<Span> {
        let mut v: Vec<Span> = self.spans.iter().filter(|s| s.end_us() >= from_us && s.start_us <= to_us).cloned().collect();
        v.sort_by_key(|s| s.start_us);
        v
    }
}

static ENABLED: AtomicBool = AtomicBool::new(true);
static EPOCH: OnceLock<Instant> = OnceLock::new();
static RING: OnceLock<Mutex<Ring>> = OnceLock::new();
static NEXT_TID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static TID: u32 = NEXT_TID.fetch_add(1, Ordering::Relaxed) as u32;
}

fn ring() -> &'static Mutex<Ring> {
    RING.get_or_init(|| Mutex::new(Ring::new(WINDOW, CAP)))
}

/// Microseconds since the recorder's first use in this process.
pub fn now_us() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Turn the recorder on or off. Off, a span is one atomic load and records nothing; spans already in the ring stay.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// A span in progress: records itself when dropped.
#[must_use = "a span records when it is dropped; bind it to a variable (let _s = ...) so it lasts the work"]
pub struct Guard {
    name: &'static str,
    cat: &'static str,
    start_us: u64,
    live: bool,
}

/// Start a span that ends when the returned guard is dropped.
pub fn span(name: &'static str, cat: &'static str) -> Guard {
    let live = enabled();
    Guard { name, cat, start_us: if live { now_us() } else { 0 }, live }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.live {
            return;
        }
        let end = now_us();
        record(self.name, self.cat, self.start_us, end.saturating_sub(self.start_us));
    }
}

/// Record a span that was timed elsewhere (a command's stamps, say): it started at `start_us` ([`now_us`] time) and took `dur_us`.
pub fn record(name: &'static str, cat: &'static str, start_us: u64, dur_us: u64) {
    if !enabled() {
        return;
    }
    let tid = TID.with(|t| *t);
    let span = Span { name, cat, tid, start_us, dur_us };
    let now = start_us.saturating_add(dur_us);
    ring().lock().unwrap_or_else(|e| e.into_inner()).push(span, now);
}

/// The recorded spans overlapping the last `back` before now, oldest start first.
pub fn last(back: Duration) -> Vec<Span> {
    let now = now_us();
    between(now.saturating_sub(back.as_micros() as u64), now)
}

/// The recorded spans overlapping `[from_us, to_us]`, oldest start first.
pub fn between(from_us: u64, to_us: u64) -> Vec<Span> {
    ring().lock().unwrap_or_else(|e| e.into_inner()).between(from_us, to_us)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span_at(name: &'static str, start_us: u64, dur_us: u64) -> Span {
        Span { name, cat: "t", tid: 1, start_us, dur_us }
    }

    const SEC: u64 = 1_000_000;

    /// #763: the ring never holds more than its window: a span that ended more than two minutes before the newest is dropped.
    #[test]
    fn the_ring_never_holds_more_than_its_window() {
        let mut r = Ring::new(Duration::from_secs(120), 1_000);
        for i in 0..400u64 {
            r.push(span_at("tick", i * SEC, SEC / 2), i * SEC + SEC / 2);
        }
        // at 399.5 s the window reaches back to 279.5 s: only spans ending at or after that stay
        let first = r.between(0, u64::MAX)[0].clone();
        assert!(first.end_us() >= 399 * SEC + SEC / 2 - 120 * SEC, "the oldest kept ended {} us", first.end_us());
        assert!(r.len() <= 121, "{} spans in two minutes of one-a-second", r.len());
        assert!(r.len() >= 120);
    }

    /// ... nor more than its cap, whatever their age: the oldest go first.
    #[test]
    fn the_ring_never_holds_more_than_its_cap() {
        let mut r = Ring::new(Duration::from_secs(120), 10);
        for i in 0..50u64 {
            r.push(span_at("burst", 1_000 + i, 1), 1_000 + i);
        }
        assert_eq!(r.len(), 10);
        let kept = r.between(0, u64::MAX);
        assert_eq!(kept.first().unwrap().start_us, 1_040, "the ten newest stay");
        assert_eq!(kept.last().unwrap().start_us, 1_049);
    }

    /// The spans asked for are the ones that overlap the window, in start order, long ones that began earlier included.
    #[test]
    fn between_gives_the_overlapping_spans_oldest_start_first() {
        let mut r = Ring::new(Duration::from_secs(120), 100);
        r.push(span_at("before", 0, 100), 100);
        r.push(span_at("long", 50, 1_000), 1_050); // starts before the window, runs into it
        r.push(span_at("inside", 600, 100), 700);
        r.push(span_at("after", 5_000, 100), 5_100);
        let got: Vec<&str> = r.between(500, 1_200).iter().map(|s| s.name).collect();
        assert_eq!(got, ["long", "inside"]);
    }

    /// The global recorder: a span records its name, its thread and a length that holds the work, and nests inside its parent.
    /// (The tests below share the global ring and the switch, so they run one at a time and pick their own spans by name.)
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn a_span_records_its_length_thread_and_nesting() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        set_enabled(true);
        let from = now_us();
        {
            let _outer = span("test.outer", "test");
            std::thread::sleep(Duration::from_millis(20));
            {
                let _inner = span("test.inner", "test");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let got = between(from, now_us());
        let outer = got.iter().find(|s| s.name == "test.outer").expect("outer recorded");
        let inner = got.iter().find(|s| s.name == "test.inner").expect("inner recorded");
        assert!(outer.dur_us >= 40_000 && inner.dur_us >= 20_000, "{outer:?} {inner:?}");
        assert!(inner.start_us >= outer.start_us && inner.end_us() <= outer.end_us(), "the inner span lies inside the outer one");
        assert_eq!(outer.tid, inner.tid);
        let other = std::thread::spawn(|| {
            let _s = span("test.other-thread", "test");
        });
        other.join().unwrap();
        let t = between(from, now_us()).into_iter().find(|s| s.name == "test.other-thread").expect("recorded");
        assert_ne!(t.tid, outer.tid, "another thread has its own number");
    }

    /// Off, a span records nothing and costs one atomic load; on again, it records.
    #[test]
    fn off_records_nothing() {
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        set_enabled(false);
        let from = now_us();
        {
            let _s = span("test.while-off", "test");
        }
        record("test.recorded-while-off", "test", from, 10);
        assert!(between(from, now_us()).iter().all(|s| !s.name.starts_with("test.while-off") && s.name != "test.recorded-while-off"));
        set_enabled(true);
        {
            let _s = span("test.back-on", "test");
        }
        assert!(between(from, now_us()).iter().any(|s| s.name == "test.back-on"));
    }
}

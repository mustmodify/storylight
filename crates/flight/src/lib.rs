//! The flight recorder's ring (#763, observability O4): spans of the last two minutes, kept in memory only.
//!
//! `let _s = flight::span("catalog.write", "catalog");` records the span (name, category, thread, start, length) when the guard drops,
//! into a bounded ring: nothing older than [`WINDOW`] and never more than [`CAP`] spans. There is no file and no network here; a later
//! slice writes the ring's last 30 s as Chrome-trace JSON when something was slow. A global switch ([`set_enabled`]) makes every
//! span a no-op (one atomic load) while it is off, which is how it starts; the app turns it on in dev mode.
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

/// Off until the app turns it on (dev mode, for now: its cost outside dev mode is measured in #763 S5 before it is on for everyone).
static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: OnceLock<Instant> = OnceLock::new();
static RING: OnceLock<Mutex<Ring>> = OnceLock::new();
static NEXT_TID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static TID: u32 = NEXT_TID.fetch_add(1, Ordering::Relaxed) as u32;
}

fn ring() -> &'static Mutex<Ring> {
    RING.get_or_init(|| Mutex::new(Ring::new(WINDOW, CAP)))
}

/// The number [`Span::tid`] gives the calling thread: a test that reads its own spans back picks them by this, since while the recorder
/// is on, every other thread of the process records into the same ring (a parallel test's catalog write is also a "catalog.write").
pub fn this_thread() -> u32 {
    TID.with(|t| *t)
}

/// A lock for the tests of one binary that switch the recorder or read the ring: held for the whole test, so one test's [`set_enabled`]
/// cannot land in the middle of another's. (The recorder is process-wide; a test binary runs its tests on parallel threads.)
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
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

/// A span for waiting: recorded when it took at least `min_us` (a queue that let the work straight in is not worth a bar).
pub fn record_over(name: &'static str, cat: &'static str, start_us: u64, min_us: u64) {
    if !enabled() {
        return;
    }
    let dur = now_us().saturating_sub(start_us);
    if dur >= min_us {
        record(name, cat, start_us, dur);
    }
}

/// How long one bar of a long run is: [`Chunked`] records the work in pieces of about this length, so a file-by-file copy is a few bars a
/// second and not a bar a file.
pub const CHUNK_US: u64 = 250_000;

/// Work that goes on for a long time as many small steps (an import's files): `tick` after each step, and a span is recorded for each stretch of
/// about [`CHUNK_US`]; `finish` (or the drop) records the last. One atomic load a step while the recorder is off.
pub struct Chunked {
    name: &'static str,
    cat: &'static str,
    start_us: u64,
    every_us: u64,
    live: bool,
}

impl Chunked {
    pub fn new(name: &'static str, cat: &'static str) -> Chunked {
        Chunked::with_every(name, cat, CHUNK_US)
    }

    pub fn with_every(name: &'static str, cat: &'static str, every_us: u64) -> Chunked {
        let live = enabled();
        Chunked { name, cat, start_us: if live { now_us() } else { 0 }, every_us, live }
    }

    pub fn tick(&mut self) {
        if !self.live {
            return;
        }
        let now = now_us();
        if now.saturating_sub(self.start_us) >= self.every_us {
            record(self.name, self.cat, self.start_us, now - self.start_us);
            self.start_us = now;
        }
    }

    pub fn finish(&mut self) {
        if !self.live {
            return;
        }
        let now = now_us();
        if now > self.start_us {
            record(self.name, self.cat, self.start_us, now - self.start_us);
        }
        self.live = false;
    }
}

impl Drop for Chunked {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An event with a moment and no length: a click, a photo drawn, a task starting. The timeline shows it as a callout on its moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub name: &'static str,
    pub at_us: u64,
    /// How long the event says it took, when it says (an event's `ms`).
    pub ms: Option<f64>,
}

/// The most marks kept (the window as for spans).
pub const MARK_CAP: usize = 5_000;

fn marks() -> &'static Mutex<VecDeque<Mark>> {
    static MARKS: OnceLock<Mutex<VecDeque<Mark>>> = OnceLock::new();
    MARKS.get_or_init(Default::default)
}

/// Record an event that happened at `at_us` ([`now_us`] time). A no-op while the recorder is off.
pub fn mark(name: &str, at_us: u64, ms: Option<f64>) {
    if !enabled() {
        return;
    }
    let mark = Mark { name: intern(name), at_us, ms };
    let mut m = marks().lock().unwrap_or_else(|e| e.into_inner());
    let oldest = now_us().saturating_sub(WINDOW.as_micros() as u64);
    while m.front().is_some_and(|x| x.at_us < oldest) {
        m.pop_front();
    }
    m.push_back(mark);
    while m.len() > MARK_CAP {
        m.pop_front();
    }
}

/// The recorded marks in `[from_us, to_us]`, oldest first.
pub fn marks_between(from_us: u64, to_us: u64) -> Vec<Mark> {
    let m = marks().lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<Mark> = m.iter().filter(|x| x.at_us >= from_us && x.at_us <= to_us).cloned().collect();
    v.sort_by_key(|x| x.at_us);
    v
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

/// The most distinct names [`intern`] keeps.
const INTERN_CAP: usize = 2_000;

/// A `&'static str` for a name that arrives as a String (a command's name, from a stored row), so a span can carry it. The same text gives
/// the same string; past [`INTERN_CAP`] distinct names the rest are called "other", so a page gone wrong cannot grow memory.
pub fn intern(name: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<std::collections::HashMap<String, &'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = names.get(name) {
        return s;
    }
    if names.len() >= INTERN_CAP {
        return "other";
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(name.to_string(), leaked);
    leaked
}

/// A span from elsewhere (a command the timing store stamped, a long frame the page reported), to go into the same trace as the
/// recorder's own spans. Owned names, since they come from stored rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extra {
    pub name: String,
    pub cat: String,
    pub tid: u32,
    pub start_us: u64,
    pub dur_us: u64,
}

/// Unix time in milliseconds, now.
pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// [`now_us`] time of a Unix millisecond (a stamp in the timing store): the recorder's clock lined up with the wall clock at this
/// call, so a stored row lands where it really was in the ring. A moment before the process started gives 0.
pub fn us_of_unix_ms(ms: i64) -> u64 {
    let ago_ms = now_unix_ms() - ms;
    now_us().saturating_sub((ago_ms.max(0) as u64).saturating_mul(1000))
}

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Chrome trace JSON (the "X" complete-event form; opens in ui.perfetto.dev and chrome://tracing) of `spans` and `extra`.
/// `reason` is written as the trace's metadata, so the file says why it was written.
pub fn trace_json(spans: &[Span], extra: &[Extra], reason: &str) -> String {
    let mut out = String::with_capacity(64 + (spans.len() + extra.len()) * 96);
    out.push_str("{\"displayTimeUnit\":\"ms\",\"otherData\":{\"reason\":");
    json_str(reason, &mut out);
    out.push_str("},\"traceEvents\":[");
    let mut first = true;
    let mut event = |name: &str, cat: &str, tid: u32, ts: u64, dur: u64, out: &mut String| {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"name\":");
        json_str(name, out);
        out.push_str(",\"cat\":");
        json_str(cat, out);
        out.push_str(&format!(",\"ph\":\"X\",\"ts\":{ts},\"dur\":{dur},\"pid\":1,\"tid\":{tid}}}"));
    };
    for s in spans {
        event(s.name, s.cat, s.tid, s.start_us, s.dur_us, &mut out);
    }
    for e in extra {
        event(&e.name, &e.cat, e.tid, e.start_us, e.dur_us, &mut out);
    }
    out.push_str("]}");
    out
}

/// The trace files kept: the newest this many, or as many as fit in [`KEEP_BYTES`], whichever comes first (#763: traces are caches).
pub const KEEP_FILES: usize = 20;
/// ... and at most this many bytes in all.
pub const KEEP_BYTES: u64 = 200 * 1024 * 1024;

fn is_trace_file(name: &str) -> bool {
    name.starts_with("trace-") && name.ends_with(".json")
}

/// Write the ring's spans overlapping `[from_us, to_us]`, plus `extra`, as a trace file in `dir` (made if missing), and keep only the
/// newest [`KEEP_FILES`] trace files there (and at most [`KEEP_BYTES`]: see [`prune`]). The name is `trace-<unix seconds>-<sequence>-<reason>.json`, so names sort oldest first.
/// Returns the path. A file that cannot be written is an error for the caller to log, never a panic.
pub fn write_trace(dir: &std::path::Path, from_us: u64, to_us: u64, extra: &[Extra], reason: &str) -> std::io::Result<std::path::PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let spans = between(from_us, to_us);
    let json = trace_json(&spans, extra, reason);
    let word: String = reason.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(24).collect();
    let name = format!("trace-{:012}-{:04}-{word}.json", now_unix_ms() / 1000, SEQ.fetch_add(1, Ordering::Relaxed) % 10_000);
    let path = dir.join(name);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &path)?;
    prune(dir, KEEP_FILES, KEEP_BYTES);
    Ok(path)
}

/// A trace somebody asked for ("Write a trace now"); the others were written by a slow moment.
fn is_on_demand(name: &str) -> bool {
    name.ends_with("-on-demand.json")
}

/// Keep the newest `keep_files` trace files in `dir`, and no more than `keep_bytes` of them. The oldest AUTOMATIC trace goes first; a trace
/// asked for goes only when no automatic one is left. The newest file is never deleted, however big. Files that are not traces are left
/// alone. Called after each write and at startup (#763: a folder of traces can never fill the disk).
pub fn prune(dir: &std::path::Path, keep_files: usize, keep_bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(String, u64)> =
        rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?.len()))).filter(|(n, _)| is_trace_file(n)).collect();
    files.sort(); // names sort oldest first
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    while files.len() > 1 && (files.len() > keep_files || total > keep_bytes) {
        // never the newest (the last); the oldest automatic one, else the oldest of all
        let last = files.len() - 1;
        let at = files[..last].iter().position(|(n, _)| !is_on_demand(n)).unwrap_or(0);
        let (name, size) = files.remove(at);
        let _ = std::fs::remove_file(dir.join(name));
        total = total.saturating_sub(size);
    }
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
    use super::test_lock as one_at_a_time;

    #[test]
    fn a_span_records_its_length_thread_and_nesting() {
        let _g = one_at_a_time();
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
        let _g = one_at_a_time();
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

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-flight-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// #763 S2: the trace is Chrome-trace JSON: parseable, one "X" event per span with its name, category, thread, start and length,
    /// the other sources' spans in the same file, and awkward characters in a name escaped.
    #[test]
    fn the_trace_is_chrome_trace_json_of_the_spans_and_the_extra_ones() {
        let spans = [Span { name: "catalog.write", cat: "catalog", tid: 3, start_us: 1_000, dur_us: 400_000 }];
        let extra = [Extra { name: "command \"photo.flag.set\"\n".into(), cat: "command".into(), tid: 0, start_us: 1_200, dur_us: 50 }];
        let v: serde_json::Value = serde_json::from_str(&trace_json(&spans, &extra, "a 500 ms command")).expect("valid JSON");
        assert_eq!(v["otherData"]["reason"], "a 500 ms command");
        let ev = v["traceEvents"].as_array().unwrap();
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0]["name"].as_str(), ev[0]["cat"].as_str(), ev[0]["ph"].as_str()), (Some("catalog.write"), Some("catalog"), Some("X")));
        assert_eq!((ev[0]["ts"].as_u64(), ev[0]["dur"].as_u64(), ev[0]["tid"].as_u64()), (Some(1_000), Some(400_000), Some(3)));
        assert_eq!(ev[1]["name"], "command \"photo.flag.set\"\n", "the quote and the newline come back as they went in");
        let none: serde_json::Value = serde_json::from_str(&trace_json(&[], &[], "")).unwrap();
        assert!(none["traceEvents"].as_array().unwrap().is_empty());
    }

    /// The file holds the spans of the window asked for and not the rest of the ring.
    #[test]
    fn a_trace_file_holds_only_the_window_asked_for() {
        let _g = one_at_a_time();
        set_enabled(true);
        {
            let _a = span("test.s2.early", "test");
        }
        std::thread::sleep(Duration::from_millis(30));
        let mid = now_us();
        std::thread::sleep(Duration::from_millis(30));
        {
            let _b = span("test.s2.late", "test");
        }
        let dir = scratch("window");
        let path = write_trace(&dir, mid, now_us(), &[], "stall").unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let names: Vec<String> = v["traceEvents"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_string()).collect();
        assert!(names.contains(&"test.s2.late".to_string()) && !names.contains(&"test.s2.early".to_string()), "{names:?}");
        assert!(path.file_name().unwrap().to_string_lossy().ends_with("-stall.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The newest twenty files are kept: the 21st takes the oldest away, and a file that is not a trace is left alone.
    #[test]
    fn only_the_newest_twenty_trace_files_are_kept() {
        let _g = one_at_a_time();
        let dir = scratch("keep");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        let first = write_trace(&dir, 0, 0, &[], "one").unwrap();
        for _ in 0..19 {
            write_trace(&dir, 0, 0, &[], "x").unwrap();
        }
        let count = || std::fs::read_dir(&dir).unwrap().filter(|e| is_trace_file(&e.as_ref().unwrap().file_name().to_string_lossy())).count();
        assert_eq!(count(), 20);
        assert!(first.exists());
        let newest = write_trace(&dir, 0, 0, &[], "twenty-first").unwrap();
        assert_eq!(count(), 20, "the 21st file removes one");
        assert!(!first.exists(), "the oldest went");
        assert!(newest.exists());
        assert!(dir.join("notes.txt").exists(), "a file that is not a trace is never deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #763: 25 traces in the folder prune to 20 (as at startup); the automatic ones go before one somebody asked for; the byte cap holds
    /// too, and the newest file stays however big it is.
    #[test]
    fn pruning_takes_the_oldest_automatic_trace_first_and_holds_the_byte_cap() {
        let dir = scratch("prune");
        std::fs::create_dir_all(&dir).unwrap();
        // 25 files; the OLDEST is one somebody asked for, the rest automatic
        for i in 0..25u32 {
            let word = if i == 0 { "on-demand" } else { "slow-command" };
            std::fs::write(dir.join(format!("trace-{:012}-{:04}-{word}.json", 1000 + i, i)), "x".repeat(10)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        prune(&dir, 20, u64::MAX);
        let names = || {
            let mut v: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| is_trace_file(n)).collect();
            v.sort();
            v
        };
        assert_eq!(names().len(), 20);
        assert!(names()[0].ends_with("-on-demand.json"), "the one asked for stays; the five oldest automatic ones went: {:?}", names()[..3].to_vec());
        assert!(names()[1].contains("-0006-"), "{:?}", names()[1]);
        assert!(dir.join("notes.txt").exists());
        // bytes: 20 files of 10 bytes with a 95-byte cap leaves 9, the newest among them
        prune(&dir, 20, 95);
        assert_eq!(names().len(), 9);
        assert!(names().last().unwrap().contains("-0024-"), "the newest stays");
        // a cap smaller than the newest file still keeps that one
        prune(&dir, 20, 3);
        assert_eq!(names().len(), 1);
        assert!(names()[0].contains("-0024-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An interned name is the same string every time, and a flood of distinct names is capped.
    #[test]
    fn a_long_run_is_recorded_in_chunks_and_a_wait_only_when_it_was_one() {
        let _lock = test_lock();
        let was = enabled();
        set_enabled(true);
        let me = this_thread();
        let t0 = now_us();
        {
            let mut run = Chunked::with_every("chunk.test", "copy", 2_000);
            for _ in 0..6 {
                std::thread::sleep(Duration::from_millis(1));
                run.tick();
            }
        } // the drop records the last stretch
        record_over("wait.short", "wait", now_us(), 50_000); // no time at all
        let waited = now_us();
        std::thread::sleep(Duration::from_millis(3));
        record_over("wait.long", "wait", waited, 1_000);
        let mine: Vec<Span> = between(t0, now_us()).into_iter().filter(|s| s.tid == me).collect();
        set_enabled(was);
        let chunks: Vec<&Span> = mine.iter().filter(|s| s.name == "chunk.test" || s.name == "other").filter(|s| s.cat == "copy").collect();
        assert!(chunks.len() >= 2 && chunks.len() <= 4, "six 1 ms steps in 2 ms chunks are a few spans, not six and not one: {}", chunks.len());
        assert!(chunks.windows(2).all(|w| w[0].end_us() <= w[1].start_us + 1), "the chunks follow each other");
        assert!(!mine.iter().any(|s| s.cat == "wait" && s.dur_us < 1_000), "a wait that was not one is not recorded");
        assert_eq!(mine.iter().filter(|s| s.cat == "wait").count(), 1, "the long wait is");
    }

    #[test]
    fn marks_are_kept_in_order_and_only_while_the_recorder_is_on() {
        let _lock = test_lock();
        let was = enabled();
        set_enabled(false);
        mark("nothing", now_us(), None);
        set_enabled(true);
        let t = now_us();
        mark("later", t + 2_000, Some(3.5));
        mark("sooner", t + 1_000, None);
        let got: Vec<_> = marks_between(t, t + 5_000);
        set_enabled(was);
        // (names are not compared: the interning test fills the intern table, after which every name is "other")
        assert_eq!(got.iter().map(|m| m.at_us).collect::<Vec<_>>(), vec![t + 1_000, t + 2_000], "oldest first, and the one made while off is not there");
        assert_eq!(got[1].ms, Some(3.5));
        assert!(marks_between(t + 3_000, t + 9_000).is_empty(), "a window with none in it");
    }

    #[test]
    fn interning_gives_the_same_string_and_is_capped() {
        let a = intern("test.intern.same");
        let b = intern("test.intern.same");
        assert!(std::ptr::eq(a, b));
        assert_eq!(a, "test.intern.same");
        for i in 0..(INTERN_CAP + 10) {
            let _ = intern(&format!("test.intern.flood.{i}"));
        }
        assert_eq!(intern("test.intern.one-more-after-the-flood"), "other");
        assert_eq!(intern("test.intern.same"), "test.intern.same", "a name already kept still comes back as itself");
    }

    /// A stored row's wall-clock time lines up with the ring's clock: a stamp from 20 ms ago lands about 20 ms before now, and one
    /// from the future is now, never later.
    #[test]
    fn a_unix_stamp_lands_where_it_really_was_on_the_rings_clock() {
        let _ = now_us(); // start the clock
        std::thread::sleep(Duration::from_millis(50));
        let stamped = us_of_unix_ms(now_unix_ms() - 20);
        let now = now_us();
        let d = now.saturating_sub(stamped);
        assert!((15_000..200_000).contains(&d), "20 ms ago came out {d} us ago");
        assert!(us_of_unix_ms(now_unix_ms() + 5_000) <= now_us());
    }
}

//! The measuring line for waits (#976, docs/design/work-scheduling.md §6.2 step 0 and §11.2).
//!
//! Measure only: nothing here changes what runs or when. Every wait of background work (a job held in the queue, a chore paused by the
//! health gate, a thumbnail waiting for a decode permit) is counted here by kind, and the numbers the plan's targets are read from are
//! written to the event log:
//!
//! * `sched.wait`: one line per wait over 100 ms, written when the work ends, with the kind, its subject (a hash of the photo, stack or
//!   collection key, never a name), whether the subject was on screen when the wait began and when it ended, the place (today's lane),
//!   what held it, how long it waited and how long it then ran. Kinds in [`ROLLED_ONLY`] write no lines of their own (they are too many).
//! * `sched.wait.rollup`: about every 1.5 s, per kind and per "on screen when it was requested", the count, the waits over 100 ms, p50,
//!   p90, max and the total waited. EVERY wait of every kind is in it, long or short, so the share of time held can be worked out.
//!
//! The hot path (a thumbnail's permit) costs one `ln` and three atomic adds: the buckets are fixed arrays of atomics, quarter-octave wide
//! (4 per doubling, about 1.19x) from 1 ms to about 64 s, so a p90 is within 19% of the truth. Nothing is allocated, locked or formatted
//! on it; the roll-up is read and zeroed by the health monitor's tick, off every other thread.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Buckets per doubling.
const PER_OCTAVE: f64 = 4.0;
/// 1 ms to 2^16 ms (65.5 s) in quarter octaves, and one past it.
pub const BUCKETS: usize = 65;

/// The bucket a wait of `ms` belongs to: the smallest whose upper bound is at least `ms` (so every wait is at most 19% below its
/// bucket's bound). 0 for a millisecond or less; the last bucket takes everything longer than the range.
pub fn bucket_of(ms: f64) -> usize {
    if !(ms > 1.0) {
        return 0;
    }
    ((ms.log2() * PER_OCTAVE).ceil() as usize).min(BUCKETS - 1)
}

/// The upper bound of bucket `i`, in ms.
pub fn bucket_upper_ms(i: usize) -> f64 {
    (i as f64 / PER_OCTAVE).exp2()
}

/// The `q` quantile (0..1) of a histogram, as the upper bound of the bucket it falls in; 0 for an empty one.
pub fn quantile_ms(buckets: &[u32], q: f64) -> f64 {
    let total: u64 = buckets.iter().map(|&c| u64::from(c)).sum();
    if total == 0 {
        return 0.0;
    }
    let target = ((q * total as f64).ceil() as u64).clamp(1, total);
    let mut seen = 0u64;
    for (i, &c) in buckets.iter().enumerate() {
        seen += u64::from(c);
        if seen >= target {
            return bucket_upper_ms(i);
        }
    }
    bucket_upper_ms(buckets.len().saturating_sub(1))
}

/// The kinds counted (the job kinds as `task.start` names them, plus the thumbnail's permit); anything else is "other".
pub const KINDS: &[&str] = &["exif", "stacking", "sharpness", "stats", "analysis", "thumb", "rendered", "fill", "rawcheck", "cache-keys", "search", "tags", "thumb-sweep", "rendered-sweep", "record-sweep", "other"];

/// Kinds that write no `sched.wait` line of their own, only the roll-up (a fixed list, not a rate check: thumbnails and camera data are
/// too many). The reading script flags any other kind going over 10 a second, and it is added here then.
pub const ROLLED_ONLY: &[&str] = &["thumb", "exif", "sharpness", "stats"];

/// A wait over this long gets its own line (a kind not in [`ROLLED_ONLY`]) and counts in the roll-up's `over_100ms`.
pub const LINE_OVER_MS: f64 = 100.0;

fn kind_index(kind: &str) -> usize {
    KINDS.iter().position(|k| *k == kind).unwrap_or(KINDS.len() - 1)
}

/// One kind's waits on one side of "on screen when requested".
struct Bin {
    count: AtomicU32,
    over_100: AtomicU32,
    /// Waits whose subject was on screen when requested and no longer when served.
    left: AtomicU32,
    sum_ms: AtomicU64,
    max_ms: AtomicU32,
    buckets: [AtomicU32; BUCKETS],
    /// Waits by the place A1 computed for them (#985): index 0 not known, 1 to 7 the places.
    by_place: [AtomicU32; 8],
    /// The same waits by the place they had when they were QUEUED (#1016), for work that waits long enough to leave the screen before it runs.
    by_place_at_push: [AtomicU32; 8],
}

impl Bin {
    const fn new() -> Bin {
        Bin { count: AtomicU32::new(0), over_100: AtomicU32::new(0), left: AtomicU32::new(0), sum_ms: AtomicU64::new(0), max_ms: AtomicU32::new(0), buckets: [const { AtomicU32::new(0) }; BUCKETS], by_place: [const { AtomicU32::new(0) }; 8], by_place_at_push: [const { AtomicU32::new(0) }; 8] }
    }

    fn add(&self, ms: f64, left: bool, place: u8, place_at_push: u8) {
        self.count.fetch_add(1, Relaxed);
        self.by_place[usize::from(place).min(7)].fetch_add(1, Relaxed);
        self.by_place_at_push[usize::from(place_at_push).min(7)].fetch_add(1, Relaxed);
        if left {
            self.left.fetch_add(1, Relaxed);
        }
        if ms > LINE_OVER_MS {
            self.over_100.fetch_add(1, Relaxed);
        }
        self.sum_ms.fetch_add(ms as u64, Relaxed);
        self.max_ms.fetch_max(ms as u32, Relaxed);
        self.buckets[bucket_of(ms)].fetch_add(1, Relaxed);
    }

    /// Read and zero.
    fn take(&self) -> Taken {
        let count = self.count.swap(0, Relaxed);
        let mut buckets = [0u32; BUCKETS];
        for (b, a) in buckets.iter_mut().zip(&self.buckets) {
            *b = a.swap(0, Relaxed);
        }
        let mut by_place = [0u32; 8];
        for (b, a) in by_place.iter_mut().zip(&self.by_place) {
            *b = a.swap(0, Relaxed);
        }
        let mut by_place_at_push = [0u32; 8];
        for (b, a) in by_place_at_push.iter_mut().zip(&self.by_place_at_push) {
            *b = a.swap(0, Relaxed);
        }
        Taken { count, over_100: self.over_100.swap(0, Relaxed), left: self.left.swap(0, Relaxed), sum_ms: self.sum_ms.swap(0, Relaxed), max_ms: self.max_ms.swap(0, Relaxed), buckets, by_place, by_place_at_push }
    }
}

/// What a [`Bin`] held.
pub struct Taken {
    pub count: u32,
    pub over_100: u32,
    pub left: u32,
    pub sum_ms: u64,
    pub max_ms: u32,
    pub buckets: [u32; BUCKETS],
    pub by_place: [u32; 8],
    pub by_place_at_push: [u32; 8],
}

static BINS: [[Bin; 2]; KINDS.len()] = [const { [Bin::new(), Bin::new()] }; KINDS.len()];

/// Count one wait. `on_screen` is whether its subject was on screen when it was requested (unknown counts as not) and `on_screen_end`
/// when it was served: a wait that began on screen and ended off it counts in `left_screen`. Allocation-free: use this on a hot path.
pub fn count(kind: &str, on_screen: Option<bool>, on_screen_end: Option<bool>, waited_ms: f64) {
    count_at(kind, on_screen, on_screen_end, waited_ms, 0);
}

/// [`count`] with the place A1 computed for the work (1 to 7; 0 when it is not known), for the roll-up's `by_place`.
pub fn count_at(kind: &str, on_screen: Option<bool>, on_screen_end: Option<bool>, waited_ms: f64, place: u8) {
    count_at_push(kind, on_screen, on_screen_end, waited_ms, place, 0);
}

/// [`count_at`] with the place the work had when it was queued as well (0 when not known), for the roll-up's `by_place_at_push` (#1016).
pub fn count_at_push(kind: &str, on_screen: Option<bool>, on_screen_end: Option<bool>, waited_ms: f64, place: u8, place_at_push: u8) {
    BINS[kind_index(kind)][usize::from(on_screen == Some(true))].add(waited_ms.max(0.0), on_screen == Some(true) && on_screen_end == Some(false), place, place_at_push);
}

/// The roll-up lines for the span since the last flush: one per kind and side that had a wait.
pub fn rollup_lines(span: Duration) -> Vec<serde_json::Value> {
    rollup_lines_of(span, None)
}

/// [`rollup_lines`] for one kind only (a test reads its own kind without zeroing the others').
pub fn rollup_lines_of(span: Duration, only: Option<&str>) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for (k, kind) in KINDS.iter().enumerate() {
        if only.is_some_and(|o| o != *kind) {
            continue;
        }
        for (side, bin) in BINS[k].iter().enumerate() {
            let t = bin.take();
            if t.count == 0 {
                continue;
            }
            out.push(serde_json::json!({
                "kind": kind, "on_screen": side == 1, "span_ms": span.as_millis() as u64, "count": t.count, "over_100ms": t.over_100, "left_screen": t.left,
                "p50_ms": quantile_ms(&t.buckets, 0.5), "p90_ms": quantile_ms(&t.buckets, 0.9), "max_ms": t.max_ms, "sum_ms": t.sum_ms, "by_place": t.by_place, "by_place_at_push": t.by_place_at_push,
            }));
        }
    }
    out
}

// ---------------------------------------------------------------- work redone (#985, §11.5)

/// Note that a pass of `kind` ran for `photo` (a path, in any spelling: it is canonicalised as it is hashed) and say whether this process ran
/// that kind for that photo before, which means its first result was stored and this one is the same work again (a photo edited since is
/// counted too: the report says "repeat", not "waste"). Counted per kind for `redone_lines_of`. Lock-free and allocation-free: a bit per
/// (kind, photo) hash in a fixed 2 MiB table, so a repeat can be over-counted by the table's fill (0.3% at 50,000 distinct photo passes),
/// never under-counted.
pub fn note_run(kind: &str, photo: &str) -> bool {
    let k = kind_index(kind);
    let mut h: u64 = 0xcbf29ce484222325;
    let mut feed = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    };
    kind.bytes().for_each(&mut feed);
    feed(0xff);
    let mut buf = [0u8; 4];
    for c in photo.chars() {
        let c = if c == '\\' { '/' } else { c.to_ascii_lowercase() };
        c.encode_utf8(&mut buf).bytes().for_each(&mut feed);
    }
    h ^= h >> 29;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 32;
    let bit = (h as usize) & (SEEN_BITS - 1);
    let mask = 1u64 << (bit & 63);
    let before = SEEN[bit >> 6].fetch_or(mask, Relaxed);
    RUNS[k].fetch_add(1, Relaxed);
    let again = before & mask != 0;
    if again {
        REPEATS[k].fetch_add(1, Relaxed);
    }
    again
}

/// One bit per (kind, photo) hash: 2^24 bits = 2 MiB of zero pages, touched only as photos run.
const SEEN_BITS: usize = 1 << 24;
static SEEN: [AtomicU64; SEEN_BITS / 64] = [const { AtomicU64::new(0) }; SEEN_BITS / 64];
static RUNS: [AtomicU32; KINDS.len()] = [const { AtomicU32::new(0) }; KINDS.len()];
static REPEATS: [AtomicU32; KINDS.len()] = [const { AtomicU32::new(0) }; KINDS.len()];

/// The `sched.redone` lines for the span since the last flush: per kind that ran anything, the passes run and how many were repeats.
pub fn redone_lines_of(span: Duration, only: Option<&str>) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for (k, kind) in KINDS.iter().enumerate() {
        if only.is_some_and(|o| o != *kind) {
            continue;
        }
        let (runs, repeats) = (RUNS[k].swap(0, Relaxed), REPEATS[k].swap(0, Relaxed));
        if runs > 0 {
            out.push(serde_json::json!({ "kind": kind, "span_ms": span.as_millis() as u64, "runs": runs, "repeats": repeats }));
        }
    }
    out
}

/// Write the roll-up if a second has passed since the last (called from the health monitor's tick, which comes about every 1.5 s).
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
    for line in rollup_lines(span) {
        crate::applog::event(&crate::applog::Event::new("sched.wait.rollup").extra(line));
    }
    for line in redone_lines_of(span, None) {
        crate::applog::event(&crate::applog::Event::new("sched.redone").extra(line));
    }
}

/// A stable short key for a photo, stack or collection: FNV-1a of its canonical key, hex. Ids, never names, in the log.
pub fn subject_key(canon_key: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in canon_key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// One finished wait.
pub struct Wait<'a> {
    pub kind: &'a str,
    /// "photo", "stack", "collection" or "none".
    pub subject_kind: &'static str,
    /// The canonical key of the subject (hashed for the log); empty for none.
    pub subject: &'a str,
    /// Today's lane name, "permit" or "none".
    pub place: &'a str,
    /// What held it: "health:red", "health:orange", "splash", "collection-hold", "permit-busy", "queue-behind:N", "none".
    pub reason: &'a str,
    /// The collection the work is in, when the subject is a photo or a stack (A1's "this collection" and "elsewhere" need it); "" if unknown.
    pub collection: &'a str,
    pub on_screen_start: Option<bool>,
    pub on_screen_end: Option<bool>,
    /// The place number the work had when it was queued (0 when not known): where it stood then, which can differ from its place now after a long wait (#1016).
    pub place_at_push: u8,
    pub waited_ms: f64,
    /// How long the work then ran, when known.
    pub ran_ms: Option<f64>,
}

/// The `sched.wait` line for a wait, if it gets one: not for a rolled-up-only kind, and not for a wait of 100 ms or less. Pure.
pub fn wait_line(w: &Wait, place_new: Option<storylight_metrics::place::Place>) -> Option<serde_json::Value> {

    if ROLLED_ONLY.contains(&w.kind) || w.waited_ms <= LINE_OVER_MS {
        return None;
    }
    Some(serde_json::json!({
        "kind": w.kind, "subject_kind": w.subject_kind, "subject": if w.subject.is_empty() { serde_json::Value::Null } else { subject_key(w.subject).into() },
        "place": w.place, "reason": w.reason, "on_screen_start": w.on_screen_start, "on_screen_end": w.on_screen_end,
        "place_new": place_new.map(|p| p.number()), "place_new_name": place_new.map(|p| p.name()), "place_at_push": w.place_at_push,
        "waited_ms": w.waited_ms.round(), "ran_ms": w.ran_ms.map(f64::round),
    }))
}

/// Record a finished wait: into the roll-up always, and as its own line when it gets one.
pub fn record(w: &Wait) {
    let place_new = crate::work::shadow_place(w.subject_kind, w.subject, w.collection);
    count_at_push(w.kind, w.on_screen_start, w.on_screen_end, w.waited_ms, place_new.map_or(0, |p| p.number()), w.place_at_push);
    if let Some(line) = wait_line(w, place_new) {
        crate::applog::event(&crate::applog::Event::new("sched.wait").extra(line));
    }
}

/// The fields of a `catalog.write.wait` line (#1005): who waited for the catalog writer, and the catalog-write band at that moment. The line
/// carries the wait as its `ms`. #1014: also the LAST holder (the last thread to let go before the waiter got the lock; if the writer changed
/// hands during the wait it is the final one, not the one the wait began behind): its thread, the catalog method that took the writer, and how
/// long that hold lasted. Pure.
pub fn catalog_write_wait_extra(s: &storylight_catalog::timing::SlowWrite, band: storylight_metrics::Band) -> serde_json::Value {
    let mut x = serde_json::json!({ "waiter": s.thread, "band": band });
    if let Some(h) = &s.last_holder {
        x["last_holder"] = serde_json::json!(h.thread);
        x["last_holder_site"] = serde_json::json!(h.site);
        x["last_holder_held_ms"] = serde_json::json!(h.held_ms.round());
    }
    x
}

/// The fields of a `catalog.write.held` line (#1014): the thread that held the catalog writer over 100 ms and the catalog method that took it.
/// The line carries the hold as its `ms`. Pure.
pub fn catalog_write_held_extra(s: &storylight_catalog::timing::SlowHold) -> serde_json::Value {
    // Where a transaction's time went (#1051), whole milliseconds: the wait at BEGIN for another connection's lock, the closure, the commit (the WAL autocheckpoint
    // runs inside it). All 0 for a hold that was not a transaction.
    serde_json::json!({ "holder": s.thread, "site": s.site, "begin_ms": s.phases.begin_ms.round(), "body_ms": s.phases.body_ms.round(), "commit_ms": s.phases.commit_ms.round() })
}

/// Writes `catalog.write.wait` whenever a thread waited over 100 ms for the catalog writer (#1005): before the writer is raised for its holder, the
/// numbers come from JW's launches. Once, at startup. The hook runs on the waiting thread and only queues a log line.
pub fn install_catalog_write_wait_line() {
    storylight_catalog::timing::set_slow_write_hook(|s| {
        let band = crate::tasks::band_for(crate::tasks::Resource::CatalogWrite);
        crate::applog::event(&crate::applog::Event::new("catalog.write.wait").ms(s.waited_ms).extra(catalog_write_wait_extra(s, band)));
    });
    // #1014: one line per hold over 100 ms, written after the holder let go of the writer.
    storylight_catalog::timing::set_slow_hold_hook(|s| {
        crate::applog::event(&crate::applog::Event::new("catalog.write.held").ms(s.held_ms).extra(catalog_write_held_extra(s)));
    });
}

#[cfg(test)]
mod tests {
    /// #1005: the line names the waiter and the band.
    #[test]
    fn a_catalog_write_wait_line_names_the_waiter_and_the_band() {
        let s = storylight_catalog::timing::SlowWrite { waited_ms: 420.0, thread: "sl-work-1".into(), last_holder: None };
        let x = super::catalog_write_wait_extra(&s, storylight_metrics::Band::Red);
        assert_eq!((x["waiter"].as_str(), x["band"].as_str()), (Some("sl-work-1"), Some("red")), "{x}");
        assert!(x.get("last_holder").is_none(), "no holder known, no holder fields: {x}");
    }

    /// #1014: the wait line names the last holder, the catalog method that took the writer and how long it held; the held line names the holder
    /// and the method.
    #[test]
    fn the_catalog_lines_name_the_last_holder_and_the_method() {
        use storylight_catalog::timing::{Holder, SlowHold, SlowWrite};
        let w = SlowWrite {
            waited_ms: 390.0,
            thread: "tokio-rt-worker".into(),
            last_holder: Some(Holder { thread: "sl-work-3".into(), site: "lib.rs:3392".into(), held_ms: 388.4 }),
        };
        let x = super::catalog_write_wait_extra(&w, storylight_metrics::Band::Green);
        assert_eq!(
            (x["last_holder"].as_str(), x["last_holder_site"].as_str(), x["last_holder_held_ms"].as_f64()),
            (Some("sl-work-3"), Some("lib.rs:3392"), Some(388.0)),
            "{x}"
        );
        let h = super::catalog_write_held_extra(&SlowHold { held_ms: 388.4, thread: "sl-work-3".into(), site: "lib.rs:3392".into(), phases: storylight_catalog::timing::Phases { begin_ms: 3.4, body_ms: 1.2, commit_ms: 383.6 } });
        assert_eq!((h["holder"].as_str(), h["site"].as_str()), (Some("sl-work-3"), Some("lib.rs:3392")), "{h}");
        assert_eq!((h["begin_ms"].as_f64(), h["body_ms"].as_f64(), h["commit_ms"].as_f64()), (Some(3.0), Some(1.0), Some(384.0)), "the three phases of a transaction are on the line (#1051): {h}");
    }

    use super::*;

    fn w<'a>(kind: &'a str, waited_ms: f64) -> Wait<'a> {
        Wait { kind, subject_kind: "photo", subject: "e:/photos/a.cr3", collection: "e:/photos", place: "Collection", reason: "health:red", on_screen_start: Some(true), on_screen_end: Some(false), place_at_push: 2, waited_ms, ran_ms: Some(40.0) }
    }

    /// #985 (A2): every line carries the place A1 computes beside today's lane, as a number and a name, and null when the page has not
    /// reported yet.
    #[test]
    fn a_line_carries_the_computed_place_beside_todays_lane() {
        use storylight_metrics::place::Place;
        let line = wait_line(&w("analysis", 450.0), Some(Place::OnScreen)).unwrap();
        assert_eq!((line["place_new"].as_u64(), line["place_new_name"].as_str(), line["place"].as_str()), (Some(2), Some("on screen"), Some("Collection")));
        let unknown = wait_line(&w("analysis", 450.0), None).unwrap();
        assert!(unknown["place_new"].is_null() && unknown["place_new_name"].is_null(), "{unknown}");
    }

    /// The roll-up counts the waits by the place computed for them (index 0: not known), beside the count by "on screen".
    #[test]
    fn the_rollup_counts_waits_by_computed_place() {
        let kind = "cache-keys"; // a kind no other test in this process counts
        count_at(kind, Some(true), Some(true), 10.0, 2);
        count_at(kind, Some(true), Some(true), 10.0, 2);
        count_at(kind, Some(false), None, 10.0, 6);
        count(kind, Some(false), None, 10.0); // not known
        let lines = rollup_lines_of(Duration::from_secs(1), Some(kind));
        let on = lines.iter().find(|l| l["on_screen"] == true).unwrap();
        let off = lines.iter().find(|l| l["on_screen"] == false).unwrap();
        assert_eq!(on["by_place"], serde_json::json!([0, 0, 2, 0, 0, 0, 0, 0]));
        assert_eq!(off["by_place"], serde_json::json!([1, 0, 0, 0, 0, 0, 1, 0]));
    }

    /// #1016: the roll-up also counts the waits by the place they had when they were queued, which differs from the place at the end for work that
    /// waits long enough to leave the screen (sharpness: 8.9 s).
    #[test]
    fn the_rollup_counts_waits_by_the_place_they_had_when_queued() {
        let kind = "search"; // a kind no other test in this process counts
        count_at_push(kind, Some(true), Some(false), 10.0, 6, 2); // queued on screen, ended elsewhere
        count_at_push(kind, Some(true), Some(true), 10.0, 2, 2);
        count_at(kind, Some(true), Some(true), 10.0, 2); // queued place not known
        let lines = rollup_lines_of(Duration::from_secs(1), Some(kind));
        let on = lines.iter().find(|l| l["on_screen"] == true).unwrap();
        assert_eq!(on["by_place"], serde_json::json!([0, 0, 2, 0, 0, 0, 1, 0]));
        assert_eq!(on["by_place_at_push"], serde_json::json!([1, 0, 2, 0, 0, 0, 0, 0]));
    }

    /// #985: a pass of a kind for a photo that ran before in this process is a repeat; the photo's spelling does not matter, the kind does.
    #[test]
    fn a_second_run_of_the_same_kind_and_photo_is_redone() {
        assert!(!note_run("thumb", "C:\\redone-test\\a\\1.cr3"), "the first time");
        assert!(note_run("thumb", "c:/redone-test/a/1.cr3"), "the same photo in another spelling");
        assert!(!note_run("rendered", "c:/redone-test/a/1.cr3"), "another kind of pass is its own work");
        assert!(!note_run("thumb", "c:/redone-test/a/2.cr3"), "another photo");
    }

    /// The counts per kind: passes run and repeats; read once, then zeroed.
    #[test]
    fn the_redone_lines_count_runs_and_repeats_per_kind() {
        let kind = "rawcheck"; // a kind no other test notes
        for p in ["c:/redone-test/b/1.cr3", "c:/redone-test/b/1.cr3", "c:/redone-test/b/2.cr3", "C:\\redone-test\\b\\1.CR3"] {
            note_run(kind, p);
        }
        let lines = redone_lines_of(Duration::from_secs(2), Some(kind));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!((lines[0]["kind"].as_str(), lines[0]["runs"].as_u64(), lines[0]["repeats"].as_u64(), lines[0]["span_ms"].as_u64()), (Some(kind), Some(4), Some(2), Some(2000)));
        assert!(redone_lines_of(Duration::from_secs(1), Some(kind)).is_empty(), "read once: zeroed");
    }

    #[test]
    fn buckets_are_quarter_octaves_from_one_ms_to_about_a_minute() {
        assert_eq!((bucket_of(0.2), bucket_of(1.0), bucket_of(2.0), bucket_of(4.0)), (0, 0, 4, 8), "4 buckets per doubling");
        assert_eq!(bucket_of(1.0e9), BUCKETS - 1, "past the range: the last bucket");
        assert!(bucket_upper_ms(BUCKETS - 1) > 60_000.0 && bucket_upper_ms(BUCKETS - 1) < 70_000.0);
        // every wait is within one bucket (about 19%) of its bucket's bound
        for ms in [1.5, 7.0, 99.0, 1500.0, 2900.0, 8000.0, 40_000.0] {
            let up = bucket_upper_ms(bucket_of(ms));
            assert!(up >= ms && up / ms < 1.19 + 1e-9, "{ms} -> {up}");
        }
    }

    /// The plan's targets are 2 s, 3 s and 8 s: a p90 tells 1.5 s from 2.9 s (log2 buckets could not).
    #[test]
    fn a_p90_tells_one_and_a_half_seconds_from_three() {
        let mut a = [0u32; BUCKETS];
        let mut b = [0u32; BUCKETS];
        for _ in 0..100 {
            a[bucket_of(1500.0)] += 1;
            b[bucket_of(2900.0)] += 1;
        }
        let (pa, pb) = (quantile_ms(&a, 0.9), quantile_ms(&b, 0.9));
        assert!((1500.0..1800.0).contains(&pa) && (2900.0..3500.0).contains(&pb), "{pa} {pb}");
        assert_eq!(quantile_ms(&[0u32; BUCKETS], 0.9), 0.0, "empty");
    }

    #[test]
    fn the_quantiles_follow_the_counts() {
        let mut h = [0u32; BUCKETS];
        for ms in [5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 5.0, 2000.0] {
            h[bucket_of(ms)] += 1;
        }
        assert!(quantile_ms(&h, 0.5) < 6.0, "the middle is 5 ms");
        assert!(quantile_ms(&h, 0.9) < 6.0, "9 of 10 are 5 ms");
        assert!(quantile_ms(&h, 0.95) >= 2000.0, "the tail is the slow one");
    }

    /// A rolled-up-only kind writes no line however long it waited; a short wait of any kind writes none; a long wait of another kind does.
    #[test]
    fn which_waits_get_their_own_line() {
        assert!(wait_line(&w("thumb", 5000.0), None).is_none() && wait_line(&w("exif", 5000.0), None).is_none(), "only the roll-up");
        assert!(wait_line(&w("sharpness", 5000.0), None).is_none() && wait_line(&w("stats", 5000.0), None).is_none(), "207 a pass is too many lines (#994)");
        assert!(wait_line(&w("analysis", 100.0), None).is_none(), "100 ms is not over 100 ms");
        let line = wait_line(&w("analysis", 450.4), None).expect("a long wait of an ordinary kind");
        assert_eq!((line["kind"].as_str(), line["reason"].as_str(), line["waited_ms"].as_f64(), line["ran_ms"].as_f64()), (Some("analysis"), Some("health:red"), Some(450.0), Some(40.0)));
        assert_eq!((line["on_screen_start"].as_bool(), line["on_screen_end"].as_bool(), line["place"].as_str()), (Some(true), Some(false), Some("Collection")));
    }

    /// Ids, never names: the subject is a hash, stable, and not the path.
    #[test]
    fn the_subject_is_a_key_never_a_name() {
        let line = wait_line(&w("analysis", 500.0), None).unwrap();
        let s = line["subject"].as_str().unwrap();
        assert_eq!(s.len(), 16);
        assert!(!s.contains("photos") && !s.contains("cr3"));
        assert_eq!(s, subject_key("e:/photos/a.cr3"), "stable");
        assert_ne!(s, subject_key("e:/photos/b.cr3"));
        let none = Wait { subject: "", subject_kind: "none", ..w("analysis", 500.0) };
        assert!(wait_line(&none, None).unwrap()["subject"].is_null());
    }

    /// Every wait counts in the roll-up (long or short, lined or not), split by on screen when requested, with p50/p90/max and the waits
    /// over 100 ms; reading zeroes it.
    #[test]
    fn the_rollup_counts_every_wait_split_by_on_screen_and_resets() {
        let kind = "rawcheck"; // a kind no other test in this process counts
        for ms in [10.0, 20.0, 30.0, 250.0] {
            count(kind, Some(true), Some(true), ms);
        }
        count(kind, Some(true), Some(false), 40.0); // began on screen, served off it
        count(kind, Some(false), None, 5000.0);
        count(kind, None, None, 7.0); // unknown counts as not on screen
        let lines: Vec<_> = rollup_lines_of(Duration::from_millis(1500), Some(kind));
        let on = lines.iter().find(|l| l["on_screen"] == true).expect("the on-screen side");
        let off = lines.iter().find(|l| l["on_screen"] == false).expect("the other side");
        assert_eq!((on["count"].as_u64(), on["over_100ms"].as_u64(), on["max_ms"].as_u64(), on["sum_ms"].as_u64(), on["span_ms"].as_u64(), on["left_screen"].as_u64()), (Some(5), Some(1), Some(250), Some(350), Some(1500), Some(1)));
        assert_eq!((off["count"].as_u64(), off["over_100ms"].as_u64(), off["max_ms"].as_u64()), (Some(2), Some(1), Some(5000)));
        assert!(on["p50_ms"].as_f64().unwrap() < 40.0 && on["p90_ms"].as_f64().unwrap() >= 250.0, "{on}");
        assert!(rollup_lines_of(Duration::from_secs(1), Some(kind)).is_empty(), "read once: zeroed");
    }

    #[test]
    fn an_unknown_kind_is_counted_as_other() {
        assert_eq!(kind_index("no such kind"), KINDS.len() - 1);
        assert_eq!(KINDS[KINDS.len() - 1], "other");
    }
}

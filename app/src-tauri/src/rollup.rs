#![allow(dead_code)] // the readers (merged, read_range, the buckets) are for the timeline and the speed view (#817)

//! Speed over months from the event log (#819): raw events kept 90 days, a rollup of each finished day kept two years.
//!
//! The event file of a day (`events-YYYY-MM-DD.jsonl`, #818) is the raw record. Once the day is over, here:
//!  - it is ROLLED UP into `rollups/rollup-YYYY-MM-DD.json`: for each build, event name, photo count and dev_build, a HISTOGRAM of the
//!    durations (fixed log-scale bins, ten to a decade), not percentiles. Histograms of any days add exactly, so a week's, a month's or
//!    a build's p50, p90 and p99 come from the merged counts when READ; percentiles of days cannot be merged.
//!  - the raw file is gzip-compressed (`.jsonl.gz`), and raw files past 90 days and rollups past two years are deleted.
//!
//! Photo counts are kept exactly up to [`N_CAP`] (210 and more share one value), and JW's size buckets (<10, 09-06, 20-29, 30-49, 50-79,
//! 80-129, 130-209, 210+) are applied only when reading ([`bucket_of`]), so they can change later without rolling anything again. Whether a
//! developer build was running (`dev_build`) is joined from the lease store when the day is read (#821). Every step is idempotent and
//! writes through a temp file renamed into place, so a crash leaves the day for the next run.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use storylight_devtools::BuildRun;

/// How many days of raw events are kept.
pub const RAW_DAYS: i64 = 90;
/// How many days of rollups are kept (two years).
pub const ROLLUP_DAYS: i64 = 730;
/// The largest photo count kept exactly: this many or more is one value (the top size bucket starts here).
pub const N_CAP: u32 = 210;

const BINS_PER_DECADE: f64 = 10.0;
/// Bin 0 holds everything under this many milliseconds; each bin after it is a tenth of a decade wider.
const FLOOR_MS: f64 = 0.1;
/// The last bin (up to 100,000,000 ms); longer is clamped into it.
const MAX_BIN: u16 = 89;

/// The bin a duration falls in: `[FLOOR * 10^(b/10), FLOOR * 10^((b+1)/10))`, each about 26 % wider than the one before.
pub fn bin_of(ms: f64) -> u16 {
    if !(ms > FLOOR_MS) {
        return 0;
    }
    (((ms / FLOOR_MS).log10() * BINS_PER_DECADE).floor() as i64).clamp(0, i64::from(MAX_BIN)) as u16
}

/// A bin's middle (the geometric mean of its edges), the value a percentile that lands in it is reported as.
fn bin_mid(b: u16) -> f64 {
    FLOOR_MS * 10f64.powf((f64::from(b) + 0.5) / BINS_PER_DECADE)
}

/// Counts of durations by [`bin_of`], with their number, sum and largest: what a day keeps of its events of one kind, and what adds up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hist {
    pub counts: BTreeMap<u16, u64>,
    pub n: u64,
    pub sum_ms: f64,
    pub max_ms: f64,
}

impl Hist {
    pub fn add(&mut self, ms: f64) {
        *self.counts.entry(bin_of(ms)).or_insert(0) += 1;
        self.n += 1;
        self.sum_ms += ms;
        self.max_ms = self.max_ms.max(ms);
    }

    /// Merge another histogram in: exact, whatever the order.
    pub fn merge(&mut self, o: &Hist) {
        for (b, c) in &o.counts {
            *self.counts.entry(*b).or_insert(0) += c;
        }
        self.n += o.n;
        self.sum_ms += o.sum_ms;
        self.max_ms = self.max_ms.max(o.max_ms);
    }

    /// The `p`-th percentile (0 to 1), by nearest rank, as the middle of the bin it falls in (never above the largest duration seen).
    /// None when there are no durations. Within one bin of the raw values' percentile.
    pub fn percentile(&self, p: f64) -> Option<f64> {
        if self.n == 0 {
            return None;
        }
        let rank = ((p.clamp(0.0, 1.0) * self.n as f64).ceil() as u64).max(1);
        let mut seen = 0;
        for (b, c) in &self.counts {
            seen += c;
            if seen >= rank {
                return Some(bin_mid(*b).min(self.max_ms));
            }
        }
        Some(self.max_ms)
    }
}

/// JW's size buckets (a stack's or a collection's photo count), as the index into [`BUCKET_NAMES`].
pub fn bucket_of(n: u32) -> usize {
    match n {
        0..=9 => 0,
        10..=19 => 1,
        20..=29 => 2,
        30..=49 => 3,
        50..=79 => 4,
        80..=129 => 5,
        130..=209 => 6,
        _ => 7,
    }
}

pub const BUCKET_NAMES: [&str; 8] = ["<10", "10-19", "20-29", "30-49", "50-79", "80-129", "130-209", "210+"];

/// One rollup row: the histogram of one event kind's durations for a build, a photo count and whether a developer build ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub build: String,
    pub ev: String,
    pub n: u32,
    pub dev: bool,
    pub hist: Hist,
}

/// A day's rollup, as the file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayRollup {
    pub v: u32,
    pub day: String,
    pub rows: Vec<Row>,
}

/// Roll a day's events (parsed, and marked with `dev_build` by `event_read::mark_dev_build`) into rows: only events with a duration (`ms`)
/// count, and the plain `log` lines have none. Rows come out in a fixed order, so the same events always give the same file.
pub fn roll_events(day: &str, events: &[Value]) -> DayRollup {
    let mut map: BTreeMap<(String, String, u32, bool), Hist> = BTreeMap::new();
    for e in events {
        let (Some(ev), Some(ms)) = (e.get("ev").and_then(Value::as_str), e.get("ms").and_then(Value::as_f64)) else { continue };
        if !ms.is_finite() || ms < 0.0 {
            continue;
        }
        let build = e.get("build").and_then(Value::as_str).unwrap_or("?").to_string();
        let n = e.get("n").and_then(Value::as_u64).unwrap_or(0).min(u64::from(N_CAP)) as u32;
        let dev = e.get("dev_build").and_then(Value::as_bool).unwrap_or(false);
        map.entry((build, ev.to_string(), n, dev)).or_default().add(ms);
    }
    DayRollup { v: 1, day: day.to_string(), rows: map.into_iter().map(|((build, ev, n, dev), hist)| Row { build, ev, n, dev, hist }).collect() }
}

/// What a reader asks of the stored rollups: the merged histogram of one event kind, in one size bucket, for the days it is given, split
/// by whether a developer build ran (`dev`: Some(false) for the quiet-machine numbers) or not split (None). Optionally one build.
pub fn merged(days: &[DayRollup], ev: &str, bucket: usize, dev: Option<bool>, build: Option<&str>) -> Hist {
    let mut h = Hist::default();
    for d in days {
        for r in &d.rows {
            if r.ev == ev && bucket_of(r.n) == bucket && dev.is_none_or(|x| x == r.dev) && build.is_none_or(|b| b == r.build) {
                h.merge(&r.hist);
            }
        }
    }
    h
}

// ------------------------------------------------------------------ files

const EVENTS_PREFIX: &str = "events-";
const ROLLUP_PREFIX: &str = "rollup-";

fn events_file(dir: &Path, day: NaiveDate, gz: bool) -> PathBuf {
    dir.join(format!("{EVENTS_PREFIX}{}.jsonl{}", day.format("%Y-%m-%d"), if gz { ".gz" } else { "" }))
}

fn rollup_dir(dir: &Path) -> PathBuf {
    dir.join("rollups")
}

fn rollup_file(dir: &Path, day: NaiveDate) -> PathBuf {
    rollup_dir(dir).join(format!("{ROLLUP_PREFIX}{}.json", day.format("%Y-%m-%d")))
}

/// The day a name stands for, and whether it is the compressed form: `events-2026-10-25.jsonl` or `.jsonl.gz`.
fn event_day_of(name: &str) -> Option<(NaiveDate, bool)> {
    let rest = name.strip_prefix(EVENTS_PREFIX)?;
    let (stamp, gz) = match rest.strip_suffix(".jsonl.gz") {
        Some(s) => (s, true),
        None => (rest.strip_suffix(".jsonl")?, false),
    };
    NaiveDate::parse_from_str(stamp, "%Y-%m-%d").ok().map(|d| (d, gz))
}

fn rollup_day_of(name: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(name.strip_prefix(ROLLUP_PREFIX)?.strip_suffix(".json")?, "%Y-%m-%d").ok()
}

/// Write `bytes` to `path` through a temp file renamed into place, so a reader (or the next run) never sees half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// A day's raw events as text, from whichever form is there (the plain file, else the compressed one).
fn read_day_text(dir: &Path, day: NaiveDate) -> Option<String> {
    if let Ok(t) = std::fs::read_to_string(events_file(dir, day, false)) {
        return Some(t);
    }
    let f = std::fs::File::open(events_file(dir, day, true)).ok()?;
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).ok()?;
    Some(s)
}

/// The stored rollup of a day, if there is a whole one.
pub fn read_rollup(dir: &Path, day: NaiveDate) -> Option<DayRollup> {
    serde_json::from_slice(&std::fs::read(rollup_file(dir, day)).ok()?).ok()
}

/// The stored rollups of the days from `from` to `to` inclusive that have one.
pub fn read_range(dir: &Path, from: NaiveDate, to: NaiveDate) -> Vec<DayRollup> {
    let mut out = Vec::new();
    let mut d = from;
    while d <= to {
        if let Some(r) = read_rollup(dir, d) {
            out.push(r);
        }
        d += chrono::Duration::days(1);
    }
    out
}

/// What one housekeeping pass did, for the log line and the tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub rolled: usize,
    pub compressed: usize,
    pub expired: usize,
}

/// One pass over `dir` (the logs folder) as of `today`: roll every finished day that has no rollup, compress every finished day's plain
/// file, delete raw files past [`RAW_DAYS`] and rollups past [`ROLLUP_DAYS`]. Today's file, and the text logs, are never touched.
/// `runs(from, to)` gives the developer builds in a window of Unix seconds (empty on a machine without the dev store).
pub fn housekeeping(dir: &Path, today: NaiveDate, runs: &dyn Fn(i64, i64) -> Vec<BuildRun>) -> Done {
    let mut done = Done::default();
    let Ok(rd) = std::fs::read_dir(dir) else { return done };
    let mut days: BTreeMap<NaiveDate, (bool, bool)> = BTreeMap::new(); // (plain file there, compressed there)
    for e in rd.flatten() {
        if let Some((d, gz)) = event_day_of(&e.file_name().to_string_lossy()) {
            let slot = days.entry(d).or_default();
            if gz {
                slot.1 = true;
            } else {
                slot.0 = true;
            }
        }
    }
    for (day, (plain, packed)) in days {
        if day >= today {
            continue; // today's file is still being written
        }
        if day <= today - chrono::Duration::days(RAW_DAYS) {
            for gz in [false, true] {
                if std::fs::remove_file(events_file(dir, day, gz)).is_ok() {
                    done.expired += 1;
                }
            }
            continue;
        }
        if read_rollup(dir, day).is_none() {
            if let Some(text) = read_day_text(dir, day) {
                let mut events = crate::event_read::parse_lines(&text);
                let (from, to) = day_window(day);
                crate::event_read::mark_dev_build(&mut events, &runs(from, to), to);
                let roll = roll_events(&day.format("%Y-%m-%d").to_string(), &events);
                if let Ok(json) = serde_json::to_vec(&roll) {
                    if write_atomic(&rollup_file(dir, day), &json).is_ok() {
                        done.rolled += 1;
                    }
                }
            }
        }
        // compress only a day that is rolled up: the raw text is what a failed roll would need again
        if plain && read_rollup(dir, day).is_some() && compress(dir, day, packed).is_ok() {
            done.compressed += 1;
        }
    }
    // rollups past their time
    if let Ok(rd) = std::fs::read_dir(rollup_dir(dir)) {
        for e in rd.flatten() {
            if let Some(d) = rollup_day_of(&e.file_name().to_string_lossy()) {
                if d <= today - chrono::Duration::days(ROLLUP_DAYS) && std::fs::remove_file(e.path()).is_ok() {
                    done.expired += 1;
                }
            }
        }
    }
    done
}

/// The Unix seconds a day's events can fall in, with a day's slack either side for the offset the lines were written with.
fn day_window(day: NaiveDate) -> (i64, i64) {
    let start = day.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp()).unwrap_or(0);
    (start - 86_400, start + 2 * 86_400)
}

/// Gzip the day's plain file next to it, then remove the plain file: the compressed copy is written to a temp name and renamed first, so a
/// crash leaves the plain file (and at worst a stray temp), never a day with neither.
fn compress(dir: &Path, day: NaiveDate, packed_already: bool) -> std::io::Result<()> {
    let plain = events_file(dir, day, false);
    if !packed_already {
        let bytes = std::fs::read(&plain)?;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&bytes)?;
        write_atomic(&events_file(dir, day, true), &enc.finish()?)?;
    }
    std::fs::remove_file(&plain)
}

/// The keeper: a low-priority thread that does one pass shortly after start and one every six hours, so a day that ended while the app was
/// closed is rolled up at the next start, and one that ends while it is open within hours. Never on a path the user waits on.
pub fn spawn_keeper(cat: std::sync::Arc<storylight_catalog::Catalog>) {
    let _ = crate::spawn::spawn_named("storylight-event-keeper", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Lower, move || {
        crate::tasks::wait_after_splash_unless_red(); // was a fixed 90 s (#983 D2c): after the splash, and not while the processor is red
        loop {
            let dir = crate::applog::logs_dir();
            let started = std::time::Instant::now();
            let runs = |from: i64, to: i64| crate::event_read::runs_between(&cat, from, to);
            let done = housekeeping(&dir, chrono::Local::now().date_naive(), &runs);
            if done != Done::default() {
                crate::applog::proc(&format!(
                    "event log housekeeping: {} day(s) rolled up, {} compressed, {} expired, in {} ms",
                    done.rolled,
                    done.compressed,
                    done.expired,
                    started.elapsed().as_millis()
                ));
            }
            std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-rollup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn no_runs(_: i64, _: i64) -> Vec<BuildRun> {
        Vec::new()
    }

    /// An event line of `ev` taking `ms`, on `build`, about `n` photos, at second `s` of the day (UTC).
    fn line(d: &str, s: u32, ev: &str, ms: f64, build: &str, n: u64) -> String {
        format!("{{\"v\":1,\"t\":\"{d}T{:02}:{:02}:{:02}.000Z\",\"mono\":1.0,\"ev\":\"{ev}\",\"ms\":{ms},\"build\":\"{build}\",\"n\":{n}}}", s / 3600, s / 60 % 60, s % 60)
    }

    fn write_day(dir: &Path, d: &str, lines: &[String]) {
        std::fs::write(dir.join(format!("events-{d}.jsonl")), lines.join("\n") + "\n").unwrap();
    }

    /// JW's size buckets at their edges.
    #[test]
    fn the_size_buckets_are_right_at_their_edges() {
        let cases = [(0, 0), (9, 0), (10, 1), (19, 1), (20, 2), (29, 2), (30, 3), (49, 3), (50, 4), (79, 4), (80, 5), (129, 5), (130, 6), (209, 6), (210, 7), (5000, 7)];
        for (n, want) in cases {
            assert_eq!(bucket_of(n), want, "{n} photos -> {}", BUCKET_NAMES[want]);
        }
    }

    /// Merging histograms of two halves is the histogram of the whole, and its percentiles are within one bin of the raw values' (nearest
    /// rank) percentiles.
    #[test]
    fn merged_histograms_give_the_raw_percentiles_within_one_bin() {
        let values: Vec<f64> = (1..=2000u32).map(|i| 0.5 + f64::from(i * i % 977) * 3.1 + f64::from(i % 13) * 40.0).collect();
        let (mut a, mut b, mut whole) = (Hist::default(), Hist::default(), Hist::default());
        for (i, v) in values.iter().enumerate() {
            if i % 2 == 0 { a.add(*v) } else { b.add(*v) }
            whole.add(*v);
        }
        let mut merged = a.clone();
        merged.merge(&b);
        assert_eq!((&merged.counts, merged.n, merged.max_ms), (&whole.counts, whole.n, whole.max_ms), "the merge is exact in the counts");
        assert!((merged.sum_ms - whole.sum_ms).abs() < 1e-6, "(the sum is a float: the order it was added in moves its last digits)");
        let mut sorted = values.clone();
        sorted.sort_by(|x, y| x.partial_cmp(y).unwrap());
        for p in [0.5, 0.9, 0.99] {
            let raw = sorted[((p * sorted.len() as f64).ceil() as usize).max(1) - 1];
            let got = merged.percentile(p).unwrap();
            let (rb, gb) = (i32::from(bin_of(raw)), i32::from(bin_of(got)));
            assert!((rb - gb).abs() <= 1, "p{}: raw {raw} is bin {rb}, the histogram says {got} (bin {gb})", (p * 100.0) as u32);
        }
        assert!(merged.percentile(1.0).unwrap() <= merged.max_ms, "never above the largest seen");
        assert_eq!(Hist::default().percentile(0.5), None);
    }

    /// A day rolls up once: events with a duration count (by build, kind, photo count and dev_build), log lines and cut lines do not; the
    /// file is the same on a second pass; today's file is left alone; the plain file is compressed and still reads back.
    #[test]
    fn a_finished_day_rolls_up_once_compresses_and_reads_back_and_today_is_left_alone() {
        let dir = scratch("day");
        let ev = |s, ms, n| line("2026-11-10", s, "open.stack", ms, "abc", n);
        write_day(&dir, "2026-11-10", &[ev(10, 120.0, 12), ev(11, 150.0, 12), ev(12, 900.0, 300), "{\"v\":1,\"ev\":\"log\",\"msg\":\"x\"}".into(), "{\"v\":1,\"ev\":\"cut".into()]);
        write_day(&dir, "2026-11-13", &[line("2026-11-13", 5, "open.stack", 80.0, "abc", 12)]);
        let first = housekeeping(&dir, day("2026-11-13"), &no_runs);
        assert_eq!(first, Done { rolled: 1, compressed: 1, expired: 0 });
        assert!(!dir.join("events-2026-11-10.jsonl").exists() && dir.join("events-2026-11-10.jsonl.gz").exists(), "compressed, the plain file gone");
        assert!(dir.join("events-2026-11-13.jsonl").exists() && !rollup_file(&dir, day("2026-11-13")).exists(), "today is untouched");
        let bytes = std::fs::read(rollup_file(&dir, day("2026-11-10"))).unwrap();
        let r = read_rollup(&dir, day("2026-11-10")).unwrap();
        let rows: Vec<(u32, u64)> = r.rows.iter().map(|x| (x.n, x.hist.n)).collect();
        assert_eq!(rows, [(12, 2), (210, 1)], "the two small ones together, the 300-photo one capped at 210: {r:?}");
        let second = housekeeping(&dir, day("2026-11-13"), &no_runs);
        assert_eq!(second, Done::default(), "nothing to do the second time");
        assert_eq!(std::fs::read(rollup_file(&dir, day("2026-11-10"))).unwrap(), bytes, "the rollup is the same file");
        // read back from the compressed file, a lost rollup is made again identically
        std::fs::remove_file(rollup_file(&dir, day("2026-11-10"))).unwrap();
        assert_eq!(housekeeping(&dir, day("2026-11-13"), &no_runs), Done { rolled: 1, compressed: 0, expired: 0 });
        assert_eq!(std::fs::read(rollup_file(&dir, day("2026-11-10"))).unwrap(), bytes, "rolled again from the .gz, the same");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crash part-way leaves the day for the next run: a half-written temp is not a rollup, and the plain file is never removed before
    /// its rollup is whole.
    #[test]
    fn a_crash_mid_rollup_leaves_the_day_for_the_next_run() {
        let dir = scratch("crash");
        write_day(&dir, "2026-11-10", &[line("2026-11-10", 5, "decode.preview", 40.0, "abc", 0)]);
        std::fs::create_dir_all(rollup_dir(&dir)).unwrap();
        std::fs::write(rollup_dir(&dir).join("rollup-2026-11-10.json.tmp"), b"{\"v\":1,\"day\":\"2026-1").unwrap();
        assert!(read_rollup(&dir, day("2026-11-10")).is_none(), "a stray half temp is not a rollup");
        std::fs::write(rollup_file(&dir, day("2026-11-10")), b"{\"v\":1,\"da").unwrap(); // even a torn final file reads as none
        assert!(read_rollup(&dir, day("2026-11-10")).is_none());
        assert!(dir.join("events-2026-11-10.jsonl").exists(), "the raw day is still there");
        let done = housekeeping(&dir, day("2026-11-13"), &no_runs);
        assert_eq!(done, Done { rolled: 1, compressed: 1, expired: 0 });
        assert_eq!(read_rollup(&dir, day("2026-11-10")).unwrap().rows.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Raw events live 90 days and rollups two years; the text logs and today's file are not this module's.
    #[test]
    fn raw_events_expire_at_ninety_days_and_rollups_at_two_years() {
        let dir = scratch("expire");
        let today = day("2026-11-13");
        let old_raw = today - chrono::Duration::days(RAW_DAYS);
        let kept_raw = today - chrono::Duration::days(RAW_DAYS - 1);
        for d in [old_raw, kept_raw] {
            let s = d.format("%Y-%m-%d").to_string();
            write_day(&dir, &s, &[line(&s, 5, "x", 1.0, "abc", 0)]);
        }
        std::fs::write(dir.join("storylight-2026-01-01.log"), b"a text log is the other prune's").unwrap();
        for off in [ROLLUP_DAYS, ROLLUP_DAYS - 1] {
            let d = today - chrono::Duration::days(off);
            write_atomic(&rollup_file(&dir, d), b"{\"v\":1,\"day\":\"x\",\"rows\":[]}").unwrap();
        }
        let done = housekeeping(&dir, today, &no_runs);
        assert_eq!(done.expired, 2, "{done:?}");
        assert!(!dir.join(format!("events-{}.jsonl", old_raw.format("%Y-%m-%d"))).exists(), "90 days old: gone");
        assert!(rollup_file(&dir, kept_raw).exists() || dir.join(format!("events-{}.jsonl.gz", kept_raw.format("%Y-%m-%d"))).exists(), "89 days old: kept");
        assert!(!rollup_file(&dir, today - chrono::Duration::days(ROLLUP_DAYS)).exists(), "a rollup of 730 days: gone");
        assert!(rollup_file(&dir, today - chrono::Duration::days(ROLLUP_DAYS - 1)).exists(), "729 days: kept");
        assert!(dir.join("storylight-2026-01-01.log").exists(), "the text log is not this module's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With the lease store's runs, events inside a run are rows of dev_build true, the rest false; a reader asks for either or both and
    /// for one size bucket.
    #[test]
    fn rows_are_split_by_dev_build_and_read_by_size_bucket() {
        let dir = scratch("dev");
        // 00:00:10 is inside a run, 00:00:50 is not (the run covers seconds 0-30 of the day)
        let start = day("2026-11-10").and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
        let runs = move |_: i64, _: i64| vec![BuildRun { who: "Dev-1".into(), command: "build test".into(), start, end: Some(start + 30) }];
        write_day(&dir, "2026-11-10", &[line("2026-11-10", 10, "open.stack", 300.0, "abc", 12), line("2026-11-10", 50, "open.stack", 100.0, "abc", 12), line("2026-11-10", 55, "open.stack", 90.0, "abc", 100)]);
        housekeeping(&dir, day("2026-11-13"), &runs);
        let days = read_range(&dir, day("2026-11-09"), day("2026-11-12"));
        assert_eq!(days.len(), 1);
        let quiet_small = merged(&days, "open.stack", bucket_of(12), Some(false), None);
        let busy_small = merged(&days, "open.stack", bucket_of(12), Some(true), None);
        let both_small = merged(&days, "open.stack", bucket_of(12), None, None);
        let quiet_mid = merged(&days, "open.stack", bucket_of(100), Some(false), Some("abc"));
        assert_eq!((quiet_small.n, busy_small.n, both_small.n, quiet_mid.n), (1, 1, 2, 1));
        assert_eq!(merged(&days, "open.stack", bucket_of(100), None, Some("zzz")).n, 0, "another build has none");
        assert_eq!(merged(&days, "decode.preview", 0, None, None).n, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

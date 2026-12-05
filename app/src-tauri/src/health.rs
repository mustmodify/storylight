//! The health monitor service.
//!
//! Samples `crates/metrics` on a cadence and publishes whole-machine health
//! **transitions** on the message bus, so "is the machine busy right now?" is
//! part of "what's happening in the system" — visible in the Ctrl+Shift+M panel
//! and the log — the same way scans and actions are.
//!
//! This is a **service, not a task** (design §2): long-lived, no completion, it
//! *schedules/informs* work rather than being work. It does not hold work back
//! itself: it samples, publishes transitions and keeps [`latest`] for the readers
//! that do. Those are `tasks.rs` (`throttle_for_job` / `throttle_for_item`: a chore
//! waits at red and trickles at orange, an action is never held) and the work queue
//! (`work::on_health`, called once per sample below: at red the queue limits itself
//! to its `Open` lane). The AIMD controller of design §7 is not built.
//!
//! Publishing policy: sample every ~1.5 s (driver/`sysinfo` reads have real
//! cost, so not faster — principle 2), but publish only when the whole-machine
//! **band** changes (green/yellow/orange/red), plus one sample at startup. A
//! message per tick would flood the bus and the log; a message per *transition*
//! is the milestone-shaped signal that belongs here. The throttle reads [`latest`]
//! on every dispatch — it does not need a message per sample.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use storylight_metrics::{Band, Health, Monitor};
use tauri::Emitter;

/// How often to refresh the OS handles. 1.5 s sits inside the design's 1–2 s
/// cadence; CPU usage is a delta since the previous refresh.
const SAMPLE_EVERY: Duration = Duration::from_millis(1500);

/// The most recent health sample, for a cheap synchronous read. The throttle reads
/// this per dispatch; the monitor thread is the only writer.
static LATEST: OnceLock<Mutex<Option<Health>>> = OnceLock::new();

fn latest_cell() -> &'static Mutex<Option<Health>> {
    LATEST.get_or_init(|| Mutex::new(None))
}

/// The most recent whole-machine health sample, or `None` before the first one.
/// Cheap and non-blocking — never triggers a fresh sample (design §7).
///
/// The seam the throttle reads on every dispatch (`tasks::throttle_for_job`), and the
/// wanted list reads for the processor score (how many decoders run) and the
/// available memory (the decode store's budget) whenever it is recomputed.
pub fn latest() -> Option<Health> {
    latest_cell().lock().ok().and_then(|g| g.clone())
}

// ---- the screen froze (#960) ---------------------------------------------------------------------------------------------------------------
// A stall of the page's thread over FREEZE_MIN_MS is reported by the page when it ends (`ui.freeze`: how long, and when it ended: the page's own
// long-task entry, so a window that is merely hidden and slowed does not count). The last one is kept for FREEZE_KEEP_MS and rides the health tick,
// so the header pill's hover text and the Tasks panel show it (the page cannot show a stall while it lasts: nothing paints). While one is still going
// the bridge's heartbeat says so, and the health sample in the event log carries `page_stalled_s`.

/// The shortest stall that counts as a freeze (the same 2 s the bridge holds its messages at).
pub const FREEZE_MIN_MS: u64 = 2000;
/// How long the last freeze is kept for the UI.
pub const FREEZE_KEEP_MS: u64 = 10 * 60 * 1000;

/// One freeze: how long the screen did not answer, and when it did again (unix ms), and whether a native dialog (alert, confirm, prompt) was open on
/// the page meanwhile (#1013): a dialog stops the page's thread by itself, so such a freeze is the user's own, not the page's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freeze {
    pub ms: u64,
    pub ended_unix_ms: u64,
    pub dialog: bool,
}

static LAST_FREEZE: Mutex<Option<Freeze>> = Mutex::new(None);

/// Keep a freeze the page reported, if it is long enough to count; a shorter one is ignored. Returns whether it was kept.
pub fn note_freeze(ms: u64, ended_unix_ms: u64, dialog: bool) -> bool {
    if ms < FREEZE_MIN_MS {
        return false;
    }
    if let Ok(mut g) = LAST_FREEZE.lock() {
        *g = Some(Freeze { ms, ended_unix_ms, dialog });
    }
    true
}

/// The last freeze if it ended within [`FREEZE_KEEP_MS`] of `now_unix_ms`, else None. Pure.
pub fn fresh_freeze(last: Option<Freeze>, now_unix_ms: u64) -> Option<Freeze> {
    last.filter(|f| now_unix_ms.saturating_sub(f.ended_unix_ms) <= FREEZE_KEEP_MS)
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The last freeze still worth showing, as the tick's field: `{ms, endedMs}` or null.
fn freeze_field() -> serde_json::Value {
    let last = LAST_FREEZE.lock().ok().and_then(|g| *g);
    match fresh_freeze(last, unix_ms()) {
        Some(f) => freeze_json(f),
        None => serde_json::Value::Null,
    }
}

/// A freeze as the tick carries it: `{ms, endedMs, dialog}`. Pure.
fn freeze_json(f: Freeze) -> serde_json::Value {
    serde_json::json!({ "ms": f.ms, "endedMs": f.ended_unix_ms, "dialog": f.dialog })
}

/// What the page's `ui.freeze` says: how long, when it ended (unix ms; `now` when it does not say) and whether a dialog was open (false from a page
/// that does not say). Pure.
fn freeze_report(payload: &serde_json::Value, now_unix_ms: u64) -> (u64, u64, bool) {
    let ms = payload.get("ms").and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let ended = payload.get("ended_ms").and_then(|v| v.as_f64()).map(|v| v as u64).unwrap_or(now_unix_ms);
    let dialog = payload.get("dialog").and_then(|v| v.as_bool()).unwrap_or(false);
    (ms, ended, dialog)
}

/// How long the page has been silent, in whole seconds, while that is over [`FREEZE_MIN_MS`]: a stall going on now. Pure.
pub fn stalled_secs(silent_ms: Option<u64>) -> Option<u64> {
    silent_ms.filter(|s| *s > FREEZE_MIN_MS).map(|s| s / 1000)
}

/// Listen for the page's `ui.freeze`. Call once from `init`.
fn listen_for_freezes() {
    std::mem::forget(storylight_bus::bus().subscribe(storylight_bus::Filter::exact("ui.freeze"), |m| {
        let (ms, ended, dialog) = freeze_report(&m.payload, unix_ms());
        if note_freeze(ms, ended, dialog) {
            let why = if dialog { " while a dialog was open" } else { "" };
            crate::applog::warn("ui", &format!("the screen froze for {:.1} s{why} (ended {} ms ago)", ms as f64 / 1000.0, unix_ms().saturating_sub(ended)));
        }
    }));
}

/// Start the monitor service on its own thread. `working_path` is the disk to
/// score for storage (pass the catalog / cache root); `app` is for the live UI
/// tick. Call once, from `setup`.
pub fn init(app: tauri::AppHandle, working_path: std::path::PathBuf) {
    listen_for_freezes();
    crate::sched_wait::install_catalog_write_wait_line(); // #1005
    crate::tasks::adopt_throttle_gauges();
    crate::spawn::spawn_named("storylight-health", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || run(app, working_path))
        .expect("spawn storylight-health monitor");
}

/// How many samples in a row a new value must hold before what is SHOWN changes (#962): about 4.5 s at one sample every 1.5 s. The band was
/// changing about every third sample (4,351 changes in 12,780 samples on 2026-11-15), so the header chip flipped colour. The raw value still goes to the event log (health.sample) and to the throttle, which must not wait.
const SHOW_AFTER: u32 = 3;

/// A value that changes only after the new one has held for [`SHOW_AFTER`] samples in a row. The first sample is shown at once.
struct Debounce<T: Copy + PartialEq> {
    shown: Option<T>,
    pending: Option<(T, u32)>,
}

impl<T: Copy + PartialEq> Debounce<T> {
    fn new() -> Self {
        Debounce { shown: None, pending: None }
    }
    /// Feed one raw sample; returns the value to show and whether that is a change from what was shown before.
    fn feed(&mut self, raw: T) -> (T, bool) {
        let Some(shown) = self.shown else {
            self.shown = Some(raw);
            return (raw, true);
        };
        if raw == shown {
            self.pending = None;
            return (shown, false);
        }
        let run = match self.pending {
            Some((p, n)) if p == raw => n + 1,
            _ => 1,
        };
        if run >= SHOW_AFTER {
            self.shown = Some(raw);
            self.pending = None;
            (raw, true)
        } else {
            self.pending = Some((raw, run));
            (shown, false)
        }
    }
}

/// The longest the event log goes without a health sample while nothing changes (#818, #821): the machine's state is always known to
/// within this, and a quiet machine costs one line in this many seconds, not one every sample.
const HEALTH_HEARTBEAT: Duration = Duration::from_secs(10);

/// A value a sample carries without it counting as a change: two samples differing only in it are equal.
#[derive(Clone, Copy, Debug, Default)]
struct NotKeyed(i32);
impl PartialEq for NotKeyed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What the event log keeps of one health sample: each subsystem's score (0-4, the processor's a ramp of its busy share) to a tenth,
/// the free memory to a tenth of a GB. `None` for a subsystem the monitor could not read.
#[derive(Clone, Copy, PartialEq, Debug)]
struct SampleKey {
    cpu: Option<i32>,
    mem: Option<i32>,
    disk: Option<i32>,
    gpu: Option<i32>,
    mem_free_dgb: i64,
    /// The load readings (#975) to coarse steps, so they are written when they change meaningfully, not every sample: busy in tens of
    /// percent, the queue in halves of a request.
    disk_busy: Option<i32>,
    disk_queue: Option<i32>,
    gpu_busy: Option<i32>,
    /// A stall of the page going on now, whole seconds (#960); None when the page answers.
    page_stalled_s: Option<i32>,
    /// This program's own share of the machine's processor (#985), in tens of percent, so the log can tell Storylight's load from the other
    /// programs'. Written with every line but NOT part of the key: it swings with every decode, and a line for each swing would be log volume.
    own_cpu: NotKeyed,
    /// The other programs' share of the processor (#1008), the machine's busy percent less ours, in tens of percent; not part of the key, like `own_cpu`.
    others_cpu: NotKeyed,
    /// The assistant's calls outstanding now (#985, §11.2 place 4), at most 99: the shadow step's input for the place of work an assistant waits on.
    mcp_calls: i32,
}

fn sample_key(h: &Health, load: storylight_metrics::load::LoadReading, page_silent_ms: Option<u64>, own_cpu_share: f32) -> SampleKey {
    let tenth = |m: &storylight_metrics::Metric| m.score.points().map(|p| (p * 10.0).round() as i32);
    SampleKey { cpu: tenth(&h.processor), mem: tenth(&h.memory), disk: tenth(&h.disk_free), gpu: tenth(&h.vram_pressure), mem_free_dgb: (h.available_memory as f64 / 1e8).round() as i64,
        disk_busy: load.disk_busy.map(|v| (v / 10.0).round() as i32), disk_queue: load.disk_queue.map(|v| (v * 2.0).round() as i32), gpu_busy: load.gpu_busy.map(|v| (v / 10.0).round() as i32),
        page_stalled_s: stalled_secs(page_silent_ms).map(|v| v as i32), own_cpu: NotKeyed((own_cpu_share / 10.0).round() as i32), others_cpu: NotKeyed((h.cpu.others_shown() / 10.0).round() as i32), mcp_calls: 0 }
}

/// Whether to write this sample: the first, any that differs from the last written at the tenth, and one after the heartbeat of quiet.
fn should_log(last: Option<(SampleKey, Instant)>, now: SampleKey, at: Instant) -> bool {
    match last {
        None => true,
        Some((k, t)) => k != now || at.saturating_duration_since(t) >= HEALTH_HEARTBEAT,
    }
}

/// The sample as the event log's fields (#818): scores are 0-4 (higher is healthier), `disk` is the working drive's.
fn sample_event(k: SampleKey, band: Band) -> serde_json::Value {
    let score = |v: Option<i32>| v.map(|t| serde_json::json!(f64::from(t) / 10.0)).unwrap_or(serde_json::Value::Null);
    serde_json::json!({ "cpu": score(k.cpu), "mem": score(k.mem), "disk_free": score(k.disk), "vram_pressure": score(k.gpu), "mem_free_gb": k.mem_free_dgb as f64 / 10.0, "band": band,
        // the load readings (#975): percent to the nearest ten, the queue to the nearest half request; null when not readable
        "disk_busy": k.disk_busy.map(|v| v * 10), "disk_queue": k.disk_queue.map(|v| f64::from(v) / 2.0), "gpu_busy": k.gpu_busy.map(|v| v * 10),
        // a stall of the page going on now, in seconds (#960); null when the page answers. Not part of the band: a stalled page is no reason to pause chores.
        "page_stalled_s": k.page_stalled_s,
        // this program's own share of the machine's processor, percent to the nearest ten (#985)
        "own_cpu": k.own_cpu.0 * 10,
        // other programs' share of the processor, percent to the nearest ten (#1008)
        "others_cpu": k.others_cpu.0 * 10,
        // the assistant's calls outstanding now, none counted past 30 s (#985)
        "mcp_calls": k.mcp_calls })
}

/// Whether the background holds read the processor load less Storylight's own share (#1008, JW 291a). On unless STORYLIGHT_HOLDS_OTHERS_ONLY
/// is 0/off/false: off is the whole machine, as before.
fn holds_read_others() -> bool {
    holds_read_others_from(std::env::var("STORYLIGHT_HOLDS_OTHERS_ONLY").ok().as_deref())
}

fn holds_read_others_from(v: Option<&str>) -> bool {
    !matches!(v.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off" | "false" | "no"))
}

/// The band the holds read for the processor and the band of the whole machine, when they differ: the line to log (#1008), else `None`.
fn holds_band_note(h: &Health) -> Option<String> {
    let (holds, machine) = (h.holds_processor_score().band(), h.processor.score.band());
    (holds != machine).then(|| format!("health: the holds read the processor as {holds:?}, the machine as {machine:?} (Storylight's exe {:.0}%, its page {:.0}%, other programs {:.0}%)", h.cpu.own, h.cpu.own_page, h.cpu.others_shown()))
}

fn run(app: tauri::AppHandle, working_path: std::path::PathBuf) {
    let mut mon = Monitor::new(working_path);
    // Prime: the first CPU reading needs a baseline to delta against, so the
    // sample right after construction reads ~0% busy. Take it, wait, discard.
    let _ = mon.sample();
    std::thread::sleep(SAMPLE_EVERY);

    let mut last_band: Option<Band> = None;
    let mut shown_band = Debounce::<Band>::new();
    let mut last_bus = storylight_bus::BusStats::default();
    let mut last_red_notice: Option<crate::tasks::RedNotice> = None;
    let mut last_logged: Option<(SampleKey, Instant)> = None;
    let mut others = crate::splash::BusyWindow::new();
    let mut last_holds_note: Option<String> = None; // #1008: the last disagreement line's bands, so only a change is logged
    loop {
        // The bus's own health rides the same tick: a drop or a slow delivery
        // since the last look is logged and announced once, not every tick.
        let bus_now = storylight_bus::bus().stats();
        if bus_now.dropped > last_bus.dropped
            || bus_now.slow_callbacks > last_bus.slow_callbacks
            || bus_now.slow_requests > last_bus.slow_requests
        {
            let (topic, ms) = bus_now.last_slow.clone().unwrap_or_default();
            // WHO was slow, not only on which topic (#761 A3): the latest, and the worst few by their count
            let by = bus_now.last_slow_subscriber.as_deref().map(|n| format!(" in {n}")).unwrap_or_default();
            let top: Vec<String> = bus_now.slow_subscribers.iter().take(3).map(|(n, c, w)| format!("{n} x{c} worst {w} ms")).collect();
            let who = if top.is_empty() { String::new() } else { format!("; by subscriber: {}", top.join(", ")) };
            crate::applog::warn(
                "bus",
                &format!(
                    "dropped {} (+{}), slow subscribers {} (+{}), slow requests {} (+{}); last slow: {topic} {ms} ms{by}{who}",
                    bus_now.dropped,
                    bus_now.dropped - last_bus.dropped,
                    bus_now.slow_callbacks,
                    bus_now.slow_callbacks - last_bus.slow_callbacks,
                    bus_now.slow_requests,
                    bus_now.slow_requests - last_bus.slow_requests,
                ),
            );
            crate::bus_bridge::publish("bus/warning", serde_json::to_value(&bus_now).unwrap_or_default());
            last_bus = bus_now;
        }

        // How long the lines were since the last tick (peaks), for the Efficiency tab's "Waiting in line" panel (#765).
        let mut lines = storylight_bus::bus().queue_depths(true);
        let (waiting, peak) = storylight_catalog::timing::writer_line(true);
        lines.push(storylight_bus::QueueDepth { name: "catalog writer".into(), depth: waiting, peak });
        crate::timing::queues(storylight_bus::timing::now(), lines);

        let mut health = mon.sample();
        health.cpu.holds_read_others = holds_read_others(); // #1008: the holds read the machine less our own share (the pill keeps the whole machine)
        let load = mon.read_load(); // #975: this thread only; a counter that fails reads None
        crate::sched_wait::flush_if_due(); // #976: the waits' roll-up, at most once a second
        crate::frame_spans::flush_if_due(); // #920: the Develop frames' roll-up, likewise
        // OTHER programs' load (the machine's busy share less ours): the splash says so when it is over 70% for 3 s (#966)
        let (busy_share, own_share) = mon.cpu_shares();
        let others_share = (busy_share - own_share).max(0.0);
        if crate::splash::set_others_busy(others.push(Instant::now(), others_share)) && crate::splash::is_up() {
            crate::applog::sys(&format!("splash: other programs are using {others_share:.0}% of the machine (this program {own_share:.0}%): {}", if crate::splash::progress_now().others_busy { "busy" } else { "no longer busy" }));
        }
        let raw_band = health.low_score().band();
        // what the header chip and the bus are told changes only after three samples in a row (#962); the raw band stays in the log
        // below and goes to the throttle at once (a chore must not run on after the machine has really gone red)
        let (band, _) = shown_band.feed(raw_band);
        if raw_band == Band::Red && band != Band::Red {
            crate::applog::sys("health: a red sample (shown band stays until it holds for three)");
        }
        // the event log (#818): what loaded the machine, line by line with what the user waited on (#821)
        let mut key = sample_key(&health, load, crate::bus_bridge::page_silent_ms(), own_share);
        key.mcp_calls = crate::mcp_calls::outstanding().min(99) as i32;
        if should_log(last_logged, key, Instant::now()) {
            crate::applog::event(&crate::applog::Event::new("health.sample").extra(sample_event(key, raw_band)));
            last_logged = Some((key, Instant::now()));
        }
        if let Ok(mut cell) = latest_cell().lock() {
            *cell = Some(health.clone());
        }
        // #1008: one line each time the two bands start or stop disagreeing, so the log shows how often our own load alone would have held the work
        let note = holds_band_note(&health).map(|n| n.split(" (").next().unwrap_or("").to_string());
        if note != last_holds_note {
            match holds_band_note(&health) {
                Some(line) => crate::applog::sys(&line),
                None => crate::applog::sys("health: the holds and the machine read the processor alike again"),
            }
            last_holds_note = note;
        }
        // The work queue holds its chores back at red (work.rs): tell it, once per sample.
        crate::tasks::observe_health(&health);
        if health.vram_pressure.score.band() == Band::Red {
            crate::export::drop_engines_for_pressure(); // a parked graphics engine gives way (#996)
        }
        crate::tasks::note_decode_band(crate::tasks::band_in(&health, crate::tasks::Resource::IndexCpu));
        crate::work::on_health(crate::tasks::band_in(&health, crate::tasks::Resource::IndexCpu), crate::tasks::disk_full());

        // Is background work on hold, and why? (tasks::throttle_for_job never runs a chore
        // at red — JW 2026-08-23 — so the UI says why it isn't happening: a
        // nearly-full disk at once, other pressure after 15 minutes.) Logged on
        // each change only.
        let red_notice = crate::tasks::red_notice(&health);
        if red_notice != last_red_notice {
            match red_notice {
                Some(crate::tasks::RedNotice::DiskFull) => crate::applog::warn(
                    "throttle",
                    "the disk is nearly full and disk work is waiting; background work is on hold",
                ),
                Some(crate::tasks::RedNotice::Busy) => crate::applog::warn(
                    "throttle",
                    "a waiting chore's resource has been red for 15+ min; background work is on hold",
                ),
                None => crate::applog::sys("throttle: on-hold notice cleared"),
            }
            last_red_notice = red_notice;
        }

        // The live UI readout (the header health pill) wants the *number* every
        // sample, so it rides its own direct Tauri event — like the scan
        // progress bar, and deliberately NOT the bus, which stays milestone-only
        // (a per-tick health message would flood the panel and the log).
        // `redNotice` shows the on-hold banner; `redReason` ("disk" / "busy")
        // picks its text.
        let _ = app.emit(
            "health://tick",
            serde_json::json!({
                "score": health.low_score().points(),
                "band": band,
                "health": serde_json::to_value(&health).unwrap_or(serde_json::Value::Null),
                "redNotice": red_notice.is_some(),
                "redReason": red_notice.map(|r| r.as_str()),
                // The one plain line for anything that waits on the machine (#535), or null when it is healthy.
                "waitLine": health.wait_line(),
                // the last time the screen froze over 2 s, kept 10 minutes (#960): {ms, endedMs} or null
                "lastFreeze": freeze_field(),
            }),
        );

        // The bus, by contrast, gets a message only on the first sample and on
        // each band transition — the "the machine's state changed" signal.
        if last_band != Some(band) {
            crate::bus_bridge::publish(
                "health/sample",
                serde_json::json!({
                    "band": band,
                    "score": health.low_score().points(),
                    "from": last_band,
                    "health": serde_json::to_value(&health).unwrap_or(serde_json::Value::Null),
                }),
            );
            // one line each time the SHOWN band changes (#962), so the chip changes per hour can be counted from the log
            if let Some(from) = last_band {
                crate::applog::sys(&format!("health: shown band {from:?} -> {band:?}"));
            }
            last_band = Some(band);
        }
        std::thread::sleep(SAMPLE_EVERY);
    }
}

#[cfg(test)]
mod event_log_tests {
    use super::*;
    use storylight_metrics::{Metric, Score};

    #[test]
    fn the_holds_switch_is_on_unless_turned_off() {
        assert!(holds_read_others_from(None));
        assert!(holds_read_others_from(Some("1")));
        for off in ["0", "off", "false", " OFF "] {
            assert!(!holds_read_others_from(Some(off)), "{off}");
        }
    }

    #[test]
    fn a_line_is_written_only_when_the_holds_and_the_machine_read_different_bands() {
        let mut h = health(0.0, 3.0, 4 << 30); // the machine is red
        h.cpu = storylight_metrics::CpuShares { busy: 90.0, own: 40.0, own_page: 0.0, holds_read_others: true };
        let line = holds_band_note(&h).expect("they disagree");
        assert!(line.contains("exe 40%") && line.contains("page 0%") && line.contains("other programs 50%") && line.contains("Red"), "{line}");
        h.cpu.holds_read_others = false;
        assert_eq!(holds_band_note(&h), None, "switch off: the same reading");
        h.cpu = storylight_metrics::CpuShares { busy: 90.0, own: 0.0, own_page: 0.0, holds_read_others: true };
        assert_eq!(holds_band_note(&h), None, "none of it ours: the same reading");
    }

    #[test]
    fn the_sample_event_carries_other_programs_share() {
        let mut h = health(0.0, 3.0, 4 << 30);
        h.cpu = storylight_metrics::CpuShares { busy: 87.0, own: 38.0, own_page: 0.0, holds_read_others: true };
        let ev = sample_event(sample_key(&h, storylight_metrics::load::LoadReading::default(), None, 38.0), h.low_score().band());
        assert_eq!(ev["others_cpu"], 50, "87 less 38 is 49%, to the nearest ten");
        assert_eq!(ev["own_cpu"], 40);
    }

    fn sample_key_idle(h: &Health) -> SampleKey {
        sample_key(h, storylight_metrics::load::LoadReading::default(), None, 0.0)
    }

    /// #985: the sample carries this program's own share of the processor, to the nearest ten percent, and does not by itself write a line.
    #[test]
    fn the_sample_carries_this_programs_own_processor_share() {
        let h = health(3.0, 4.0, 8_000_000_000);
        let load = storylight_metrics::load::LoadReading::default();
        let mine = sample_key(&h, load, None, 37.0);
        assert_eq!(sample_event(mine, h.low_score().band())["own_cpu"], 40, "37% to the nearest ten");
        assert_eq!(sample_event(sample_key(&h, load, None, 0.0), h.low_score().band())["own_cpu"], 0);
        let t0 = Instant::now();
        assert!(!should_log(Some((mine, t0)), sample_key(&h, load, None, 38.5), t0 + Duration::from_secs(2)), "within the same ten: not written");
        assert!(!should_log(Some((mine, t0)), sample_key(&h, load, None, 95.0), t0 + Duration::from_secs(2)), "our own share alone never writes a line (log volume): it rides on the lines written anyway");
        assert_eq!(sample_event(sample_key(&h, load, None, 95.0), h.low_score().band())["own_cpu"], 100);
    }

    /// #985: the sample carries the assistant's outstanding calls, and one more or fewer is worth a line.
    #[test]
    fn the_sample_carries_the_assistants_outstanding_calls() {
        let h = health(3.0, 4.0, 8_000_000_000);
        let none = sample_key_idle(&h);
        assert_eq!(sample_event(none, h.low_score().band())["mcp_calls"], 0);
        let two = SampleKey { mcp_calls: 2, ..none };
        assert_eq!(sample_event(two, h.low_score().band())["mcp_calls"], 2);
        let t0 = Instant::now();
        assert!(should_log(Some((none, t0)), two, t0 + Duration::from_secs(2)), "a call began");
        assert!(!should_log(Some((two, t0)), two, t0 + Duration::from_secs(2)), "no change: no line");
    }

    fn health(cpu: f32, mem: f32, free_bytes: u64) -> Health {
        let m = |kind, p: f32| Metric { kind, score: Score::from_points(p), detail: String::new() };
        Health { processor: m("processor", cpu), memory: m("memory", mem), disk_free: m("disk_free", 4.0), vram_pressure: m("vram_pressure", 4.0), available_memory: free_bytes, cpu: Default::default() }
    }

    /// #818/#821: a sample is written when it is the first, when any reading moved by a tenth, and after the heartbeat of quiet; not
    /// otherwise, so a quiet machine is a line every ten seconds.
    #[test]
    fn a_sample_is_written_when_it_changes_and_on_the_heartbeat_not_otherwise() {
        let t0 = Instant::now();
        let a = sample_key_idle(&health(3.00, 4.0, 8_000_000_000));
        assert!(should_log(None, a, t0), "the first is written");
        assert!(!should_log(Some((a, t0)), sample_key_idle(&health(3.02, 4.0, 8_010_000_000)), t0 + Duration::from_secs(2)), "within a tenth: not written");
        assert!(should_log(Some((a, t0)), sample_key_idle(&health(2.80, 4.0, 8_000_000_000)), t0 + Duration::from_secs(2)), "the processor moved two tenths");
        assert!(should_log(Some((a, t0)), sample_key_idle(&health(3.0, 4.0, 7_000_000_000)), t0 + Duration::from_secs(2)), "free memory moved by a GB");
        assert!(should_log(Some((a, t0)), a, t0 + HEALTH_HEARTBEAT), "ten quiet seconds: the heartbeat");
        assert!(!should_log(Some((a, t0)), a, t0 + HEALTH_HEARTBEAT - Duration::from_millis(1)));
    }

    /// #962: the shown band changes only after the new band has held for three samples in a row.
    #[test]
    fn an_alternating_stream_shows_nothing_new_and_three_in_a_row_show_one_change() {
        let mut d = Debounce::new();
        assert_eq!(d.feed(Band::Green), (Band::Green, true), "the first sample is shown at once");
        let mut changes = 0;
        for i in 0..40 {
            let (shown, changed) = d.feed(if i % 2 == 0 { Band::Orange } else { Band::Green });
            assert_eq!(shown, Band::Green, "an alternating stream never changes what is shown");
            changes += changed as u32;
        }
        assert_eq!(changes, 0, "and publishes nothing");
        assert_eq!(d.feed(Band::Orange), (Band::Green, false));
        assert_eq!(d.feed(Band::Orange), (Band::Green, false));
        assert_eq!(d.feed(Band::Orange), (Band::Orange, true), "the third orange in a row is the one change");
        assert_eq!(d.feed(Band::Orange), (Band::Orange, false), "and then it is quiet");
    }

    /// #962: going toward red takes three samples too; a single red sample (and a red that is interrupted) shows nothing.
    #[test]
    fn a_single_red_sample_does_not_turn_the_shown_band_red() {
        let mut d = Debounce::new();
        d.feed(Band::Green);
        assert_eq!(d.feed(Band::Red), (Band::Green, false));
        assert_eq!(d.feed(Band::Green), (Band::Green, false), "the run is broken: it starts again");
        assert_eq!(d.feed(Band::Red), (Band::Green, false));
        assert_eq!(d.feed(Band::Red), (Band::Green, false));
        assert_eq!(d.feed(Band::Red), (Band::Red, true));
    }

    /// The event's fields: the four scores (0-4), the free memory in GB and the band; a subsystem that could not be read is null.
    #[test]
    fn the_sample_event_has_the_four_scores_the_free_memory_and_the_band() {
        let mut h = health(1.5, 3.2, 6_400_000_000);
        h.vram_pressure.score = Score::Unknown;
        let v = sample_event(sample_key_idle(&h), h.low_score().band());
        assert_eq!((v["cpu"].as_f64(), v["mem"].as_f64(), v["disk_free"].as_f64(), v["mem_free_gb"].as_f64()), (Some(1.5), Some(3.2), Some(4.0), Some(6.4)), "{v}");
        assert!(v["vram_pressure"].is_null(), "{v}");
        assert!(v.get("band").is_some());
    }

    /// #975: the load readings ride the sample event under `disk_busy`, `disk_queue` and `gpu_busy`; a reading that is None is null; and a
    /// disk that turns busy is written at once, while jitter inside a step is not.
    #[test]
    fn the_sample_event_carries_the_load_readings_and_a_busy_disk_is_written_at_once() {
        use storylight_metrics::load::LoadReading;
        let h = health(3.0, 4.0, 8_000_000_000);
        let idle = sample_key(&h, LoadReading { disk_busy: Some(2.0), disk_queue: Some(0.1), gpu_busy: Some(3.0) }, None, 0.0);
        let v = sample_event(idle, h.low_score().band());
        assert_eq!((v["disk_busy"].as_i64(), v["gpu_busy"].as_i64()), (Some(0), Some(0)), "{v}");
        assert!(sample_event(sample_key_idle(&h), h.low_score().band())["disk_busy"].is_null(), "unreadable is null");
        let t0 = Instant::now();
        let jitter = sample_key(&h, LoadReading { disk_busy: Some(4.0), disk_queue: Some(0.2), gpu_busy: Some(2.0) }, None, 0.0);
        assert!(!should_log(Some((idle, t0)), jitter, t0 + Duration::from_secs(2)), "a few percent is not written");
        let busy = sample_key(&h, LoadReading { disk_busy: Some(95.0), disk_queue: Some(3.0), gpu_busy: Some(3.0) }, None, 0.0);
        assert!(should_log(Some((idle, t0)), busy, t0 + Duration::from_secs(2)), "a busy disk is");
        assert_eq!(sample_event(busy, h.low_score().band())["disk_queue"].as_f64(), Some(3.0));
    }

    /// #960: a freeze under 2 s is not one; a longer one is kept, and is shown for ten minutes after it ended, then not.
    #[test]
    fn a_freeze_is_kept_for_ten_minutes_and_a_short_stall_is_not_one() {
        assert!(!note_freeze(1_999, 5, false), "under 2 s is not a freeze");
        let f = Freeze { ms: 3_200, ended_unix_ms: 1_000_000, dialog: false };
        assert_eq!(fresh_freeze(Some(f), 1_000_000 + FREEZE_KEEP_MS), Some(f), "still shown at ten minutes");
        assert_eq!(fresh_freeze(Some(f), 1_000_000 + FREEZE_KEEP_MS + 1), None, "gone after");
        assert_eq!(fresh_freeze(None, 5), None);
    }

    /// #1013: a freeze says whether a dialog was open on the page; a page that does not say is "no dialog". The tick carries it.
    #[test]
    fn a_freeze_while_a_dialog_was_open_says_so() {
        let during = serde_json::json!({ "ms": 4700.0, "ended_ms": 1_500_000.0, "dialog": true });
        assert_eq!(freeze_report(&during, 9), (4700, 1_500_000, true), "the Name the new collection prompt: the page was stopped by its own dialog");
        let plain = serde_json::json!({ "ms": 2500.0, "ended_ms": 7.0 });
        assert_eq!(freeze_report(&plain, 9), (2500, 7, false), "an older page does not say");
        assert_eq!(freeze_report(&serde_json::json!({}), 9), (0, 9, false));
        let tick = freeze_json(Freeze { ms: 4700, ended_unix_ms: 1_500_000, dialog: true });
        assert_eq!((tick["ms"].as_u64(), tick["endedMs"].as_u64(), tick["dialog"].as_bool()), (Some(4700), Some(1_500_000), Some(true)));
        assert_eq!(freeze_json(Freeze { ms: 2000, ended_unix_ms: 1, dialog: false })["dialog"].as_bool(), Some(false));
    }

    /// #960: a stall going on now is a whole number of seconds once it is over 2 s, and clears when the page answers.
    #[test]
    fn a_stall_going_on_shows_in_seconds_and_clears_when_the_page_answers() {
        assert_eq!(stalled_secs(None), None, "no heartbeat yet");
        assert_eq!(stalled_secs(Some(1_000)), None);
        assert_eq!(stalled_secs(Some(2_000)), None, "exactly 2 s is not over it");
        assert_eq!(stalled_secs(Some(3_400)), Some(3));
        assert_eq!(stalled_secs(Some(60_000)), Some(60));
        let h = health(3.0, 4.0, 8_000_000_000);
        let idle = sample_key(&h, storylight_metrics::load::LoadReading::default(), Some(500), 0.0);
        let stalled = sample_key(&h, storylight_metrics::load::LoadReading::default(), Some(3_400), 0.0);
        assert!(sample_event(idle, h.low_score().band())["page_stalled_s"].is_null());
        assert_eq!(sample_event(stalled, h.low_score().band())["page_stalled_s"].as_i64(), Some(3));
        let t0 = Instant::now();
        assert!(should_log(Some((idle, t0)), stalled, t0 + Duration::from_secs(2)), "a stall is written as it starts");
        assert!(should_log(Some((stalled, t0)), idle, t0 + Duration::from_secs(2)), "and when it ends");
    }
}

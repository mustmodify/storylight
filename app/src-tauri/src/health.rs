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

/// Start the monitor service on its own thread. `working_path` is the disk to
/// score for storage (pass the catalog / cache root); `app` is for the live UI
/// tick. Call once, from `setup`.
pub fn init(app: tauri::AppHandle, working_path: std::path::PathBuf) {
    crate::tasks::adopt_throttle_gauges();
    std::thread::Builder::new()
        .name("storylight-health".into())
        .spawn(move || run(app, working_path))
        .expect("spawn storylight-health monitor");
}

/// Below this score (of the processor, memory or GPU) the aurora stands still: the splash's gate (#136), the aurora's `HEALTH_FLOOR` in ui/aurora.js.
const AURORA_FLOOR: f32 = 1.5;

/// How many samples in a row a new value must hold before what is SHOWN changes (#962): about 4.5 s at one sample every 1.5 s. The band was
/// changing about every third sample (4,351 changes in 12,780 samples on 2026-11-15), so the header chip flipped colour and the aurora flickered
/// between still and moving. The raw value still goes to the event log (health.sample) and to the throttle, which must not wait.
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
}

fn sample_key(h: &Health, load: storylight_metrics::load::LoadReading) -> SampleKey {
    let tenth = |m: &storylight_metrics::Metric| m.score.points().map(|p| (p * 10.0).round() as i32);
    SampleKey { cpu: tenth(&h.processor), mem: tenth(&h.memory), disk: tenth(&h.disk_free), gpu: tenth(&h.vram_pressure), mem_free_dgb: (h.available_memory as f64 / 1e8).round() as i64,
        disk_busy: load.disk_busy.map(|v| (v / 10.0).round() as i32), disk_queue: load.disk_queue.map(|v| (v * 2.0).round() as i32), gpu_busy: load.gpu_busy.map(|v| (v / 10.0).round() as i32) }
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
        "disk_busy": k.disk_busy.map(|v| v * 10), "disk_queue": k.disk_queue.map(|v| f64::from(v) / 2.0), "gpu_busy": k.gpu_busy.map(|v| v * 10) })
}

fn run(app: tauri::AppHandle, working_path: std::path::PathBuf) {
    let mut mon = Monitor::new(working_path);
    // Prime: the first CPU reading needs a baseline to delta against, so the
    // sample right after construction reads ~0% busy. Take it, wait, discard.
    let _ = mon.sample();
    std::thread::sleep(SAMPLE_EVERY);

    let mut last_band: Option<Band> = None;
    let mut shown_band = Debounce::<Band>::new();
    let mut shown_strained = Debounce::<bool>::new();
    let mut last_bus = storylight_bus::BusStats::default();
    let mut last_red_notice: Option<crate::tasks::RedNotice> = None;
    let mut last_logged: Option<(SampleKey, Instant)> = None;
    let mut others = crate::splash::BusyWindow::new();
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

        let health = mon.sample();
        let load = mon.read_load(); // #975: this thread only; a counter that fails reads None
        crate::sched_wait::flush_if_due(); // #976: the waits' roll-up, at most once a second
        // OTHER programs' load (the machine's busy share less ours): the splash says so when it is over 70% for 3 s (#966)
        let (busy_share, own_share) = mon.cpu_shares();
        let others_share = (busy_share - own_share).max(0.0);
        if crate::splash::set_others_busy(others.push(Instant::now(), others_share)) && crate::splash::is_up() {
            crate::applog::sys(&format!("splash: other programs are using {others_share:.0}% of the machine (this program {own_share:.0}%): {}", if crate::splash::progress_now().others_busy { "busy" } else { "no longer busy" }));
        }
        let raw_band = health.low_score().band();
        // what the header chip, the bus and the aurora are told changes only after three samples in a row (#962); the raw band stays in the log
        // below and goes to the throttle at once (a chore must not run on after the machine has really gone red)
        let (band, _) = shown_band.feed(raw_band);
        if raw_band == Band::Red && band != Band::Red {
            crate::applog::sys("health: a red sample (shown band stays until it holds for three)");
        }
        // the aurora stands still when the processor, memory or GPU is below its floor (the splash's #136 gate), judged here so it follows the same rule
        let raw_strained = [&health.processor, &health.memory, &health.vram_pressure].iter().filter_map(|m| m.score.points()).fold(f32::INFINITY, f32::min) < AURORA_FLOOR;
        let (strained, _) = shown_strained.feed(raw_strained);
        // the event log (#818): what loaded the machine, line by line with what the user waited on (#821)
        let key = sample_key(&health, load);
        if should_log(last_logged, key, Instant::now()) {
            crate::applog::event(&crate::applog::Event::new("health.sample").extra(sample_event(key, raw_band)));
            last_logged = Some((key, Instant::now()));
        }
        if let Ok(mut cell) = latest_cell().lock() {
            *cell = Some(health.clone());
        }
        // The work queue holds its chores back at red (work.rs): tell it, once per sample.
        crate::tasks::observe_health(&health);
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
                // the aurora's still/moving state, held three samples like the band (#962)
                "strained": strained,
                "health": serde_json::to_value(&health).unwrap_or(serde_json::Value::Null),
                "redNotice": red_notice.is_some(),
                "redReason": red_notice.map(|r| r.as_str()),
                // The one plain line for anything that waits on the machine (#535), or null when it is healthy.
                "waitLine": health.wait_line(),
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

    fn sample_key_idle(h: &Health) -> SampleKey {
        sample_key(h, storylight_metrics::load::LoadReading::default())
    }

    fn health(cpu: f32, mem: f32, free_bytes: u64) -> Health {
        let m = |kind, p: f32| Metric { kind, score: Score::from_points(p), detail: String::new() };
        Health { processor: m("processor", cpu), memory: m("memory", mem), disk_free: m("disk_free", 4.0), vram_pressure: m("vram_pressure", 4.0), available_memory: free_bytes }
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
        let idle = sample_key(&h, LoadReading { disk_busy: Some(2.0), disk_queue: Some(0.1), gpu_busy: Some(3.0) });
        let v = sample_event(idle, h.low_score().band());
        assert_eq!((v["disk_busy"].as_i64(), v["gpu_busy"].as_i64()), (Some(0), Some(0)), "{v}");
        assert!(sample_event(sample_key_idle(&h), h.low_score().band())["disk_busy"].is_null(), "unreadable is null");
        let t0 = Instant::now();
        let jitter = sample_key(&h, LoadReading { disk_busy: Some(4.0), disk_queue: Some(0.2), gpu_busy: Some(2.0) });
        assert!(!should_log(Some((idle, t0)), jitter, t0 + Duration::from_secs(2)), "a few percent is not written");
        let busy = sample_key(&h, LoadReading { disk_busy: Some(95.0), disk_queue: Some(3.0), gpu_busy: Some(3.0) });
        assert!(should_log(Some((idle, t0)), busy, t0 + Duration::from_secs(2)), "a busy disk is");
        assert_eq!(sample_event(busy, h.low_score().band())["disk_queue"].as_f64(), Some(3.0));
    }
}

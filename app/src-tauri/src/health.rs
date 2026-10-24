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
use std::time::Duration;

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

fn run(app: tauri::AppHandle, working_path: std::path::PathBuf) {
    let mut mon = Monitor::new(working_path);
    // Prime: the first CPU reading needs a baseline to delta against, so the
    // sample right after construction reads ~0% busy. Take it, wait, discard.
    let _ = mon.sample();
    std::thread::sleep(SAMPLE_EVERY);

    let mut last_band: Option<Band> = None;
    let mut last_bus = storylight_bus::BusStats::default();
    let mut last_red_notice: Option<crate::tasks::RedNotice> = None;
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
        let band = health.low_score().band();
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
            last_band = Some(band);
        }
        std::thread::sleep(SAMPLE_EVERY);
    }
}

//! The backend's half of the dev-mode freeze diagnostics (#1099; the page's half is `ui/diag.js`). With developer mode off nothing here samples,
//! spawns or writes. What it adds to the event log:
//! - `diag.cpu.top`: the busiest other programs, when their load is at the red level (at most once a minute);
//! - `diag.page.silent`: one line when the page has not said it is alive for 5 s, for the case where it cannot write a mark itself;
//! - `diag.window.lag`: how long the window's own thread took to run a posted no-op (with a silent page, and with a mark).
//!
//! Nothing waits on the window's thread: the no-op is posted, and a thread of its own waits for the answer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::Manager as _;

const TOP_EVERY: Duration = Duration::from_secs(60);
const TOP_OVER: Duration = Duration::from_millis(500);
const SILENT_MS: u64 = 5000;
const WINDOW_WAIT: Duration = Duration::from_secs(2);

static DEV: AtomicBool = AtomicBool::new(false);
static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

/// Developer mode, as the settings say: called at startup and on every save (`timing::configure`).
pub fn set_dev(on: bool) {
    DEV.store(on, Ordering::Relaxed);
}

/// What the health loop remembers between samples.
#[derive(Default)]
pub struct Watch {
    last_top: Option<Instant>,
    said_silent: bool,
}

/// What one sample calls for.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub top: bool,
    /// The page's silence in ms, when it is to be written now (once per silence).
    pub silent: Option<u64>,
}

impl Watch {
    /// Pure: what to do at this sample.
    pub fn step(&mut self, dev: bool, others_red: bool, silent_ms: Option<u64>, now: Instant) -> Step {
        if !dev {
            *self = Watch::default();
            return Step::default();
        }
        let top = others_red && self.last_top.is_none_or(|t| now.duration_since(t) >= TOP_EVERY);
        if top {
            self.last_top = Some(now);
        }
        let stuck = silent_ms.filter(|ms| *ms >= SILENT_MS);
        let silent = if self.said_silent { None } else { stuck };
        self.said_silent = stuck.is_some();
        Step { top, silent }
    }
}

fn write(ev: &str, extra: serde_json::Value) {
    crate::applog::event(&crate::applog::Event::new(ev).extra(extra));
}

fn off_thread(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = crate::spawn::spawn_named(name, crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, f);
}

/// The page's screen and mode as it last reported them: two plain words. The rest of the report names collections, stacks and files, and stays out.
fn screen_words(report: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(report).unwrap_or_default();
    let word = |k: &str| v[k].as_str().filter(|s| !s.is_empty() && s.len() <= 24 && s.chars().all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')).map(str::to_string);
    json!({ "screen": word("screen"), "mode": word("mode") })
}

/// Called by the health loop once a sample. `others` is other programs' share of the processor, percent.
pub fn tick(app: &tauri::AppHandle, watch: &mut Watch, others: f32, silent_ms: Option<u64>) {
    let _ = APP.get_or_init(|| app.clone());
    let red = storylight_metrics::processor_band(others) == storylight_metrics::Band::Red;
    let step = watch.step(DEV.load(Ordering::Relaxed), red, silent_ms, Instant::now());
    if step.top {
        off_thread("storylight-diag-top", move || {
            let top: Vec<_> = storylight_metrics::top::busiest_other_programs(3, TOP_OVER).into_iter().map(|(name, percent)| json!({ "name": name, "percent": percent })).collect();
            write("diag.cpu.top", json!({ "others_percent": others.round() as i64, "top": top }));
        });
    }
    if let Some(ms) = step.silent {
        let report = app.try_state::<crate::UiScreen>().and_then(|s| s.0.lock().ok().and_then(|r| r.clone())).unwrap_or_default();
        let mut extra = screen_words(&report);
        extra["silent_ms"] = json!(ms);
        extra["others_percent"] = json!(others.round() as i64);
        write("diag.page.silent", extra);
        probe_window();
    }
}

/// Post a no-op to the window's thread and write how long it took to run, or that it did not within 2 s.
pub fn probe_window() {
    if !DEV.load(Ordering::Relaxed) {
        return;
    }
    let Some(app) = APP.get().cloned() else { return };
    off_thread("storylight-diag-window", move || {
        let (tx, rx) = std::sync::mpsc::channel();
        let posted = Instant::now();
        let asked = app.run_on_main_thread(move || {
            let _ = tx.send(posted.elapsed());
        });
        let answer = asked.ok().and_then(|()| rx.recv_timeout(WINDOW_WAIT).ok());
        write("diag.window.lag", match answer {
            Some(lag) => json!({ "answered": true, "lag_ms": lag.as_millis() as u64 }),
            None => json!({ "answered": false, "waited_ms": WINDOW_WAIT.as_millis() as u64 }),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off, nothing is asked for. On: the programs at most once a minute while red, and a silence once, until the page has spoken again.
    #[test]
    fn a_sample_asks_for_the_programs_once_a_minute_and_a_silence_once() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Watch::default();
        assert_eq!(w.step(false, true, Some(60_000), at(0)), Step::default(), "developer mode off");
        assert_eq!(w.step(true, false, Some(4_999), at(1)), Step::default(), "not red, not silent long enough");
        assert_eq!(w.step(true, true, None, at(2)), Step { top: true, silent: None });
        assert_eq!(w.step(true, true, None, at(61)), Step::default(), "59 s later");
        assert_eq!(w.step(true, true, None, at(62)), Step { top: true, silent: None });
        assert_eq!(w.step(true, false, Some(5_000), at(63)), Step { top: false, silent: Some(5_000) });
        assert_eq!(w.step(true, false, Some(7_000), at(65)), Step::default(), "the same silence");
        assert_eq!(w.step(true, false, Some(100), at(66)), Step::default(), "it spoke");
        assert_eq!(w.step(true, false, Some(6_000), at(72)), Step { top: false, silent: Some(6_000) }, "a new silence");
    }

    /// Only the screen and the mode are taken from the page's report, and only as plain words.
    #[test]
    fn the_screen_report_gives_two_plain_words_and_no_names() {
        let got = screen_words(r#"{"screen":"develop","mode":"Secret Shoot","detail":"Secret","place":{"photo":"E:/Secret/a.cr3"}}"#);
        assert_eq!(got, json!({ "screen": "develop", "mode": null }));
        assert!(!got.to_string().contains("Secret"));
        assert_eq!(screen_words(""), json!({ "screen": null, "mode": null }));
    }
}

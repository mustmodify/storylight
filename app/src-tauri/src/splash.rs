//! The splash's hold on the launch (JW 2026-11-21): "I want an image to appear immediately and for the animation to start
//! immediately and for it to work well. If we have to slow down loading so that the animation isn't jerky, do that."
//!
//! And (JW 2026-11-21): "the entire point of the splash screen is to do any work needed to load so that the app will be ready
//! to go when the splash screen is over." So the load work runs during the splash, below normal priority so the animation is
//! drawn first: Home's data and thumbnails, and the GPU viewport's device, swapchain and passes (4.6 s at the 12-11 08:58
//! launch). The splash stays up until that is done ([`loaded`]; ui/loading.js polls `splash_progress`), 14 s at most. The
//! histogram's pipeline (8 s of shader compiling, on its own thread from inside the viewport's making) is not waited for, and
//! runs at normal priority (a new thread does not take the lowered one): Develop shows no histogram until it lands. Lowering
//! it too is a follow-up in the pipeline crate (its tests need the GPU).
//!
//! What is not load work waits until the splash has gone: every chore (the launch sweeps, the camera-info pass that read the
//! spinning M: drive, stats, embeddings, the resumed queue: everything that goes through tasks.rs throttle_for_job as a
//! Class::Chore, and the work queue's chore lanes). Not held, being small or needed at once: lensfun's warm-up, the traces
//! prune, the photo-delete purger's first pass, the rollup keeper and the health sampler. The page says when the splash has
//! gone (`splash_done`). If it never
//! does (a page that failed to load), the hold lifts by itself after [`MAX_HOLD`], so nothing waits for ever behind a
//! splash that isn't there.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// The longest the splash holds the launch's other work back. The splash itself shows for at least 5 s and at most 14 s
/// (ui/loading.js MIN_MS, MAX_MS), so this is its maximum plus room for the page to load.
pub const MAX_HOLD: Duration = Duration::from_secs(20);

/// A hold: up until released, and every waiter wakes when it is.
pub struct Hold {
    up: Mutex<bool>,
    changed: Condvar,
    /// Set once released, so every check after that (each item of every pass, for the life of the app) is one load, no lock.
    gone: AtomicBool,
}

impl Hold {
    pub const fn new(up: bool) -> Self {
        Hold { up: Mutex::new(up), changed: Condvar::new(), gone: AtomicBool::new(!up) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.up.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_up(&self) -> bool {
        !self.gone.load(Ordering::Acquire) && *self.lock()
    }

    /// Release it. Returns whether this call did (only the first does).
    pub fn release(&self) -> bool {
        {
            let mut up = self.lock();
            if !*up {
                return false;
            }
            *up = false;
            self.gone.store(true, Ordering::Release);
        }
        self.changed.notify_all();
        true
    }

    /// Block until released, at most `limit`; at once if it already is.
    pub fn wait_at_most(&self, limit: Duration) {
        if self.gone.load(Ordering::Acquire) {
            return;
        }
        let deadline = Instant::now() + limit;
        let mut up = self.lock();
        while *up {
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            up = self.changed.wait_timeout(up, deadline - now).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }
}

/// The app's one splash hold. Up at launch; a test build has no splash, so it starts released there and no test waits on it.
static SPLASH: Hold = Hold::new(!cfg!(test));

/// Whether the splash is still holding the launch's other work.
pub fn is_up() -> bool {
    SPLASH.is_up()
}

/// The splash has gone (or the hold timed out): release everything waiting on it.
pub fn done(why: &str) {
    if SPLASH.release() {
        crate::applog::sys(&format!("splash: the launch's held work goes on ({why})"));
    }
}

/// Block until the splash has gone, at most the whole hold. Call it only on a thread that may sleep (a chore's worker,
/// the render thread), never on the window's thread or the async runtime.
pub fn wait() {
    SPLASH.wait_at_most(MAX_HOLD);
}

/// Start the safety net: the hold lifts after [`MAX_HOLD`] whatever the page does. Called once, at launch.
pub fn start() {
    let _ = crate::spawn::spawn_named("splash-hold", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, || {
        std::thread::sleep(MAX_HOLD);
        done("no word from the page in 20 s");
    });
}

/// The page's splash has finished and gone (ui/loading.js): the held work may start.
#[tauri::command]
pub async fn splash_done() {
    done("the splash has gone");
}

/// How long the window may stay hidden waiting for the splash's first paint before it is shown anyway.
pub const SHOW_BY: Duration = Duration::from_millis(2500);

/// The window opens hidden (tauri.conf.json `visible: false`) so the first thing on screen is the splash's picture, never a black
/// window (JW 2026-11-21, after a launch that showed 2.2 s of black). The page shows it once the still is in place (`splash_shown`);
/// this shows it at SHOW_BY if that never comes. Showing a shown window does nothing.
pub fn show_by_deadline(app: tauri::AppHandle) {
    let _ = crate::spawn::spawn_named("splash-show", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
        std::thread::sleep(SHOW_BY);
        if let Some(w) = tauri::Manager::get_webview_window(&app, "main") {
            if !w.is_visible().unwrap_or(true) {
                crate::applog::sys("splash: no word from the page in 2.5 s; the window is shown anyway");
                let _ = w.show();
            }
        }
    });
}

/// The load work the splash waits for (the GPU viewport) is done, or failed: the page may finish once Home has drawn too.
static LOADED: AtomicBool = AtomicBool::new(false);

/// This thread below normal priority while the splash is up, so the splash's animation is drawn first; back to normal when
/// dropped, a panic included (the render thread and the decode pool's threads outlive the work).
pub struct LowWhileSplash(bool);

impl LowWhileSplash {
    pub fn new() -> Self {
        let up = is_up();
        if up {
            storylight_pipeline::lower_current_thread_priority();
        }
        LowWhileSplash(up)
    }
}

impl Drop for LowWhileSplash {
    fn drop(&mut self) {
        if self.0 {
            storylight_pipeline::restore_current_thread_priority();
        }
    }
}

/// The GPU viewport's making, as the splash's load work: its end is said once whatever happens (made, failed, or a panic,
/// which the render thread's keeper survives), so the splash never waits out its limit for a viewport that isn't coming.
pub struct LoadWork(bool);

impl LoadWork {
    pub fn new() -> Self {
        step_start("develop");
        LoadWork(false)
    }
    pub fn done(mut self, ok: bool) {
        self.0 = true;
        step_end("develop", ok);
        loaded(if ok { "the GPU viewport is ready" } else { "the GPU viewport failed" });
    }
}

impl Drop for LoadWork {
    fn drop(&mut self) {
        if !self.0 {
            step_end("develop", false);
            loaded("the GPU viewport's making panicked");
        }
    }
}

pub fn loaded(what: &str) {
    if !LOADED.swap(true, Ordering::AcqRel) {
        crate::applog::sys(&format!("splash: the load work is done ({what})"));
    }
}

// ---- the progress the splash shows (#967, #966; docs/design/startup-notices.md) ----------------------------------------------

/// Where one load step is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Running,
    Done,
    Failed,
}

struct StepRec {
    id: &'static str,
    state: StepState,
    started: Instant,
    ended: Option<Instant>,
}

/// The backend's load steps, in the order they began: a short list, set by the startup worker and the viewport's making.
static STEPS: Mutex<Vec<StepRec>> = Mutex::new(Vec::new());

/// A step began (the catalog opening, the GPU viewport's making). A step already listed is left as it is.
pub fn step_start(id: &'static str) {
    let mut s = STEPS.lock().unwrap_or_else(|e| e.into_inner());
    if !s.iter().any(|r| r.id == id) {
        s.push(StepRec { id, state: StepState::Running, started: Instant::now(), ended: None });
    }
}

/// A step ended, well or not. Its time stops here.
pub fn step_end(id: &'static str, ok: bool) {
    let mut s = STEPS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    match s.iter_mut().find(|r| r.id == id) {
        Some(r) => {
            if r.ended.is_none() {
                r.state = if ok { StepState::Done } else { StepState::Failed };
                r.ended = Some(now);
            }
        }
        None => s.push(StepRec { id, state: if ok { StepState::Done } else { StepState::Failed }, started: now, ended: Some(now) }),
    }
}

/// Every step still running failed (the startup worker returned an error or panicked): each keeps the time it had. Steps that never began stay unlisted.
pub fn fail_running() {
    fail_in(&mut STEPS.lock().unwrap_or_else(|e| e.into_inner()));
}

fn fail_in(s: &mut [StepRec]) {
    let now = Instant::now();
    for r in s.iter_mut().filter(|r| r.ended.is_none()) {
        r.state = StepState::Failed;
        r.ended = Some(now);
    }
}

/// A notice for the splash's card, by id (the page has the words, ui/loading.js SL_NOTICE_WORDS) and any argument (a drive letter).
#[derive(Clone, Debug, Serialize)]
pub struct NoticeOut {
    pub id: &'static str,
    pub arg: Option<String>,
}

static NOTICES: Mutex<Vec<NoticeOut>> = Mutex::new(Vec::new());

/// Say something about this launch that is less than ideal (the catalog set aside and rebuilding, a drive not connected). Said once per id.
pub fn notice(id: &'static str, arg: Option<String>) {
    let mut n = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    if !n.iter().any(|x| x.id == id) {
        n.push(NoticeOut { id, arg });
    }
}

/// Whether OTHER programs are using the machine (see [`BusyWindow`]); set by the health sampler.
static OTHERS_BUSY: AtomicBool = AtomicBool::new(false);

/// Set it; returns whether it changed.
pub fn set_others_busy(busy: bool) -> bool {
    OTHERS_BUSY.swap(busy, Ordering::AcqRel) != busy
}

/// Busy means busy with OTHER programs (JW 2026-11-21): their share of the machine's CPU (the whole machine's, less this program's own),
/// averaged over the last 3 s, over 70%. Our own launch work does not count: it already runs below normal priority with the chores held.
/// Fewer than two samples in the window is a spike, not a busy machine.
pub struct BusyWindow {
    samples: VecDeque<(Instant, f32)>,
}

impl BusyWindow {
    pub const WINDOW: Duration = Duration::from_secs(3);
    pub const OVER: f32 = 70.0;

    pub fn new() -> Self {
        BusyWindow { samples: VecDeque::new() }
    }

    /// Add the sample taken at `at` (other programs' share, in percent); whether the machine is busy now.
    pub fn push(&mut self, at: Instant, others_pct: f32) -> bool {
        self.samples.push_back((at, others_pct));
        while let Some(&(t, _)) = self.samples.front() {
            if at.saturating_duration_since(t) >= Self::WINDOW {
                self.samples.pop_front();
            } else {
                break;
            }
        }
        if self.samples.len() < 2 {
            return false;
        }
        self.samples.iter().map(|&(_, p)| p).sum::<f32>() / self.samples.len() as f32 > Self::OVER
    }
}

#[derive(Serialize, Debug)]
pub struct StepOut {
    pub id: &'static str,
    pub state: StepState,
    pub ms: u64,
}

/// What the splash polls: the backend's steps with their times, whether the load work is done, the notices, whether others are busy.
#[derive(Serialize, Debug)]
pub struct Progress {
    pub steps: Vec<StepOut>,
    pub loaded: bool,
    pub notices: Vec<NoticeOut>,
    pub others_busy: bool,
}

pub fn progress_now() -> Progress {
    let now = Instant::now();
    let steps = STEPS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|r| StepOut { id: r.id, state: r.state, ms: r.ended.unwrap_or(now).saturating_duration_since(r.started).as_millis() as u64 })
        .collect();
    Progress {
        steps,
        loaded: LOADED.load(Ordering::Acquire),
        notices: NOTICES.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        others_busy: OTHERS_BUSY.load(Ordering::Acquire),
    }
}

/// One poll for everything the splash shows about the launch (ui/loading.js asks every 250 ms from the start): async, takes no managed
/// state and no catalog, so the page's startup gate lets it through at once. `loaded` is what `splash_loaded` was: the load work is done.
#[tauri::command]
pub async fn splash_progress() -> Progress {
    progress_now()
}

/// The page has the splash's still in place (the inline script in #sl-loading): show the window.
#[tauri::command]
pub async fn splash_shown(window: tauri::WebviewWindow) {
    crate::applog::sys("splash: the still is in place; the window is shown");
    let _ = window.show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_lasts_while_up_and_ends_at_the_release() {
        static H: Hold = Hold::new(true);
        let t = Instant::now();
        H.wait_at_most(Duration::from_millis(120));
        assert!(t.elapsed() >= Duration::from_millis(110), "a wait while it is up lasts its limit");

        let waiter = std::thread::spawn(|| {
            let t = Instant::now();
            H.wait_at_most(Duration::from_secs(10));
            t.elapsed()
        });
        std::thread::sleep(Duration::from_millis(80));
        assert!(H.release(), "the first release releases");
        assert!(!H.release(), "a second does nothing");
        let waited = waiter.join().unwrap();
        assert!(waited < Duration::from_secs(2), "the release wakes a waiter at once ({waited:?})");

        let t = Instant::now();
        H.wait_at_most(Duration::from_secs(10));
        assert!(t.elapsed() < Duration::from_millis(50), "after the release a wait returns at once");
        assert!(!H.is_up());
    }


    #[test]
    fn other_programs_over_70_percent_for_3_seconds_make_the_machine_busy_and_a_spike_does_not() {
        let t0 = Instant::now();
        let mut w = BusyWindow::new();
        assert!(!w.push(t0, 95.0), "one sample is a spike, not a busy machine");
        assert!(w.push(t0 + Duration::from_millis(1500), 90.0), "two samples averaging over 70% across the window: busy");
        assert!(!w.push(t0 + Duration::from_millis(3000), 10.0), "it eases back as quiet samples average in (the sample 3 s old has left the window)");
        let mut q = BusyWindow::new();
        q.push(t0, 60.0);
        assert!(!q.push(t0 + Duration::from_millis(1500), 69.0), "under 70% is not busy");
        let mut x = BusyWindow::new();
        x.push(t0, 70.0);
        assert!(!x.push(t0 + Duration::from_millis(1500), 70.0), "exactly 70% is not over it");
        // samples older than 3 s are forgotten: a busy minute ago does not count now
        let mut old = BusyWindow::new();
        old.push(t0, 100.0);
        old.push(t0 + Duration::from_millis(1500), 100.0);
        assert!(!old.push(t0 + Duration::from_secs(60), 10.0), "a busy minute ago is not busy now");
    }

    #[test]
    fn a_step_is_running_with_its_time_so_far_then_done_with_its_time() {
        step_start("test-step-a");
        std::thread::sleep(Duration::from_millis(30));
        let p = progress_now();
        let s = p.steps.iter().find(|s| s.id == "test-step-a").expect("a started step is listed");
        assert_eq!(s.state, StepState::Running);
        assert!(s.ms >= 25, "a running step's time is the time so far ({} ms)", s.ms);
        std::thread::sleep(Duration::from_millis(30));
        step_end("test-step-a", true);
        let a = progress_now().steps.iter().find(|s| s.id == "test-step-a").unwrap().ms;
        std::thread::sleep(Duration::from_millis(40));
        let steps = progress_now().steps;
        let b = steps.iter().find(|s| s.id == "test-step-a").unwrap();
        assert_eq!(b.state, StepState::Done);
        assert_eq!(b.ms, a, "a finished step's time stops");
        step_start("test-step-b");
        step_end("test-step-b", false);
        assert_eq!(progress_now().steps.iter().find(|s| s.id == "test-step-b").unwrap().state, StepState::Failed);
        step_start("test-step-a");
        assert_eq!(progress_now().steps.iter().filter(|s| s.id == "test-step-a").count(), 1, "a step is listed once, whatever calls it");
    }

    #[test]
    fn a_failure_ends_the_running_step_as_failed_with_its_time_and_leaves_the_rest() {
        // on a list of its own: the global one is shared with the other tests
        let t0 = Instant::now();
        let mut s = vec![
            StepRec { id: "a", state: StepState::Done, started: t0, ended: Some(t0) },
            StepRec { id: "b", state: StepState::Running, started: t0 - Duration::from_millis(20), ended: None },
        ];
        fail_in(&mut s);
        assert_eq!(s[0].state, StepState::Done, "a step that ended well stays done");
        assert_eq!(s[1].state, StepState::Failed, "the running one failed");
        let ms = s[1].ended.unwrap().saturating_duration_since(s[1].started).as_millis();
        assert!(ms >= 20, "...with the time it had ({ms} ms)");
        assert_eq!(s.len(), 2, "a step that never began is not listed");
    }

    #[test]
    fn the_progress_carries_the_loaded_flag_the_notices_and_whether_others_are_busy() {
        notice("test-notice", Some("M".into()));
        notice("test-notice", Some("M".into()));
        set_others_busy(true);
        let p = progress_now();
        assert_eq!(p.notices.iter().filter(|n| n.id == "test-notice").count(), 1, "a notice is listed once");
        assert_eq!(p.notices.iter().find(|n| n.id == "test-notice").unwrap().arg.as_deref(), Some("M"), "with its argument (the drive letter)");
        assert!(p.others_busy);
        set_others_busy(false);
        assert!(!progress_now().others_busy);
        let json = serde_json::to_value(progress_now()).unwrap();
        for k in ["steps", "loaded", "notices", "others_busy"] {
            assert!(json.get(k).is_some(), "the poll's reply has `{k}` ({json})");
        }
    }

    #[test]
    fn a_test_build_has_no_splash_to_wait_on() {
        assert!(!is_up(), "no test waits up to 20 s on a splash that is not there");
    }

    /// What waits on the splash, pinned so it can't drift back to competing with it (JW 2026-11-21).
    #[test]
    fn the_gpu_viewport_loads_during_the_splash_and_every_chore_waits_for_it() {
        let src = |f: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(f)).unwrap();
        let render = src("render.rs");
        let (_, viewport) = render.split_once("pub fn spawn_viewport(").expect("spawn_viewport");
        let (before_new, after_new) = viewport.split_once("Viewport::new(hwnd").expect("the viewport is made in spawn_viewport");
        assert!(!before_new.contains("crate::splash::wait()"), "the GPU viewport is load work: it runs during the splash, not after it");
        assert!(before_new.contains("LowWhileSplash::new()") && before_new.contains("LoadWork::new()"), "...below normal priority while the splash is up, its end said even on a panic");
        let (to_ready, _) = after_new.split_once("made?").expect("the viewport's result");
        assert!(to_ready.contains(".done(made.is_ok())"), "...and says it is done, whether it worked or not, so the splash can finish");
        let tasks = src("tasks.rs");
        let (_, job) = tasks.split_once("fn throttle_for_job(").expect("throttle_for_job");
        let (head, _) = job.split_once("throttle_with(").unwrap();
        assert!(head.contains("Class::Chore") && head.contains("crate::splash::wait()"), "every throttled chore waits for the splash");
        let work = src("work.rs");
        assert!(work.contains("set_limit(\"splash\", Lane::Open)"), "the work queue holds its chore lanes while the splash is up");
        let exif = src("exif_queue.rs");
        let (_, seed) = exif.split_once("pub fn seed_from_catalog(").unwrap();
        let (seed_head, _) = seed.split_once("collections_lacking_camera_info").unwrap();
        assert!(seed_head.contains("crate::tasks::wait_after_splash_unless_red()"), "the camera-info pass's launch seed waits for the splash (and rests while red)");
        let main = src("main.rs");
        assert!(main.contains("splash::splash_done,") && main.contains("splash::splash_progress,") && !main.contains("splash::splash_loaded,"), "the page polls the launch's progress (one command, replacing splash_loaded) and says the splash has gone");
        assert!(main.contains("splash::step_start(\"catalog\")") && main.contains("splash::step_end(\"catalog\""), "the startup worker reports the catalog open as a step");
        // #1029: three steps, each its own work, in order, each started once and ended once; the catalog's ends at the open, not at the end of the worker
        let at = |s: &str| main.find(s).unwrap_or_else(|| panic!("main.rs has {s}"));
        let order = [
            at("splash::step_start(\"catalog\")"),
            at("CATALOG.set(catalog.clone())"),
            at("splash::step_end(\"catalog\", true)"),
            at("splash::step_start(\"services\")"),
            at("splash::step_end(\"services\", true)"),
            at("splash::step_start(\"window\")"),
            at("app.get_webview_window(\"main\").expect(\"main window\")"),
            at("app.manage(decodes::init(decode_job))"),
            at("splash::step_end(\"window\", true)"),
            at("splash::fail_running()"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "the catalog step ends right after the open, then the services, then the window, then the failure sweep: {order:?}");
        for id in ["catalog", "services", "window"] {
            assert_eq!(main.matches(&format!("splash::step_start(\"{id}\")")).count(), 1, "{id} starts once");
            assert_eq!(main.matches(&format!("splash::step_end(\"{id}\"")).count(), 1, "{id} ends once on the way through; fail_running ends a running one on every failure path");
        }
        assert!(main.contains("splash::notice(\"catalog-rebuilt\""), "a catalog set aside at this open is a notice for the splash");
        let health = src("health.rs");
        assert!(health.contains("splash::set_others_busy(") && health.contains("cpu_shares()"), "the health sampler says whether OTHER programs are using the machine (its own share taken off)");
        let (_, setup) = main.split_once(".setup(|app| {").unwrap();
        assert!(setup.trim_start().starts_with("// The splash holds") && setup.contains("splash::start();"), "the safety net starts first in setup");
        assert!(main.contains("splash::splash_shown,") && setup.contains("splash::show_by_deadline("), "the page shows the window, with a deadline behind it");
        let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap();
        assert!(conf.contains("\"visible\": false"), "the window opens hidden, so no black window shows before the splash");
    }
}

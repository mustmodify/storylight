//! The splash's hold on the launch (JW 2026-11-21): "I want an image to appear immediately and for the animation to start
//! immediately and for it to work well. If we have to slow down loading so that the animation isn't jerky, do that."
//!
//! And (JW 2026-11-21): "the entire point of the splash screen is to do any work needed to load so that the app will be ready
//! to go when the splash screen is over." So the load work runs during the splash, below normal priority so the animation is
//! drawn first: Home's data and thumbnails, and the GPU viewport's device, swapchain and passes (4.6 s at the 12-11 08:58
//! launch). The splash stays up until that is done ([`loaded`]; ui/loading.js asks `splash_loaded`), 14 s at most. The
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
    let _ = std::thread::Builder::new().name("splash-hold".into()).spawn(|| {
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
    let _ = std::thread::Builder::new().name("splash-show".into()).spawn(move || {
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
        LoadWork(false)
    }
    pub fn done(mut self, ok: bool) {
        self.0 = true;
        loaded(if ok { "the GPU viewport is ready" } else { "the GPU viewport failed" });
    }
}

impl Drop for LoadWork {
    fn drop(&mut self) {
        if !self.0 {
            loaded("the GPU viewport's making panicked");
        }
    }
}

pub fn loaded(what: &str) {
    if !LOADED.swap(true, Ordering::AcqRel) {
        crate::applog::sys(&format!("splash: the load work is done ({what})"));
    }
}

/// Whether the load work is done: the page keeps the splash up until it is (ui/loading.js, 14 s at most).
#[tauri::command]
pub async fn splash_loaded() -> bool {
    LOADED.load(Ordering::Acquire)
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
        assert!(seed_head.contains("crate::splash::wait()"), "the camera-info pass's launch seed waits for the splash");
        let main = src("main.rs");
        assert!(main.contains("splash::splash_done,") && main.contains("splash::splash_loaded,"), "the page can ask whether the load work is done and say the splash has gone");
        let (_, setup) = main.split_once(".setup(|app| {").unwrap();
        assert!(setup.trim_start().starts_with("// The splash holds") && setup.contains("splash::start();"), "the safety net starts first in setup");
        assert!(main.contains("splash::splash_shown,") && setup.contains("splash::show_by_deadline("), "the page shows the window, with a deadline behind it");
        let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap();
        assert!(conf.contains("\"visible\": false"), "the window opens hidden, so no black window shows before the splash");
    }
}

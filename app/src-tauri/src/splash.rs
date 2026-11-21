//! The splash's hold on the launch (JW 2026-11-21): "I want an image to appear immediately and for the animation to start
//! immediately and for it to work well. If we have to slow down loading so that the animation isn't jerky, do that."
//!
//! While the splash is up, the work that competes with its animation waits: the GPU viewport's device and swapchain
//! (4.6 s of GPU work at the 12-11 08:58 launch), and every chore (the launch sweeps, the camera-info pass that read the
//! spinning M: drive, stats, embeddings, the resumed queue). Only the user's own first screen loads behind it: the
//! catalog open, Home's data and Home's thumbnails. The page says when the splash has gone (`splash_done`). If it never
//! does (a page that failed to load), the hold lifts by itself after [`MAX_HOLD`], so nothing waits for ever behind a
//! splash that isn't there.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// The longest the splash holds the launch's other work back. The splash itself shows for at least 5 s and at most 14 s
/// (ui/loading.js MIN_MS, MAX_MS), so this is its maximum plus room for the page to load.
pub const MAX_HOLD: Duration = Duration::from_secs(20);

/// A hold: up until released, and every waiter wakes when it is.
pub struct Hold {
    up: Mutex<bool>,
    changed: Condvar,
}

impl Hold {
    pub const fn new(up: bool) -> Self {
        Hold { up: Mutex::new(up), changed: Condvar::new() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.up.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_up(&self) -> bool {
        *self.lock()
    }

    /// Release it. Returns whether this call did (only the first does).
    pub fn release(&self) -> bool {
        {
            let mut up = self.lock();
            if !*up {
                return false;
            }
            *up = false;
        }
        self.changed.notify_all();
        true
    }

    /// Block until released, at most `limit`; at once if it already is.
    pub fn wait_at_most(&self, limit: Duration) {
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
    fn the_gpu_viewport_and_every_chore_wait_for_the_splash() {
        let src = |f: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(f)).unwrap();
        let render = src("render.rs");
        let (_, viewport) = render.split_once("pub fn spawn_viewport(").expect("spawn_viewport");
        let (before_new, _) = viewport.split_once("Viewport::new(hwnd").expect("the viewport is made in spawn_viewport");
        assert!(before_new.contains("crate::splash::wait()"), "the GPU device waits for the splash");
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
        assert!(main.contains("splash::splash_done,"), "the page can say the splash has gone");
        let (_, setup) = main.split_once(".setup(|app| {").unwrap();
        assert!(setup.trim_start().starts_with("// The splash holds") && setup.contains("splash::start();"), "the safety net starts first in setup");
    }
}

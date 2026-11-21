//! What the user is looking at goes first (#931). JW, 2026-11-15: the Library's thumbnails waited about 7 s behind two Claude `frame_render`
//! calls ("took several seconds to render. This is not ok."). Two things here:
//!
//! * a UI request in flight ([`begin`]) or a recent move of the screen ([`touch`]) makes a background MCP render stand aside between
//!   its frames ([`yield_to_ui`]), so the UI waits for at most the frame already running, never the whole call;
//! * a UI request that took more than [`SLOW_MS`] says so in the log, naming the tasks that were running ([`Request`]'s drop), so the next
//!   wait is found by reading the log, not by guessing.
//!
//! Why a moment after the screen moves and not only while a request is out (the reading of JW's log, 11-15): the page's own requests for its
//! tiles are sent from an IntersectionObserver callback, which runs when the page draws a frame; with a render hogging the GPU the page
//! draws late, so the requests are not even out yet when the render looks for them. The render must give the screen room BEFORE the requests.
//!
//! The health band does not come into it: an MCP call is an action, never held for health, and the UI is never held either.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A UI request that took longer than this is logged with the tasks that were running.
pub const SLOW_MS: u64 = 100;
/// The screen counts as being waited on this long after it moved or asked.
const QUIET_AFTER_MS: u64 = 1000;
/// A background call stands aside for the UI at most this long between two frames, so a screen that keeps asking cannot stall it for good.
const MAX_YIELD_MS: u64 = 2000;

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static LAST_TOUCH_MS: AtomicU64 = AtomicU64::new(0);

fn since_start_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The screen moved or asked for something (a location change, the attention set): background calls stand aside for a moment.
pub fn touch() {
    LAST_TOUCH_MS.store(since_start_ms(), Relaxed);
}

/// Is the UI waiting on something now? A request is in flight, or the screen asked or moved within [`QUIET_AFTER_MS`].
pub fn ui_is_waiting() -> bool {
    if IN_FLIGHT.load(Relaxed) > 0 {
        return true;
    }
    let last = LAST_TOUCH_MS.load(Relaxed);
    last != 0 && since_start_ms().saturating_sub(last) < QUIET_AFTER_MS
}

/// A UI request in flight (a thumbnail, a picture of the photo on screen). Dropped when it has been answered.
pub struct Request {
    what: &'static str,
    at: Instant,
}

pub fn begin(what: &'static str) -> Request {
    IN_FLIGHT.fetch_add(1, Relaxed);
    touch();
    Request { what, at: Instant::now() }
}

impl Drop for Request {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Relaxed);
        let ms = self.at.elapsed().as_millis() as u64;
        if ms > SLOW_MS {
            let running: Vec<String> = crate::tasks::list().iter().filter(|t| t.state == "running" && !t.waiting).map(|t| format!("{} #{} ({})", t.kind, t.id, t.label)).collect();
            crate::applog::warn("ui", &format!("a UI request ({}) took {ms} ms; running meanwhile: {}", self.what, if running.is_empty() { "nothing".to_string() } else { running.join(", ") }));
        }
    }
}

/// A background call (an MCP render) between two frames: wait while the UI is waiting, at most [`MAX_YIELD_MS`], and stop at once when
/// `cancelled` says so. Returns how long it stood aside, in milliseconds.
pub fn yield_to_ui(cancelled: &dyn Fn() -> bool) -> u64 {
    let t = Instant::now();
    while ui_is_waiting() && !cancelled() && t.elapsed() < Duration::from_millis(MAX_YIELD_MS) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let ms = t.elapsed().as_millis() as u64;
    if ms > SLOW_MS {
        crate::applog::proc(&format!("a background call stood aside {ms} ms for the screen"));
    }
    ms
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    static ONE: Mutex<()> = Mutex::new(());

    /// #931: a background call between frames waits while a UI request is in flight, and goes on the moment it is answered.
    #[test]
    fn a_background_call_stands_aside_while_a_ui_request_is_in_flight() {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        LAST_TOUCH_MS.store(0, Relaxed);
        assert!(!ui_is_waiting(), "nothing asked");
        assert_eq!(yield_to_ui(&|| false), 0, "nothing to wait for: no wait");
        let req = begin("test");
        assert!(ui_is_waiting());
        let t = Instant::now();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(req);
        });
        let waited = yield_to_ui(&|| false);
        h.join().unwrap();
        assert!(waited >= 140, "it stood aside for the request: {waited} ms");
        assert!(t.elapsed() < Duration::from_millis(1500), "and went on once the request was answered (the quiet spell after it is short)");
    }

    /// #931: a screen that keeps asking cannot stall a call for good, and a cancel ends the wait at once.
    #[test]
    fn standing_aside_is_bounded_and_a_cancel_ends_it() {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let _req = begin("test");
        let t = Instant::now();
        assert_eq!(yield_to_ui(&|| true), 0, "cancelled: no wait at all");
        assert!(t.elapsed() < Duration::from_millis(100));
        let t = Instant::now();
        let waited = yield_to_ui(&|| false);
        assert!((MAX_YIELD_MS..MAX_YIELD_MS + 500).contains(&waited), "bounded at the cap: {waited}");
        assert!(t.elapsed() >= Duration::from_millis(MAX_YIELD_MS));
    }

    /// #931: a move of the screen counts for a short while with nothing in flight, then lapses.
    #[test]
    fn a_move_of_the_screen_makes_calls_stand_aside_for_a_moment_only() {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        touch();
        assert!(ui_is_waiting());
        std::thread::sleep(Duration::from_millis(QUIET_AFTER_MS + 100));
        assert!(!ui_is_waiting(), "it lapsed");
    }
}

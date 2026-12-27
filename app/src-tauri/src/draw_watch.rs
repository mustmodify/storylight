//! Watching a draw that may never come back (#1165): on JW's Intel UHD 630 one preview draw went into the graphics
//! driver and stayed there. A thread inside a driver call cannot be stopped, so all that can be done is to say where
//! it is, and for the render fill (fill.rs) to leave it behind.
//!
//! Each thread carries a *stage*, a few words about what its draw is doing, which whoever watches it can read.

use std::cell::RefCell;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What a thread's draw is doing now, readable from another thread.
pub type Stage = Arc<Mutex<&'static str>>;

/// A draw that has had the graphics engine this long gets a WARN line naming its stage.
pub const WARN_AFTER: Duration = Duration::from_secs(30);

/// The name of the watched drawing threads: the render fill's and `rendered://`'s. Their watcher (fill.rs) warns for itself.
pub const DRAW_THREAD: &str = "render-draw";

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::new(Arc::new(Mutex::new("starting")));
}

/// This thread's draw is at `words` now.
pub fn stage(words: &'static str) {
    STAGE.with(|s| *s.borrow().lock().unwrap_or_else(|e| e.into_inner()) = words);
}

/// Make `shared` this thread's stage, so the thread that made it can read it.
pub fn adopt(shared: Stage) {
    STAGE.with(|s| *s.borrow_mut() = shared);
}

/// The words in `shared`.
pub fn read(shared: &Stage) -> &'static str {
    *shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held for as long as a taker has the graphics engine; dropping it ends the watch.
pub struct Held {
    _done: Sender<()>,
}

/// Call `late` with this thread's stage if the returned [`Held`] is still alive after `after`.
pub fn watch(after: Duration, late: impl FnOnce(&'static str) + Send + 'static) -> Option<Held> {
    let (done, rx) = channel::<()>();
    let stage = STAGE.with(|s| s.borrow().clone());
    crate::spawn::spawn_named("draw-watch", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
        if rx.recv_timeout(after) == Err(RecvTimeoutError::Timeout) {
            late(read(&stage));
        }
    })
    .ok()
    .map(|_| Held { _done: done })
}

/// The watch on an engine taken by `kind`: an export, Auto and the like, which are never given up on but must not be
/// silent when they sit. None for the watched picture draws, and for the trained denoise, which holds the engine for
/// minutes on purpose.
pub fn held(kind: &'static str) -> Option<Held> {
    if kind == "trained denoise" || std::thread::current().name() == Some(DRAW_THREAD) {
        return None;
    }
    watch(WARN_AFTER, move |stage| {
        crate::applog::warn("draw", &format!("{kind} has had the graphics engine for over {} s, {stage}; the graphics driver may have stopped answering", WARN_AFTER.as_secs()));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_that_lasts_is_reported_with_its_stage_and_a_short_one_is_not() {
        let (tx, rx) = channel();
        stage("drawing");
        let short = tx.clone();
        drop(watch(Duration::from_millis(200), move |s| short.send(("short", s)).unwrap()));
        let held = watch(Duration::from_millis(50), move |s| tx.send(("long", s)).unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(("long", "drawing")));
        drop(held);
        assert!(rx.recv_timeout(Duration::from_millis(400)).is_err(), "the dropped watch says nothing");
    }
}

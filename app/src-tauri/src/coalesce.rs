//! The one rate gate for messages that go to the window (#921, #945). A change inside the window is dropped, or (when forced) asked for once at the
//! window's end; the caller keeps what it sends, so a list that is re-read when sent just drops the ticks, and a pass's scores merge while they wait
//! (`work.rs` ScoreOutbox). The time is a number the caller gives, so a test drives it with a clock of its own.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Milliseconds since the epoch.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What [`emit`] does with one change, decided from the time it is given (so a test can drive it with a clock of its own, #921).
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    /// Send now.
    Send,
    /// Send in this many milliseconds (a trailing emit), then call [`Coalescer::trail_done`].
    Trail(u64),
    /// Inside the window: nothing to do.
    Drop,
}

pub(crate) struct Coalescer {
    every_ms: u64,
    last_ms: AtomicU64,
    /// How many `tasks://changed` have gone out.
    pub(crate) sent: AtomicU64,
    /// A trailing emit is already waiting to go out.
    pending: std::sync::atomic::AtomicBool,
}

impl Coalescer {
    pub(crate) const fn new(every_ms: u64) -> Self {
        Coalescer { every_ms, last_ms: AtomicU64::new(0), sent: AtomicU64::new(0), pending: std::sync::atomic::AtomicBool::new(false) }
    }

    pub(crate) fn step(&self, now: u64, force: bool) -> Step {
        let last = self.last_ms.load(Relaxed);
        let since = now.saturating_sub(last);
        // Claim the slot: of two emits arriving together after a quiet spell exactly one goes out, the other counts as inside the window.
        if since >= self.every_ms && self.last_ms.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
            return Step::Send;
        }
        if force && !self.pending.swap(true, Relaxed) {
            return Step::Trail(self.every_ms - since.min(self.every_ms - 1));
        }
        Step::Drop
    }

    /// An emit went out at `now`: stamp the time and count it.
    pub(crate) fn sent_at(&self, now: u64) {
        self.last_ms.store(now, Relaxed);
        self.sent.fetch_add(1, Relaxed);
    }

    /// The trailing emit went out at `now`: stamped first, so an emit arriving now is inside the window, and only then may another trailing one be asked for.
    pub(crate) fn trail_done(&self, now: u64) {
        self.sent_at(now);
        self.pending.store(false, Relaxed);
    }
}

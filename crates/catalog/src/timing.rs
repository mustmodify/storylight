//! When a command asked for the catalog's writer and when it got it
//! (docs/design/command-timing.md: the `writer_requested` and `writer_acquired`
//! log events).
//!
//! A command opens a slot on its thread with [`begin`], and [`Catalog::writer`]
//! stamps the first request and the first acquisition into it; [`take`] hands
//! them back. The catalog keeps no dependency on the bus: these are two plain
//! stamps, unix seconds with fractions, in the same format the bus stamps use.
//! With no slot open (a background chore on another thread) the stamping is one
//! thread-local read.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Threads waiting for the catalog's writer now, and the most there were since [`writer_line`] last reset it (#765). The writer is
/// one lock, so this is the line for it: a command that is slow to start because of a long write shows up here.
static WAITING: AtomicUsize = AtomicUsize::new(0);
static WAITING_PEAK: AtomicUsize = AtomicUsize::new(0);

/// (waiting now, the most waiting since the last reset); `reset` starts the peak again from now.
pub fn writer_line(reset: bool) -> (usize, usize) {
    let depth = WAITING.load(Relaxed);
    let peak = WAITING_PEAK.load(Relaxed).max(depth);
    if reset {
        WAITING_PEAK.store(depth, Relaxed);
    }
    (depth, peak)
}

/// Held while a thread waits for the writer; dropping it (the lock is held, or the thread unwound) leaves the line.
pub(crate) struct WriterWait;

impl WriterWait {
    pub(crate) fn join() -> WriterWait {
        let now = WAITING.fetch_add(1, Relaxed) + 1;
        WAITING_PEAK.fetch_max(now, Relaxed);
        WriterWait
    }
}

impl Drop for WriterWait {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Relaxed);
    }
}

#[derive(Clone, Copy)]
struct Slot {
    requested_at: f64,
    acquired_at: Option<f64>,
}

thread_local! {
    /// `Some(None)`: a slot is open and nothing has asked for the writer yet.
    static SLOT: Cell<Option<Option<Slot>>> = const { Cell::new(None) };
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Open a slot on this thread (replacing one left open).
pub fn begin() {
    SLOT.with(|s| s.set(Some(None)));
}

/// Close the slot and return the `writer_requested` and `writer_acquired`
/// events of the first acquisition (in that order), or nothing if no slot was
/// open or the writer was never asked for.
pub fn take() -> Vec<(&'static str, f64)> {
    match SLOT.with(|s| s.replace(None)).flatten() {
        Some(Slot { requested_at, acquired_at: Some(acquired_at) }) => {
            vec![("writer_requested", requested_at), ("writer_acquired", acquired_at)]
        }
        _ => Vec::new(),
    }
}

/// `Catalog::writer` calls this just before it locks; the returned token is
/// handed to [`acquired`] just after.
pub(crate) fn requested() -> Option<f64> {
    SLOT.with(|s| match s.get() {
        Some(None) => {
            let at = now();
            s.set(Some(Some(Slot { requested_at: at, acquired_at: None })));
            Some(at)
        }
        _ => None,
    })
}

/// The lock is held. Only the first acquisition of a slot is kept.
pub(crate) fn acquired(token: Option<f64>) {
    if token.is_none() {
        return;
    }
    SLOT.with(|s| {
        if let Some(Some(mut slot)) = s.get() {
            if slot.acquired_at.is_none() {
                slot.acquired_at = Some(now());
                s.set(Some(Some(slot)));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #765: a thread waiting for the writer is counted while it waits and not after. The counters are the process's, and other
    /// tests take the writer too, so this only claims what its own two waiters add.
    #[test]
    fn the_writer_line_counts_the_threads_waiting_for_it() {
        let (before, _) = writer_line(false);
        let a = WriterWait::join();
        let b = WriterWait::join();
        let (during, peak) = writer_line(false);
        assert!(during >= before + 2 && peak >= before + 2, "two waiting: {during} now, peak {peak}");
        drop(a);
        drop(b);
        let (after, _) = writer_line(true);
        assert!(after < during, "they left the line: {after} after, {during} during");
    }
}

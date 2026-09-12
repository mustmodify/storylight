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

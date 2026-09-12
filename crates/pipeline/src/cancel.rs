//! Stopping a decode that is no longer wanted.
//!
//! A decode takes a [`CancelFlag`]; whoever keeps a clone sets it, from any
//! thread, and the decode checks it at its stop points (between 10 MiB chunks of
//! the file read, between stages) and returns [`Cancelled`] there; nothing
//! interrupts it anywhere else.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A flag shared by every clone: set it from any thread, and the decode that
/// holds a clone sees it at its next check. Never cleared once set. A
/// `CancelFlag::default()` that nobody keeps is a decode that cannot be
/// cancelled.
#[derive(Clone, Debug, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    /// Ask the decode to stop at its next stop point.
    pub fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// The flag itself, for a library that takes an `Arc<AtomicBool>` (rawler's
    /// `CancellationToken::from_atomic`): setting this flag sets it for every clone.
    pub fn shared(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }

    /// `Err(Cancelled)` once the flag is set. A decode calls this at each stop
    /// point and passes the error up (`?`); the caller recognises it with
    /// `downcast_ref::<Cancelled>()` on the `anyhow::Error`.
    pub fn check(&self) -> Result<(), Cancelled> {
        if self.is_set() {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }
}

/// The error of a decode that stopped because its [`CancelFlag`] was set. It
/// says nothing against the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the decode was cancelled")
    }
}

impl std::error::Error for Cancelled {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flag set through one handle is set for every clone, and `check` turns it
    /// into the `Cancelled` error that survives being wrapped in `anyhow` (a
    /// caller recognises it by downcast, not by text).
    #[test]
    fn a_flag_set_on_one_handle_is_seen_by_every_clone_and_checks_as_cancelled() {
        let flag = CancelFlag::default();
        let clone = flag.clone();
        assert!(!flag.is_set() && !clone.is_set(), "a new flag is not set");
        assert!(flag.check().is_ok(), "an unset flag checks clean");

        clone.set();
        assert!(flag.is_set(), "set on a clone, seen on the original");
        assert_eq!(flag.check(), Err(Cancelled));

        let wrapped = anyhow::Error::from(flag.check().unwrap_err()).context("decoding a.cr3");
        assert!(wrapped.downcast_ref::<Cancelled>().is_some(), "still recognised under a context: {wrapped:#}");
        assert!(!CancelFlag::default().is_set(), "another flag is not affected");
    }
}

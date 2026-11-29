//! Command timing: one stamp format, one row per event
//! (docs/design/command-timing.md section 3.2).
//!
//! Every stamp is unix seconds with fractions from the plain wall clock
//! ([`now`]). A **log event** is a named moment in one request's life with its
//! stamp (`initiated`, `sent`, `received`, `applied`, ...). A **span** is the
//! gap between two log events of one request, a **hop** the gap between a span's
//! end event and the next span's start event; both are worked out when the
//! data is read, never stored.
//!
//! The bus records what it sees (`initiated`, `sent`, `received`, `handled`,
//! `replied`). The code a receiver runs adds its own through [`log_event`] while the
//! request is open on that thread; outside a request those calls do nothing.
//! The finished request goes to the sink the app installed with
//! `Bus::on_timed`.

use std::cell::RefCell;

use crate::Origin;

/// Now, as every stamp is made: unix seconds with fractions.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A named moment in a request's life, in the one stamp format.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEvent {
    pub name: &'static str,
    pub at: f64,
}

/// Everything the bus and the receiver's code stamped for one finished request.
#[derive(Debug, Clone)]
pub struct Timed {
    /// The request's message id.
    pub id: String,
    /// The request topic: the command's id.
    pub command: String,
    pub origin: Origin,
    /// `<topic>/done` (true) or `<topic>/failed`.
    pub ok: bool,
    /// When whoever started the command began it.
    pub initiated_at: f64,
    /// A count the handler reported (photos flagged, members moved), if any.
    pub size: Option<u64>,
    /// The lane the request waited in (its topics joined by `+`), and how many requests of that lane were ahead of it when it
    /// joined, the one being handled included: 0 is "first in line", 3 is "4th in line" (#765).
    pub lane: String,
    pub ahead: usize,
    /// How long the request sat in its lane before its handler began, and how long the handler ran, in milliseconds (#1025). STUB: 0.
    pub wait_ms: u64,
    pub run_ms: u64,
    /// `initiated`, `sent`, `received`, whatever the handler recorded, `handled`,
    /// `replied`, each with its stamp (sort by stamp for the order they happened:
    /// the catalog's writer events are handed over when the command ends). One
    /// that did not happen is absent.
    pub log_events: Vec<LogEvent>,
}

/// What is open on this thread while a receiver runs a handler.
struct Open {
    log_events: Vec<LogEvent>,
    size: Option<u64>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Run `f` as the handling of one request, and return its result with the
/// events and size it recorded. The receiver loop wraps every handler in this;
/// tests wrap `execute` in it to see the stamps.
pub fn scope<R>(f: impl FnOnce() -> R) -> (R, Vec<LogEvent>, Option<u64>) {
    let previous = OPEN.with(|o| o.borrow_mut().replace(Open { log_events: Vec::new(), size: None }));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let open = OPEN.with(|o| std::mem::replace(&mut *o.borrow_mut(), previous));
    let open = open.expect("the scope this call opened");
    match r {
        Ok(r) => (r, open.log_events, open.size),
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// Record an event of the request being handled on this thread, now. Does
/// nothing when no request is open (a chore on another thread pays one
/// thread-local read).
pub fn log_event(name: &'static str) {
    log_event_at(name, now());
}

/// As [`log_event`], for a moment already stamped (the catalog's writer events).
pub fn log_event_at(name: &'static str, at: f64) {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().as_mut() {
            open.log_events.push(LogEvent { name, at });
        }
    });
}

/// How big the request was (photos flagged, stack members moved), so a graph can
/// tell 3 from 300.
pub fn size(n: u64) {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().as_mut() {
            open.size = Some(n);
        }
    });
}

/// Whether a request is open on this thread.
pub fn is_open() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}

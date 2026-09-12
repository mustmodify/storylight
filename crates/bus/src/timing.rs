//! Command timing: one stamp format, spans with a start and an end
//! (docs/design/command-timing.md).
//!
//! Every stamp is unix seconds with fractions from the plain wall clock
//! ([`now`]). A **span** is a named piece of one request's life with two
//! stamps, `started_at` and `ended_at`; the **hop** between two spans is the
//! next one's start minus this one's end, worked out when the data is read,
//! never stored.
//!
//! The bus stamps what it sees (`send`, `receive`, `reply`). The code a
//! receiver runs adds its own spans through [`span`] while the request is open
//! on that thread; outside a request those calls do nothing. The finished
//! request goes to the sink the app installed with `Bus::on_timed`.

use std::cell::RefCell;

use crate::Origin;

/// Now, as every stamp is made: unix seconds with fractions.
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A named piece of a request's life, in the one stamp format.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub name: &'static str,
    pub started_at: f64,
    pub ended_at: f64,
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
    /// In order: `send`, `receive`, whatever the handler added, `reply`. A span
    /// that did not happen is absent.
    pub spans: Vec<Span>,
}

/// What is open on this thread while a receiver runs a handler.
struct Open {
    received_at: f64,
    spans: Vec<Span>,
    size: Option<u64>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Run `f` as the handling of one request received at `received_at`, and return
/// its result with the spans and size it recorded. The receiver loop wraps every
/// handler in this; tests wrap `execute` in it to see the stamps.
pub fn scope<R>(received_at: f64, f: impl FnOnce() -> R) -> (R, Vec<Span>, Option<u64>) {
    let previous = OPEN.with(|o| o.borrow_mut().replace(Open { received_at, spans: Vec::new(), size: None }));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let open = OPEN.with(|o| std::mem::replace(&mut *o.borrow_mut(), previous));
    let open = open.expect("the scope this call opened");
    match r {
        Ok(r) => (r, open.spans, open.size),
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// Record a span of the request being handled on this thread. Does nothing when
/// no request is open (a chore on another thread pays one thread-local read).
pub fn span(name: &'static str, started_at: f64, ended_at: f64) {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().as_mut() {
            open.spans.push(Span { name, started_at, ended_at });
        }
    });
}

/// The handler has parsed the request, checked it is enabled and is about to
/// run it: ends the `receive` span, which began when the receiver pulled the
/// request from its inbox.
pub fn prepared() {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().as_mut() {
            let (from, to) = (open.received_at, now());
            open.spans.push(Span { name: "receive", started_at: from, ended_at: to });
        }
    });
}

/// How big the request was (photos flagged, pile members moved), so a graph can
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

//! The shell's end of the message bus (`storylight_bus`).
//!
//! The bus core is a pure Rust broadcast/subscribe transport that knows nothing
//! about Tauri or the UI. This module is the seam that (a) forwards backend
//! messages out to the JS UI so the frontend can subscribe, (b) lets the JS UI
//! publish back in, and (c) installs the process's long-lived backend
//! subscribers. Everything Tauri-specific about the bus lives here and only
//! here.
//!
//! ## The two directions
//!
//! - **Backend → frontend.** A Rust subscriber (installed in [`init`]) listens
//!   for every *backend-origin* message and re-emits it to the webview as a
//!   single Tauri event, `bus://message`. `ui/bus.js` listens for that one
//!   event and fans it out to JS topic-subscribers. Frontend-origin messages
//!   are **not** forwarded — they already exist in the JS world, so echoing them
//!   back would loop.
//! - **Frontend → backend.** The [`bus_publish`] command injects a
//!   *frontend-origin* message into the bus, where Rust subscribers (and, later,
//!   backend reactors) see it. This is what makes the bus genuinely two-way and
//!   not just a backend→UI event pipe.
//!
//! The Rust bridge subscriber is itself a real backend subscriber doing real
//! work (it reacts to each message by emitting to the UI), so it doubles as the
//! proof that backend code receives bus messages — the same guarantee the JS
//! side gets.

use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use storylight_bus::{bus, Filter, Message, Origin, Subscription};
use tauri::Emitter;

use crate::applog;

/// The Tauri event the backend→frontend bridge emits on. `ui/bus.js` is the sole
/// listener; it re-dispatches to JS topic-subscribers. One event name for the
/// whole bus keeps the webview from growing a listener per topic.
const BRIDGE_EVENT: &str = "bus://message";

/// The process's long-lived subscriptions. A `Subscription` unsubscribes on
/// Drop, so the bridge and the diagnostic firehose must be held for the life of
/// the process; this static is where they live. Set once in [`init`].
static SUBS: OnceLock<Mutex<Vec<Subscription>>> = OnceLock::new();

/// Install the backend bus subscribers. Call once, from `setup`.
pub fn init(app: tauri::AppHandle) {
    // Backend → frontend bridge: forward every backend-origin message to the
    // webview. `app.emit` is safe from this background (dispatcher) thread.
    let bridge = bus().subscribe(Filter::All, move |m| {
        if m.origin == Origin::Backend {
            let _ = app.emit(BRIDGE_EVENT, m.clone());
        }
    });

    // A diagnostic backend subscriber: a terse, always-on record of bus traffic
    // in the app log, so "what is happening in the system" is visible in the one
    // place we already look when something goes wrong. Messages are milestone-
    // shaped (a scan started, a task finished), never per-frame, so this stays
    // quiet. It is also the standing proof that a Rust subscriber receives every
    // message — the backend half of JW's "both JS and backend subscribers".
    let firehose = bus().subscribe(Filter::All, |m| {
        let from = match m.origin {
            Origin::Backend => "backend",
            Origin::Frontend => "frontend",
        };
        applog::proc(&format!("bus {from} · {}", m.topic));
    });

    let _ = SUBS.set(Mutex::new(vec![bridge, firehose]));
}

/// Publish a backend message onto the bus. The tidy call for producer sites in
/// the shell (`crate::bus_bridge::publish("scan/done", json!({ … }))`) — it is
/// non-blocking and reaches the bus global from any thread.
pub fn publish(topic: &str, payload: Value) {
    bus().publish(Message::backend(topic, payload));
}

/// The JS UI publishing a message onto the bus (frontend → backend). Marked
/// `frontend` origin so the bridge does not echo it back to the webview (the JS
/// side already dispatched it locally). Rust subscribers see it like any other
/// message.
///
/// `payload` is optional so `Bus.publish(topic)` with no data works from JS.
#[tauri::command]
pub fn bus_publish(topic: String, payload: Option<Value>) {
    bus().publish(Message::frontend(topic, payload.unwrap_or(Value::Null)));
}

/// The JS UI sending a request (`Bus.request`): hand it to its receiver and
/// return at once; nothing waits for the reply (CONTRIBUTING 6b, JW's "direct
/// message and forget"). The receiver's `<topic>/done` or `<topic>/failed`
/// reply, carrying `reply_to` = this id, reaches the UI over the bridge like
/// any backend message, and `Bus.request` settles on it.
///
/// `id` becomes the request's id: the UI mints it so it is listening for the
/// reply before the request exists, and a fast reply can't arrive first. It
/// must be a UUID, because it is stored as the change's message id (history,
/// last_change), which never recurs; anything else is refused, so the UI
/// fails at once rather than waiting on an id that will never be replied to.
/// Deliberately a *synchronous* command — Tauri runs those on one thread in
/// the order the UI sent them, which is what keeps "P then X" on a frame
/// arriving at the receiver as P then X. It only queues the request.
///
/// `initiated_at` and `sent_at` are the UI's stamps for the command (unix
/// seconds with fractions, command timing): the key press or drop that began it,
/// and the moment it called this. Both optional; the bus fills what is missing.
#[tauri::command]
pub fn bus_request(
    topic: String,
    payload: Option<Value>,
    id: String,
    initiated_at: Option<f64>,
    sent_at: Option<f64>,
) -> Result<String, String> {
    if !is_uuid(&id) {
        return Err(format!("bus request {topic}: id {id:?} is not a UUID"));
    }
    let mut msg = Message::frontend(topic, payload.unwrap_or(Value::Null));
    msg.id = id;
    msg.initiated_at = initiated_at;
    msg.sent_at = sent_at;
    bus().request(msg).map_err(|e| e.to_string())
}

/// The 8-4-4-4-12 hex form `crypto.randomUUID()` produces.
fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_uuid_is_an_id() {
        assert!(is_uuid("3f2b8c1e-9a4d-4e6f-8b2a-0c1d2e3f4a5b"));
        assert!(!is_uuid(""));
        assert!(!is_uuid("18f3a2b-4c5d6e7f8")); // the old fallback's shape
        assert!(!is_uuid("3f2b8c1e-9a4d-4e6f-8b2a-0c1d2e3f4a5g"));
        assert!(!is_uuid("3f2b8c1e9a4d-4e6f-8b2a-0c1d2e3f4a5b-"));
    }

    #[test]
    fn a_bad_id_is_refused_not_replaced() {
        let e = bus_request("nobody/listens".into(), None, "not-a-uuid".into(), None, None).unwrap_err();
        assert!(e.contains("not a UUID"), "{e}");
    }
}

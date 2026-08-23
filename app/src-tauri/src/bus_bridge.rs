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

/// Replies the JS UI will collect with [`bus_await`], by request id.
static AWAITING: OnceLock<Mutex<std::collections::HashMap<String, storylight_bus::PendingReply>>> =
    OnceLock::new();

fn awaiting() -> &'static Mutex<std::collections::HashMap<String, storylight_bus::PendingReply>> {
    AWAITING.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The JS UI sending a request (`Bus.request`): hand it to its receiver and
/// return the request's id at once. Deliberately a *synchronous* command — Tauri
/// runs those on one thread in the order the UI sent them, which is what keeps
/// "P then X" on a frame arriving at the receiver as P then X. The reply is
/// collected separately with [`bus_await`].
#[tauri::command]
pub fn bus_request(topic: String, payload: Option<Value>) -> Result<String, String> {
    let pending = bus()
        .request_with_reply(Message::frontend(topic, payload.unwrap_or(Value::Null)))
        .map_err(|e| e.to_string())?;
    let id = pending.id.clone();
    awaiting().lock().map_err(|e| e.to_string())?.insert(id.clone(), pending);
    Ok(id)
}

/// Wait for the reply to a request sent with [`bus_request`]. Async, so the
/// wait happens off the UI's command thread.
#[tauri::command]
pub async fn bus_await(id: String) -> Result<Value, String> {
    let pending = awaiting()
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&id)
        .ok_or_else(|| format!("no request {id} is waiting for a reply"))?;
    tauri::async_runtime::spawn_blocking(move || pending.wait(std::time::Duration::from_secs(30)))
        .await
        .map_err(|e| e.to_string())?
}

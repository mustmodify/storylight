//! Mutations: changes to the user's data, done **by message**.
//!
//! Each mutation is a request topic with exactly one receiver, registered here
//! at startup (JW, 2026-08-23: messaging for changes, option 2 — "let us try
//! 2"). A sender — the UI, an MCP tool — sends a request and does not call the
//! code that does the work; the receiver applies the change in one catalog
//! transaction, records what it replaced for undo (JW: "record old state … on
//! the receiver end"), publishes the resulting fact for everyone who repaints
//! from it, and replies. See `crates/bus` (Requests) for the delivery contract
//! and `docs/design/messaging.md` for the design.
//!
//! One file per mutation, all registered in [`init`] — the directory layout the
//! mutations refactor settled on (docs/design/mutations-refactor.md, "The
//! directory system").

pub mod cover;
pub mod develop;
pub mod flag;
pub mod history;
pub mod name;
pub mod order;
pub mod pile;

use std::sync::{Arc, OnceLock};

use storylight_bus::{bus, Receiver};
use storylight_catalog::Catalog;

/// The receivers live for the life of the process.
static RECEIVERS: OnceLock<Vec<Receiver>> = OnceLock::new();

/// Register every mutation's receiver. Call once, after the catalog is open.
pub fn init(cat: Arc<Catalog>) {
    let receivers = vec![
        bus().receive(flag::TOPIC, {
            let cat = cat.clone();
            move |m| flag::handle(&cat, m)
        }),
        bus().receive(pile::TOPIC, {
            let cat = cat.clone();
            move |m| pile::handle(&cat, m, &read_piles)
        }),
        bus().receive(pile::RESET, {
            let cat = cat.clone();
            move |m| pile::handle_reset(&cat, m, &scan)
        }),
        bus().receive(order::TOPIC, {
            let cat = cat.clone();
            move |m| order::handle(&cat, m, &read_piles)
        }),
        bus().receive(develop::TOPIC, {
            let cat = cat.clone();
            move |m| develop::handle(&cat, m)
        }),
        bus().receive(cover::TOPIC, {
            let cat = cat.clone();
            move |m| cover::handle(&cat, m, &describe)
        }),
        bus().receive(name::TOPIC, {
            let cat = cat.clone();
            move |m| name::handle(&cat, m)
        }),
        bus().receive(history::UNDO, {
            let cat = cat.clone();
            move |m| history::handle(&cat, m, false)
        }),
        bus().receive(history::REDO, {
            let cat = cat.clone();
            move |m| history::handle(&cat, m, true)
        }),
    ];
    let _ = RECEIVERS.set(receivers);
}

/// A full re-cluster of one collection (the shell's synchronous scan), for the
/// reset receiver. `params` are the UI's grouping parameters, if it sent any.
fn scan(cat: &Catalog, path: &str, params: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
    let params = params.and_then(|p| serde_json::from_value(p.clone()).ok());
    let g = crate::library_cmds::scan_now(cat, path, params)?;
    serde_json::to_value(g).map_err(|e| e.to_string())
}

/// A collection re-described with its (new) cover, for the cover reply.
fn describe(cat: &Catalog, path: &str, cover: Option<&str>) -> Result<serde_json::Value, String> {
    let c = crate::library_cmds::describe_with_cover(cat, path, cover)?;
    serde_json::to_value(c).map_err(|e| e.to_string())
}

/// A collection's pile state as the UI renders it (the shell decorates piles
/// with stored names), for replies that hand the sender the new state.
fn read_piles(cat: &Catalog, path: &str) -> Result<serde_json::Value, String> {
    let g = crate::library_cmds::read_piles(cat, path)?;
    serde_json::to_value(g).map_err(|e| e.to_string())
}

//! Mutations: changes to the user's data, done **by message**.
//!
//! Each mutation is a request topic with exactly one receiver, registered from
//! the command registry (`crate::commands`) at startup (JW, 2026-08-23: messaging for changes, option 2 — "let us try
//! 2"). A sender — the UI, an MCP tool — sends a request and does not call the
//! code that does the work; the receiver applies the change in one catalog
//! transaction, records what it replaced for undo (JW: "record old state … on
//! the receiver end"), publishes the resulting fact for everyone who repaints
//! from it, and replies. See `crates/bus` (Requests) for the delivery contract
//! and `docs/design/messaging.md` for the design.
//!
//! One file per mutation, each a row of `commands::COMMANDS` — the directory layout the
//! mutations refactor settled on (docs/design/mutations-refactor.md, "The
//! directory system").

pub mod auto;
pub mod auto_texture;
pub mod backdrop;
pub mod caption;
pub mod label;
pub mod label_name;
pub mod cover;
pub mod develop;
pub mod flag;
pub mod hdr;
pub mod sync;
pub mod overflow;
pub mod hdr_mosaic;
pub mod hdr_orient;
pub mod hdr_region;
pub mod history;
pub mod look_match;
pub mod mask;
pub mod models;
pub mod name;
pub mod order;
pub mod photo_collection;
pub mod photo_delete;
pub mod photo_remove;
pub mod photo_export;
pub mod vibe;
pub mod stack;
pub mod collection;
pub mod collection_privacy;
pub mod collection_status;
pub mod score;
pub mod shortlist;
pub mod tag;
pub mod timeline;

use serde_json::Value;
use storylight_catalog::{Actor, Catalog};

/// Who made the change a request asks for: the payload's `actor`, the user when absent.
pub fn actor_of(payload: &Value) -> Actor {
    payload
        .get("actor")
        .and_then(|a| serde_json::from_value(a.clone()).ok())
        .unwrap_or(Actor::User)
}

/// The actor's name as history stores it.
pub fn actor_name(actor: Actor) -> String {
    serde_json::to_value(actor)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "user".into())
}

/// The grouping parameters a reset asks for: none given (or null) means the defaults; ones that do not parse are refused by name,
/// not replaced by the defaults without a word (LIB-86).
fn stacking_params(params: Option<&serde_json::Value>) -> Result<Option<storylight_library::StackingParams>, String> {
    match params {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(p) => serde_json::from_value(p.clone()).map(Some).map_err(|e| format!("the grouping parameters are not valid: {e}")),
    }
}

/// A full re-cluster of one collection (the shell's synchronous scan), for the
/// reset receiver. `params` are the UI's grouping parameters, if it sent any.
pub(crate) fn scan(cat: &Catalog, path: &str, params: Option<&serde_json::Value>) -> Result<serde_json::Value, String> {
    let params = stacking_params(params)?;
    // A task of its own, so the Tasks panel shows the re-cluster while the user waits for it (#458). It is an action, not a
    // chore: the user asked for it and the reply waits for it, so the throttle never holds it.
    let spec = crate::tasks::Spec {
        kind: "stacking",
        label: format!("Re-stacking {}", crate::applog::base(path)),
        resource: crate::tasks::Resource::IndexCpu,
        class: crate::tasks::Class::Action,
        total: 0,
        writes_disk: true,
    };
    crate::tasks::run_registered(
        &spec,
        |_| {
            let g = crate::library_cmds::scan_now(cat, path, params)?;
            serde_json::to_value(g).map_err(|e| e.to_string())
        },
        |v| format!("{} groups", v.as_array().map_or(0, Vec::len)),
    )
}

/// A collection re-described with its (new) cover, for the cover reply.
pub(crate) fn describe(cat: &Catalog, path: &str, cover: Option<&str>) -> Result<serde_json::Value, String> {
    let c = crate::library_cmds::describe_with_cover(cat, path, cover)?;
    serde_json::to_value(c).map_err(|e| e.to_string())
}

/// A collection's stack state as the UI renders it (the shell decorates stacks
/// with stored names), for replies that hand the sender the new state.
pub(crate) fn read_stacks(cat: &Catalog, path: &str) -> Result<serde_json::Value, String> {
    let g = crate::library_cmds::read_stacks(cat, path)?;
    serde_json::to_value(g).map_err(|e| e.to_string())
}

#[cfg(test)]
mod stacking_params_tests {
    use super::stacking_params;
    use serde_json::json;

    /// LIB-86: a reset with parameters that do not parse is refused by name, not run with the defaults.
    #[test]
    fn reset_params_that_do_not_parse_are_refused_and_absent_ones_mean_the_defaults() {
        assert!(stacking_params(None).unwrap().is_none());
        assert!(stacking_params(Some(&json!(null))).unwrap().is_none());
        let p = stacking_params(Some(&json!({ "gap_secs": 300, "max_distance": 9 }))).unwrap().unwrap();
        assert_eq!((p.gap_secs, p.max_distance), (300, 9));
        for bad in [json!({ "gap_secs": "soon" }), json!({ "max_distance": 9 }), json!(5), json!({ "gap_secs": 1.5, "max_distance": 9 })] {
            let e = stacking_params(Some(&bad)).unwrap_err();
            assert!(e.contains("not valid"), "{bad}: {e}");
        }
    }
}

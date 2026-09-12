//! Commands: the one list of things the app can be told to do
//! (docs/design/commands-and-ops.md §3.3).
//!
//! A command is a request topic with exactly one receiver. Its **id is the
//! topic** (`photo.flag.set`), named by the rule in §3.3a: `resource[.property].verb`,
//! noun first, the verb from a fixed list. Each row says what the command is
//! called, which keys run it, what parameters it takes and whether it can run
//! now. The UI, the MCP server and the keyboard all read this table instead of
//! keeping their own.
//!
//! [`execute`] is the receiver for every row: it asks the row whether the
//! command is enabled (the sender may have asked already; the world can change
//! in between, so the receiver asks again), then runs it. The row's `run` does
//! the change in one catalog transaction and records it in the history
//! (`mutations::history::record`).

use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_bus::{bus, Message, Receiver};
use storylight_catalog::Catalog;

use crate::mutations::{cover, develop, flag, history, name, order, pile};

/// What a command can see when it is asked to run (or whether it can).
pub struct Ctx<'a> {
    pub cat: &'a Catalog,
    pub msg: &'a Message,
}

/// One command.
pub struct CommandSpec {
    /// Stable id and bus request topic: `photo.flag.set`.
    pub id: &'static str,
    /// Human words: "Flag as pick".
    pub label: &'static str,
    /// Where a menu would put it; empty until a menu exists.
    pub menu: &'static [&'static str],
    /// Default keys, in the strings the UI's `KEYMAP` uses ("p", "x", "ctrl+z").
    pub keys: &'static [&'static str],
    /// JSON Schema (as JSON text) for the request payload.
    pub params: &'static str,
    /// Why it cannot run now, or `Ok`. Reads the catalog and the request;
    /// never blocks.
    pub enabled: fn(&Ctx) -> Result<(), String>,
    /// Do it and reply.
    pub run: fn(&Ctx) -> Result<Value, String>,
    /// Offered to agents (MCP).
    pub mcp: bool,
}

fn always(_: &Ctx) -> Result<(), String> {
    Ok(())
}

const FLAG_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"flag":{"type":"integer","description":"1 pick, -1 reject, 0 clear."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","flag"]}"#;
const PILE_SET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"uuid":{"type":["string","null"],"description":"The pile; null makes a new one."},"images":{"type":["array","null"],"items":{"type":"string"},"description":"Its frames (filenames); null dissolves the pile."},"actor":{"type":"string"}},"required":["path"]}"#;
const PILE_NAME_PARAMS: &str = r#"{"type":"object","properties":{"key":{"type":"string","description":"The grouping key, <collection dir>|<anchor filename>."},"name":{"type":["string","null"],"description":"Empty or null clears the name."},"actor":{"type":"string"}},"required":["key"]}"#;
const PILE_ORDER_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"order":{"type":"array","items":{"type":"object"},"description":"Top-level elements in their new order: {\"pile\": uuid} or {\"photo\": filename}."},"actor":{"type":"string"}},"required":["path","order"]}"#;
const PILE_RESET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"params":{"type":"object","description":"Grouping parameters."},"actor":{"type":"string"}},"required":["path"]}"#;
const COVER_PARAMS: &str = r#"{"type":"object","properties":{"collection":{"type":"string"},"cover":{"type":["string","null"],"description":"The frame path to pin; empty or null unpins."},"actor":{"type":"string"}},"required":["collection"]}"#;
const DEVELOP_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string"},"before":{"type":"object","description":"The edit before the gesture."},"after":{"type":"object","description":"The edit after it."},"actor":{"type":"string"}},"required":["path","before","after"]}"#;
const HISTORY_PARAMS: &str = r#"{"type":"object","properties":{"scope":{"type":"string","description":"'library' (default)."},"image":{"type":"string","description":"A photo path: that photo's Develop history instead."},"actor":{"type":"string"}}}"#;

/// Every command. One row per thing the app can be told to do.
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "photo.flag.set",
        label: "Set flag",
        menu: &[],
        keys: &[], // P/X/U are one command with three values: bindings arrive with B3
        params: FLAG_PARAMS,
        enabled: always,
        run: |c| flag::handle(c.cat, c.msg),
        mcp: false,
    },
    CommandSpec {
        id: "pile.set",
        label: "Edit stack",
        menu: &[],
        keys: &[],
        params: PILE_SET_PARAMS,
        enabled: always,
        run: |c| pile::handle(c.cat, c.msg, &crate::mutations::read_piles),
        mcp: false,
    },
    CommandSpec {
        id: "pile.name.set",
        label: "Name stack",
        menu: &[],
        keys: &[],
        params: PILE_NAME_PARAMS,
        enabled: always,
        run: |c| name::handle(c.cat, c.msg),
        mcp: false,
    },
    CommandSpec {
        id: "pile.order.set",
        label: "Reorder",
        menu: &[],
        keys: &[],
        params: PILE_ORDER_PARAMS,
        enabled: always,
        run: |c| order::handle(c.cat, c.msg, &crate::mutations::read_piles),
        mcp: false,
    },
    CommandSpec {
        id: "pile.reset",
        label: "Reset to drafts",
        menu: &[],
        keys: &[],
        params: PILE_RESET_PARAMS,
        enabled: always,
        run: |c| pile::handle_reset(c.cat, c.msg, &crate::mutations::scan),
        mcp: false,
    },
    CommandSpec {
        id: "pile.cover.set",
        label: "Set collection cover",
        menu: &[],
        keys: &[],
        params: COVER_PARAMS,
        enabled: always,
        run: |c| cover::handle(c.cat, c.msg, &crate::mutations::describe),
        mcp: false,
    },
    CommandSpec {
        id: "develop.set",
        label: "Develop edit",
        menu: &[],
        keys: &[],
        params: DEVELOP_PARAMS,
        enabled: always,
        run: |c| develop::handle(c.cat, c.msg),
        mcp: false,
    },
    CommandSpec {
        id: "history.undo",
        label: "Undo",
        menu: &[],
        keys: &["ctrl+z"],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, false),
        mcp: false,
    },
    CommandSpec {
        id: "history.redo",
        label: "Redo",
        menu: &[],
        keys: &["ctrl+shift+z", "ctrl+y"],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, true),
        mcp: false,
    },
];

/// The row for an id.
pub fn find(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// The receiver behind every row: check the command is enabled, then run it.
pub fn execute(spec: &CommandSpec, cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let ctx = Ctx { cat, msg };
    (spec.enabled)(&ctx)?;
    (spec.run)(&ctx)
}

/// What a UI or an agent is told about the commands: id, label, keys, schema.
pub fn list() -> Value {
    Value::Array(
        COMMANDS
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "label": c.label,
                    "menu": c.menu,
                    "keys": c.keys,
                    "params": serde_json::from_str::<Value>(c.params).unwrap_or(Value::Null),
                    "mcp": c.mcp,
                })
            })
            .collect(),
    )
}

/// The receivers live for the life of the process.
static RECEIVERS: OnceLock<Vec<Receiver>> = OnceLock::new();

/// Register one receiver per row. Call once, after the catalog is open.
pub fn init(cat: Arc<Catalog>) {
    let receivers = COMMANDS
        .iter()
        .map(|spec| {
            let cat = cat.clone();
            bus().receive(spec.id, move |m| execute(spec, &cat, m))
        })
        .collect();
    let _ = RECEIVERS.set(receivers);
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERBS: &str = "set|add|remove|open|close|toggle|select|undo|redo|reset|list|get|run|search|render";

    fn well_named(id: &str) -> bool {
        let verbs: Vec<&str> = VERBS.split('|').collect();
        let parts: Vec<&str> = id.split('.').collect();
        parts.len() >= 2
            && verbs.contains(parts.last().unwrap())
            && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase()))
    }

    #[test]
    fn ids_follow_the_naming_rule_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for c in COMMANDS {
            assert!(well_named(c.id), "'{}' is not resource[.property].verb with a verb from the list", c.id);
            assert!(seen.insert(c.id), "'{}' appears twice", c.id);
        }
        assert!(!well_named("flag/set") && !well_named("photo.flag") && !well_named("photo.Flag.set"));
    }

    /// Every request the UI sends names a command, and so has a receiver.
    #[test]
    fn every_ui_request_topic_is_a_command() {
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
        let mut sent = Vec::new();
        for entry in std::fs::read_dir(&ui).unwrap() {
            let p = entry.unwrap().path();
            if p.extension().map_or(false, |e| e == "js") {
                let text = std::fs::read_to_string(&p).unwrap();
                let mut rest = text.as_str();
                while let Some(i) = rest.find("Bus.request(") {
                    rest = &rest[i + "Bus.request(".len()..];
                    // A literal topic, or `cond ? "a" : "b"`: every string literal up to the payload.
                    let head: String = rest.chars().take_while(|c| *c != '{' && *c != ')').collect();
                    for lit in head.split('"').skip(1).step_by(2) {
                        sent.push((p.file_name().unwrap().to_string_lossy().into_owned(), lit.to_string()));
                    }
                }
            }
        }
        assert!(sent.len() >= 10, "the scan found the UI's requests: {sent:?}");
        let orphans: Vec<_> = sent.iter().filter(|(_, t)| find(t).is_none()).collect();
        assert!(orphans.is_empty(), "UI requests that are not commands: {orphans:?}");
    }

    #[test]
    fn every_spec_schema_is_valid_json_and_an_object_schema() {
        for c in COMMANDS {
            let v: Value = serde_json::from_str(c.params).unwrap_or_else(|e| panic!("{}: {e}", c.id));
            assert_eq!(v["type"], "object", "{}", c.id);
        }
    }

    #[test]
    fn a_disabled_command_returns_its_reason_and_does_not_run() {
        fn never(_: &Ctx) -> Result<(), String> {
            Err("not now".into())
        }
        fn boom(_: &Ctx) -> Result<Value, String> {
            panic!("ran a disabled command")
        }
        let spec = CommandSpec { id: "x.y.set", label: "", menu: &[], keys: &[], params: "{}", enabled: never, run: boom, mcp: false };
        let d = std::env::temp_dir().join(format!("sl-cmd-disabled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
        let msg = Message::backend("x.y.set", json!({}));
        assert_eq!(execute(&spec, &cat, &msg), Err("not now".to_string()));
    }

    #[test]
    fn execute_runs_the_row_and_records_one_history_entry_per_change_and_none_for_a_no_op() {
        let d = std::env::temp_dir().join(format!("sl-cmd-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None, None).unwrap().0;
        let spec = find("photo.flag.set").unwrap();
        let send = |flag: i64| {
            let m = Message::backend("photo.flag.set", json!({"paths": ["c:/shoot/a.cr3"], "flag": flag}));
            execute(spec, &cat, &m).unwrap()
        };
        let n = |c: &Catalog| c.history_list("library", 10).unwrap().len();
        assert_eq!(send(1)["count"], 1);
        assert_eq!(n(&cat), 1);
        assert_eq!(send(1)["count"], 0, "the second identical request changes nothing");
        assert_eq!(n(&cat), 1, "...and is not an undo step");
        assert_eq!(send(-1)["count"], 1);
        assert_eq!(n(&cat), 2);
    }
}

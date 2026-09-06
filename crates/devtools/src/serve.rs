//! The MCP side of the standalone server: `initialize`, `ping`, `tools/list`
//! and `tools/call` for the `dev_` tools, as JSON-RPC values in and out. The
//! binary (`src/bin/storylight-dev-mcp.rs`) only reads lines and writes
//! replies; everything it answers is decided here.

use serde_json::{json, Value};

use crate::{call_at, resolve, DevSettings};

/// The tool definitions (name, description, input schema), compiled in.
pub const TOOLS_JSON: &str = include_str!("../tools.json");

pub const SERVER_NAME: &str = "storylight-dev";

/// The server's version with its build stamp (`DEVMCP_BUILT`, set by build.rs),
/// so a copy installed long ago shows its age in the handshake.
pub fn server_version() -> String {
    format!("{} (built {})", env!("CARGO_PKG_VERSION"), env!("DEVMCP_BUILT"))
}

pub fn tools() -> Value {
    serde_json::from_str(TOOLS_JSON).expect("crates/devtools/tools.json is valid JSON")
}

fn is_tool(name: &str) -> bool {
    tools().as_array().is_some_and(|ts| ts.iter().any(|t| t["name"] == name))
}

fn tool_error(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

/// What a client is told when no repo was found: how to point the server at one.
fn no_repo(why: &str) -> String {
    format!(
        "{why}\nThis server found no git repository for Storylight. Start it from inside the repo (a worktree is fine), or give it one with --repo <folder> or the STORYLIGHT_REPO environment variable."
    )
}

/// The reply to one request, or `None` for a notification (which gets none).
/// `s` says where the repo is; `s.dev_mode` is ignored (nothing is refused for it here).
pub fn respond(msg: &Value, s: &DevSettings) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    if id.is_null() {
        return None; // notifications/initialized, cancelled, ...
    }
    let ok = |result: Value| Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    let err = |code: i64, message: String| Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
    match msg.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => {
            let ver = msg.pointer("/params/protocolVersion").cloned().unwrap_or_else(|| json!("2025-06-18"));
            ok(json!({
                "protocolVersion": ver,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": SERVER_NAME, "version": server_version() }
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !is_tool(name) {
                return err(-32602, format!("Unknown tool: {}", if name.is_empty() { "<none>" } else { name }));
            }
            let args = msg.pointer("/params/arguments");
            let s = s.normalised();
            let result = match resolve(&s) {
                Err(e) => Err(no_repo(&e)),
                Ok(paths) => call_at(&paths, s.max_builds, name, args),
            };
            match result {
                Ok(v) => ok(v),
                // A tool-level failure is tool output, not a protocol error: the
                // model should read the reason and adapt.
                Err(e) => ok(tool_error(e)),
            }
        }
        other => err(-32601, format!("Method not found: {other}")),
    }
}

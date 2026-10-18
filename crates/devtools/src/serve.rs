//! The MCP side of the standalone server: `initialize`, `ping`, `tools/list`
//! and `tools/call` for the dev tools, as JSON-RPC values in and out. The
//! binary (`src/bin/storylight-dev-mcp.rs`) only reads lines and writes
//! replies; everything it answers is decided here.

use serde_json::{json, Value};

use crate::{call_at, resolve, DevSettings};

/// The tool definitions (name, description, input schema), compiled in.
pub const TOOLS_JSON: &str = include_str!("../tools.json");

pub const SERVER_NAME: &str = "storylight-dev";

/// The server's version with the commit it was built from and its build stamp
/// (`DEVMCP_GIT_SHA`, `DEVMCP_GIT_DIRTY` and `DEVMCP_BUILT`, set by build.rs), so a
/// copy installed long ago shows its age and its commit in the handshake:
/// `0.1.0 (a1b2c3d+dirty, built 2026-09-12 19:54 UTC)`.
pub fn server_version() -> String {
    let git = git_label(Some(env!("DEVMCP_GIT_SHA")), env!("DEVMCP_GIT_DIRTY") == "1");
    format!("{} ({git}, built {})", env!("CARGO_PKG_VERSION"), env!("DEVMCP_BUILT"))
}

/// The short sha, with `+dirty` when the working tree had uncommitted changes, or
/// `unknown sha` when the build found none (no git, not a checkout): anything that
/// is not 7 to 40 lowercase hex digits is no sha.
pub fn git_label(sha: Option<&str>, dirty: bool) -> String {
    match sha.filter(|s| (7..=40).contains(&s.len()) && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))) {
        Some(s) if dirty => format!("{s}+dirty"),
        Some(s) => s.to_string(),
        None => "unknown sha".to_string(),
    }
}

pub fn tools() -> Value {
    serde_json::from_str(TOOLS_JSON).expect("crates/devtools/tools.json is valid JSON")
}

/// Whether `name` is shaped as JW chose for the tools (2026-09-06, "yes
/// consistency"): noun first, verb last, no prefix. Lowercase words joined by
/// `_`, at least two, the last one `add`, `set` or `list`.
pub fn is_tool_name_shape(name: &str) -> bool {
    let words: Vec<&str> = name.split('_').collect();
    words.len() >= 2
        && words.iter().all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
        && matches!(words[words.len() - 1], "add" | "set" | "list")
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

#[cfg(test)]
mod tests {
    use super::*;

    /// #618: the handshake's sha names the commit the server was built from. It was stale after a commit that changed no file of the crate,
    /// because build.rs reran only when cargo rescanned the package; it now also watches HEAD, the branch's ref and packed-refs (in a
    /// linked worktree, the git dir's HEAD). A test binary built before a later commit is rebuilt by it, so this holds without touching
    /// anything. Skips outside a git checkout. (The app's own stamp has the same test, #401.)
    #[test]
    fn the_stamp_names_the_commit_the_server_was_built_from() {
        let Ok(out) = std::process::Command::new("git").args(["rev-parse", "--short", "HEAD"]).current_dir(env!("CARGO_MANIFEST_DIR")).output() else { return };
        if !out.status.success() {
            return;
        }
        let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert_eq!(env!("DEVMCP_GIT_SHA"), head, "the stamp is from an older commit than HEAD");
        assert!(server_version().contains(&head), "and the handshake carries it: {}", server_version());
    }

    #[test]
    fn every_tool_name_is_noun_first_and_verb_last() {
        let names: Vec<String> = tools().as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names.len(), 17, "{names:?}");
        let bad: Vec<&String> = names.iter().filter(|n| !is_tool_name_shape(n)).collect();
        assert!(bad.is_empty(), "tool names must match ^[a-z]+(_[a-z]+)*_(add|set|list)$: {bad:?}");
        let mut seen = std::collections::HashSet::new();
        assert!(names.iter().all(|n| seen.insert(n)), "a tool is listed twice: {names:?}");
    }

    /// #567: what the version says about the checkout it was built from.
    #[test]
    fn the_git_label_names_the_sha_and_whether_the_tree_was_dirty() {
        assert_eq!(git_label(Some("a1b2c3d"), false), "a1b2c3d");
        assert_eq!(git_label(Some("a1b2c3d"), true), "a1b2c3d+dirty");
        assert_eq!(git_label(Some("A1B2C3D4E5F6"), false), "unknown sha", "a sha is lowercase hex");
        for not_a_sha in [None, Some(""), Some("abc"), Some("not a sha"), Some("a1b2c3dzz")] {
            assert_eq!(git_label(not_a_sha, true), "unknown sha", "{not_a_sha:?}: nothing to say about a tree with no sha");
        }
    }

    #[test]
    fn the_name_shape_rejects_what_it_should() {
        for good in ["todo_list", "todo_add", "todo_set", "build_lease_add", "schema_claim_list"] {
            assert!(is_tool_name_shape(good), "{good}");
        }
        for bad in ["dev_list_todo", "list_todo", "todo_get", "todo", "list", "todo_List", "todo__add", "_add", "todo_add_", "todo-add", "todo_update"] {
            assert!(!is_tool_name_shape(bad), "{bad}");
        }
    }
}

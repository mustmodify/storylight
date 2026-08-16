//! The live "what screen is the user on" state, kept by the running app and read
//! by the **in-process** MCP server (app/src-tauri/src/mcp.rs). The webview
//! reports it via a Tauri command; the MCP `current_screen_type` tool reads this
//! cell directly.
//!
//! It used to be served to a separate `storylight.exe --mcp` process over a
//! named pipe (`\\.\pipe\storylight-ui`). That process is gone — the MCP server
//! now lives in the app, so the reader shares this cell and no pipe is needed.

use std::sync::{Arc, Mutex};

/// The screen the UI last reported, as the JSON the MCP tool echoes verbatim.
/// `None` until the webview reports for the first time.
pub type Shared = Arc<Mutex<Option<String>>>;

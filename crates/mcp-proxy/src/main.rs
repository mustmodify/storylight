//! `storylight-mcp` — the thin MCP relay.
//!
//! Claude Code spawns this tiny binary as its MCP server. The real server — tools,
//! catalog reads, the current screen — lives in the running Storylight app, behind
//! an MCP named pipe. This relay forwards every request the app owns (`tools/list`,
//! `tools/call`, …) to that pipe, so there is never a second copy of the app,
//! nothing here opens the catalog, and this binary never locks `storylight.exe`.
//!
//! It answers exactly two things itself, and only so it can survive the app not
//! being up yet:
//!   * the `initialize` handshake — a local, app-independent reply. Without this a
//!     relay spawned while the app is down would fail its handshake and Claude Code
//!     would mark the whole server dead for the session (it never respawns one). By
//!     answering here we stay connected and pick the pipe up the moment the app
//!     appears, mid-session.
//!   * `tools/list` *only while the app is down* — a static fallback copy of the
//!     app's schemas, so the tools are visible and callable the instant the app
//!     comes up. When the app is up we forward the real list; and on the first
//!     forward after a down spell we send `notifications/tools/list_changed`, which
//!     Claude Code honors mid-session, so the fallback is replaced by the app's own
//!     list and any schema drift self-heals. The fallback is the sole duplication
//!     of app knowledge here; its source of truth is `tools()` in
//!     `app/src-tauri/src/mcp.rs` — keep them in step (drift only shows while the
//!     app is down, and the notification corrects it).
//!
//! The relay never exits on a missing or broken pipe — only when its own stdin
//! closes (Claude Code gone). The app hosts one client at a time and re-accepts
//! after each disconnect, and its request handling is stateless per message, so
//! reconnecting across an app restart needs no session state on either side.
//!
//! Windows for now; a Unix port swaps the pipe path for a socket at this one seam.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};

use serde_json::{json, Value};

/// Must match the app's `serve_pipe` (app/src-tauri/src/mcp.rs). NT object
/// namespace, so it is not affected by the MSIX %APPDATA% redirection.
const PIPE: &str = r"\\.\pipe\storylight-mcp";

const APP_DOWN: &str = "Storylight is not running. Open the Storylight app and try \
    again — the tools live in the running app; this relay stays connected and reaches \
    them the moment it is up.";

/// Fallback answer to `tools/list` while the app is down. Byte-for-byte the array
/// the app's `tools()` returns at this version; kept in step with it by hand. Used
/// only when the pipe cannot be reached — a live app always serves its own list,
/// and a `tools/list_changed` notification refreshes the client off this the first
/// time the app answers.
const TOOLS_FALLBACK: &str = r#"[{"description":"Report which screen the running Storylight app is currently showing: 'welcome' (Home), 'import', 'collections' (the library root list), 'collection' (one collection open), 'stack' (a pile drawer open over a collection), or 'develop'. Returns 'unknown' with the reason when the app is not running or has not reported yet.","inputSchema":{"additionalProperties":false,"properties":{},"type":"object"},"name":"current_screen_type"},{"description":"List the collections (shoots) in the Storylight catalog with the id each is addressed by. Start here to get a collection_id.","inputSchema":{"additionalProperties":false,"properties":{},"type":"object"},"name":"list_collections"},{"description":"List the contact sheets available for a collection - one per kept stack (pile), with its stack_id, name and frame count. Pass a stack_id to get_sheet to see the images. Only KEPT stacks are listed: a draft stack is the clustering pass's suggestion, recomputed on every scan and never stored, so it has no id to address.","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"}},"required":["collection_id"],"type":"object"},"name":"list_catalog_sheets"},{"description":"For one collection, compare each frame's EXIF capture time against its filesystem mtime, and say whether any difference looks like a copy or like a camera set to another clock. Storylight currently dates a collection by mtime, which is correct for anything imported from a card (the camera stamps it) and wrong for anything that arrived by a plain copy, a Lightroom export or a restore. Read-only: this diagnoses a wrong date on a tile, it does not change any file.","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"},"limit":{"description":"How many frames to list individually (default 20). The drift summary always covers the whole collection.","type":"integer"}},"required":["collection_id"],"type":"object"},"name":"list_capture_times"},{"description":"Render a contact sheet for one stack and return it as an image plus a text key mapping each numbered tile to its filename. Tiles are numbered in reading order; refer to frames by that number or by filename. Existing pick/reject flags are drawn on each tile.","inputSchema":{"additionalProperties":false,"properties":{"stack_id":{"description":"The stack's id from list_catalog_sheets (a uuid).","type":"string"},"tile":{"description":"Pixel size of each tile (default 420). Bigger tiles mean fewer usable per sheet: vision models downscale an upload to roughly 1.15 MP.","type":"integer"}},"required":["stack_id"],"type":"object"},"name":"get_sheet"},{"description":"Rank one stack's (pile's) frames best-first by their composite rank_score and flag the suggested winner. rank_score (0-4) weights sharpness .60 / exposure .20 / contrast .12 / colourfulness .08 (docs/design/best-of-stack.md); it separates two acceptable frames ('which is best?'), unlike the acceptability score ('is it usable?'), which is shown alongside. Use it to pick the keeper out of a burst. Reads the frame files (with a cached sharpness read), so a cold cache on a large pile can take a few seconds.","inputSchema":{"additionalProperties":false,"properties":{"limit":{"description":"How many frames to list (default 100).","type":"integer"},"stack_id":{"description":"The stack's id from list_catalog_sheets (a uuid).","type":"string"}},"required":["stack_id"],"type":"object"},"name":"rank_stack"},{"description":"Report the quality metrics for one or more named frames in a collection: the acceptability score (0-4, the weakest-issue 'is it usable?' number) with its issue breakdown (e.g. 'soft'), plus the ranking sub-scores (sharpness, exposure, contrast, colourfulness) and the composite rank_score. Use it to check whether a specific frame is sharp/usable before adding it to a selection. Decodes each frame (cached).","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"},"filenames":{"description":"Frame filenames within the collection (e.g. '_T1A7392.CR3').","items":{"type":"string"},"type":"array"}},"required":["collection_id","filenames"],"type":"object"},"name":"get_frame_metrics"},{"description":"List a collection's frames with their pick/reject flag and camera-fact tags (wide/tall/low-light/night), optionally filtered by flag. Fast - catalog only, no image decode - so use it to enumerate or filter a shoot programmatically, then get per-frame quality from get_frame_metrics or rank_stack. Flags and tags exist only after the collection has been opened in the app at least once.","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"},"flag":{"description":"Filter: 'pick', 'reject', 'unflagged', or 'any' (default).","type":"string"},"limit":{"description":"How many frames to list (default 200). The total is always reported.","type":"integer"}},"required":["collection_id"],"type":"object"},"name":"list_frames"},{"description":"Export named frames as orientation-corrected JPEGs at a chosen size, written to a directory, returning the written file paths. This is an image-processing verb (there is no resource behind 'render at this size'). Uses the camera's embedded preview where present, else a raw decode; never upscales past the source. Handy for pulling web-ready copies of your picks straight out of the raws.","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"},"filenames":{"description":"Frame filenames within the collection to render.","items":{"type":"string"},"type":"array"},"long_edge":{"description":"Longest-edge pixels of each output (default 2048; never upscales past the source preview).","type":"integer"},"out_dir":{"description":"Directory to write the JPEGs into (created if needed). Defaults to a temp folder; the reply lists the absolute paths.","type":"string"}},"required":["collection_id","filenames"],"type":"object"},"name":"render_frames"},{"description":"Update fields on one or more frames, given as an `updates` patch object so the tool stays extensible (more fields later without a new signature). Today `updates` supports flag: 'pick', 'reject', or null to clear - the P/X/U cull, from an assistant; any other key is reported, not applied. Writes the catalog flag (queued for the XMP sidecar) and fires the same event the culling UI does, so a running app repaints; reversible. This is the one MCP tool that changes your library - use it only when you mean to.","inputSchema":{"additionalProperties":false,"properties":{"collection_id":{"description":"The collection's id from list_collections (a uuid).","type":"string"},"filenames":{"description":"Frame filenames within the collection to update.","items":{"type":"string"},"type":"array"},"sequence_id":{"description":"Optional: reuse a sequence id (from a prior update_frame reply) to chain related changes onto one sequence; if omitted, a fresh one is minted.","type":"integer"},"updates":{"description":"Fields to set on each frame. Supported now: flag. Unknown fields are reported, not applied.","properties":{"flag":{"description":"'pick', 'reject', or null (also 'clear'/'unflagged') to remove the flag.","type":["string","null"]}},"type":"object"}},"required":["collection_id","filenames","updates"],"type":"object"},"name":"update_frame"}]"#;

/// A duplex connection to the app's pipe: a buffered reader for line-framed replies
/// and a second handle to write requests.
struct Pipe {
    reader: BufReader<File>,
    writer: File,
}

impl Pipe {
    fn connect() -> io::Result<Pipe> {
        let file = OpenOptions::new().read(true).write(true).open(PIPE)?;
        let writer = file.try_clone()?;
        Ok(Pipe { reader: BufReader::new(file), writer })
    }

    /// Send one request line and read its single reply line (returned with its
    /// trailing newline). The app answers every request with exactly one line and
    /// never pushes unsolicited messages, so this stays in lock-step.
    fn request(&mut self, line: &str) -> io::Result<String> {
        self.writer.write_all(line.as_bytes())?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()?;
        let mut reply = String::new();
        if self.reader.read_line(&mut reply)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "pipe closed"));
        }
        Ok(reply)
    }
}

/// Forward `line` to the app, (re)connecting as needed. One reconnect retry covers
/// an app that restarted since the last request; a failure here means it is down.
fn forward(slot: &mut Option<Pipe>, line: &str) -> io::Result<String> {
    let mut last = None;
    for _ in 0..2 {
        if slot.is_none() {
            *slot = Some(Pipe::connect()?);
        }
        match slot.as_mut().unwrap().request(line) {
            Ok(reply) => return Ok(reply),
            Err(e) => {
                *slot = None; // drop the broken handle and try one fresh connect
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::Other, "pipe unavailable")))
}

fn send(out: &mut impl Write, msg: &Value) {
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    send(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn error(out: &mut impl Write, id: &Value, code: i32, message: &str) {
    send(out, &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
}

fn main() {
    let stdin = io::stdin();
    let mut out = io::stdout();

    let mut pipe: Option<Pipe> = None;
    // Whether we have answered tools/list from the fallback because the app was
    // down, and so still owe the client a refresh once the app answers for real.
    let mut owes_refresh = false;

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break }; // stdin closed: Claude Code is gone
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                send(&mut out, &json!({
                    "jsonrpc": "2.0", "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error" }
                }));
                continue;
            }
        };

        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");

        // Notifications (no id) never get a reply. The app acts on none the client
        // sends (initialized, cancelled, …), so we drop them rather than forward.
        if id.is_null() {
            continue;
        }

        match method {
            // Answered locally so the relay's handshake never depends on the app.
            // We advertise listChanged because we send that notification ourselves.
            "initialize" => {
                let ver = msg
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .cloned()
                    .unwrap_or_else(|| json!("2025-06-18"));
                reply(&mut out, &id, json!({
                    "protocolVersion": ver,
                    "capabilities": { "tools": { "listChanged": true } },
                    "serverInfo": { "name": "storylight", "version": env!("CARGO_PKG_VERSION") }
                }));
            }
            "ping" => reply(&mut out, &id, json!({})),

            // Everything the app owns is forwarded. While it is down we keep the
            // session alive with a fallback list / a readable tool error.
            _ => match forward(&mut pipe, line) {
                Ok(app_reply) => {
                    let _ = out.write_all(app_reply.as_bytes()); // already newline-terminated
                    let _ = out.flush();
                    if owes_refresh {
                        // The app is back: replace our fallback schemas with its own.
                        send(&mut out, &json!({
                            "jsonrpc": "2.0", "method": "notifications/tools/list_changed"
                        }));
                        owes_refresh = false;
                    }
                }
                Err(_) => match method {
                    "tools/list" => {
                        owes_refresh = true;
                        let tools: Value = serde_json::from_str(TOOLS_FALLBACK)
                            .expect("TOOLS_FALLBACK is valid JSON");
                        reply(&mut out, &id, json!({ "tools": tools }));
                    }
                    // A tool call while down is tool output, not a protocol error,
                    // so the model reads the reason and can retry once the app is up.
                    "tools/call" => reply(&mut out, &id, json!({
                        "content": [{ "type": "text", "text": APP_DOWN }],
                        "isError": true
                    })),
                    _ => error(&mut out, &id, -32603, APP_DOWN),
                },
            },
        }
    }
}

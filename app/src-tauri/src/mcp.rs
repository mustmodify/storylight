//! MCP server (stdio transport) — `storylight.exe --mcp`.
//!
//! Claude Code launches the app with this flag as a subprocess and speaks
//! JSON-RPC 2.0 over stdin/stdout, one JSON object per line. `main` branches
//! here before Tauri is touched, so no window is created.
//!
//! It lives in the app binary rather than a script or a side binary because
//! that is the one executable a Storylight install is guaranteed to have.
//! A `windows_subsystem = "windows"` build still does piped stdio — the
//! subsystem flag only decides whether Windows allocates a console — so the
//! release build serves this identically to the debug build.
//!
//! Deliberately silent: no applog init, no file writes, no window. This
//! process is spawned by Claude Code and therefore inherits its MSIX package
//! identity, so anything it wrote under %APPDATA% would land in a redirected
//! container the user's own app never reads
//! (docs/incident-2026-08-08-appdata-and-review.md).
//!
//! It reaches the running window over a named pipe — see `uistate`.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use storylight_ingest::pathkey;

use crate::uistate;

const SCREENS: [&str; 6] =
    ["welcome", "import", "collections", "collection", "stack", "develop"];

/// The answer to `current_screen_type`, as a sentence. Never fails: "the app
/// isn't running" is a normal answer, not an error. Because the answer comes
/// off a live pipe rather than a file, there is no staleness to reason about
/// — either the running app replies, or nothing is listening.
fn current_screen() -> String {
    let Some(raw) = uistate::query() else {
        return "unknown — Storylight is not running (nothing is listening on its UI pipe). Launch the app and navigate once."
            .into();
    };
    let v: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => return format!("unknown — the app sent something unreadable ({e})."),
    };

    let screen = v.get("screen").and_then(|s| s.as_str()).unwrap_or("");
    if !SCREENS.contains(&screen) {
        if screen.is_empty() {
            return "unknown — the app is running but has not reported a screen yet.".into();
        }
        return format!("unknown — the app reported an unrecognized screen ({screen:?}).");
    }
    match v.get("detail").and_then(|d| d.as_str()) {
        Some(d) if !d.is_empty() => format!("{screen} ({d})"),
        _ => screen.to_string(),
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "current_screen_type",
            "description":
                "Report which screen the running Storylight app is currently showing: 'welcome' (Home), 'import', 'collections' (the library root list), 'collection' (one collection open), 'stack' (a pile drawer open over a collection), or 'develop'. Returns 'unknown' with the reason when the app is not running or has not reported yet.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "list_collections",
            "description":
                "List the collections (shoots) in the Storylight catalog with the id each is addressed by. Start here to get a collection_id.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "list_catalog_sheets",
            "description":
                "List the contact sheets available for a collection - one per kept stack (pile), with its stack_id, name and frame count. Pass a stack_id to get_sheet to see the images. Only KEPT stacks are listed: a draft stack is the clustering pass's suggestion, recomputed on every scan and never stored, so it has no id to address.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": {
                        "type": "string",
                        "description": "The collection's id from list_collections (a uuid)."
                    }
                },
                "required": ["collection_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_capture_times",
            "description":
                "For one collection, compare each frame's EXIF capture time against its filesystem mtime, and say whether any difference looks like a copy or like a camera set to another clock. Storylight currently dates a collection by mtime, which is correct for anything imported from a card (the camera stamps it) and wrong for anything that arrived by a plain copy, a Lightroom export or a restore. Read-only: this diagnoses a wrong date on a tile, it does not change any file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": {
                        "type": "string",
                        "description": "The collection's id from list_collections (a uuid)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "How many frames to list individually (default 20). The drift summary always covers the whole collection."
                    }
                },
                "required": ["collection_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_sheet",
            "description":
                "Render a contact sheet for one stack and return it as an image plus a text key mapping each numbered tile to its filename. Tiles are numbered in reading order; refer to frames by that number or by filename. Existing pick/reject flags are drawn on each tile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stack_id": {
                        "type": "string",
                        "description": "The stack's id from list_catalog_sheets (a uuid)."
                    },
                    "tile": {
                        "type": "integer",
                        "description":
                            "Pixel size of each tile (default 420). Bigger tiles mean fewer usable per sheet: vision models downscale an upload to roughly 1.15 MP."
                    }
                },
                "required": ["stack_id"],
                "additionalProperties": false
            }
        }
    ])
}

/// Open the catalog from this short-lived process.
///
/// The `--mcp` process is not the GUI, and does not need to be: SQLite in WAL
/// mode lets a reader work while the app writes, which is exactly why the
/// catalog is in WAL. Only `current_screen_type` needs the running window,
/// because "what is on screen" exists nowhere else.
fn catalog() -> Result<storylight_catalog::Catalog, String> {
    storylight_catalog::Catalog::open_default()
        .map(|(c, _)| c)
        .map_err(|e| format!("could not open the catalog: {e}"))
}

fn text_reply(body: String) -> Value {
    json!({ "content": [{ "type": "text", "text": body }] })
}

fn list_collections() -> Result<Value, String> {
    let cat = catalog()?;
    let rows = cat.collections_with_ids().map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(text_reply("The catalog has no collections yet.".into()));
    }
    let mut out = String::from("collection_id | name | path
");
    for (uuid, path, name) in rows {
        out.push_str(&format!("{uuid} | {name} | {}
", pathkey::display(&path)));
    }
    Ok(text_reply(out))
}

fn list_catalog_sheets(collection_id: &str) -> Result<Value, String> {
    let cat = catalog()?;
    let Some(row) = cat.collection_row_for_uuid(collection_id).map_err(|e| e.to_string())? else {
        return Err(format!("No collection with id {collection_id}. Use list_collections."));
    };
    let piles = cat.piles_with_ids(row).map_err(|e| e.to_string())?;
    if piles.is_empty() {
        return Ok(text_reply(
            "No kept stacks in this collection, so there are no sheets. Only stacks the user kept - by naming one, or carving it out by hand - are stored and addressable; draft stacks from the clustering pass are not."
                .into(),
        ));
    }
    let mut out = format!("{} sheet(s) for collection {collection_id}:
", piles.len());
    for (uuid, name, files) in piles {
        out.push_str(&format!(
            "stack_id {uuid} | {} | {} frames
",
            name.unwrap_or_else(|| String::from("(unnamed)")),
            files.len()
        ));
    }
    Ok(text_reply(out))
}

/// Resolve a collection uuid to the folder it lives in.
fn collection_dir(cat: &storylight_catalog::Catalog, collection_id: &str) -> Result<String, String> {
    let rows = cat.collections_with_ids().map_err(|e| e.to_string())?;
    rows.into_iter()
        .find(|(uuid, ..)| uuid == collection_id)
        .map(|(_, path, _)| path)
        .ok_or_else(|| format!("No collection with id {collection_id}. Use list_collections."))
}

fn fmt_stamp(secs: Option<i64>) -> String {
    use chrono::TimeZone;
    match secs.and_then(|s| chrono::Local.timestamp_opt(s, 0).single()) {
        Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "-".into(),
    }
}

fn list_capture_times(collection_id: &str, limit: usize) -> Result<Value, String> {
    use storylight_ingest::capture;

    let cat = catalog()?;
    let dir = collection_dir(&cat, collection_id)?;
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("could not read {}: {e}", pathkey::display(&dir)))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && storylight_ingest::is_media_path(p))
        .collect();
    files.sort();
    if files.is_empty() {
        return Ok(text_reply(format!("{} holds no media files.", pathkey::display(&dir))));
    }

    let times: Vec<_> = files.iter().map(|p| capture::times_of(p)).collect();
    let drifted = times.iter().filter(|t| t.drifted(2)).count();
    let unreadable = times.iter().filter(|t| t.captured.is_none()).count();

    let mut out = format!(
        "{} - {} media files, {drifted} with an mtime that disagrees with EXIF, {unreadable} with no readable capture time.\n\nfilename | captured (EXIF) | mtime | drift\n",
        pathkey::display(&dir),
        files.len()
    );
    for t in times.iter().take(limit) {
        let drift = match (t.captured, t.mtime) {
            (Some(c), Some(m)) if (c - m).abs() > 2 => format!("{:+} s", m - c),
            (Some(_), Some(_)) => "ok".into(),
            _ => "-".into(),
        };
        out.push_str(&format!(
            "{} | {} | {} | {drift}\n",
            pathkey::display_name(&t.path),
            fmt_stamp(t.captured),
            fmt_stamp(t.mtime)
        ));
    }
    if times.len() > limit {
        out.push_str(&format!("... and {} more\n", times.len() - limit));
    }
    if drifted > 0 {
        out.push_str(
            "\nmtime is what dates this collection in the Library, so a drift here is what a wrong date on the tile looks like.\n",
        );
    }
    Ok(text_reply(out))
}

fn get_sheet(stack_id: &str, tile: u32) -> Result<Value, String> {
    use base64::Engine;
    let cat = catalog()?;
    let Some(pile) = cat.pile_by_uuid(stack_id).map_err(|e| e.to_string())? else {
        return Err(format!("No stack with id {stack_id}. Use list_catalog_sheets."));
    };
    if pile.paths.is_empty() {
        return Err(format!("Stack {stack_id} has no frames."));
    }

    // Flags come from the catalog so the sheet shows the culling already done.
    let dir = storylight_ingest::pathkey::parent(&pile.paths[0])
        .unwrap_or_default()
        .to_string();
    let flags = cat.flags_under(&dir).unwrap_or_default();
    let frames = storylight_library::sheet::frames_from_paths(&pile.paths, &|p: &str| {
        flags.get(&p.to_ascii_lowercase()).copied().unwrap_or(0)
    });

    let title = format!(
        "{} - {} ({} frames)",
        pile.collection_name,
        pile.name.clone().unwrap_or_else(|| String::from("unnamed stack")),
        frames.len()
    );
    let cols = storylight_library::sheet::default_cols(frames.len());
    let sheet = storylight_library::sheet::render(&frames, &title, tile, cols)
        .map_err(|e| format!("could not render the sheet: {e}"))?;

    let mut key = format!("{title}
{} columns, reading order:
", sheet.cols);
    for (n, name) in &sheet.index {
        key.push_str(&format!("{n}. {name}
"));
    }
    if !sheet.undecodable.is_empty() {
        key.push_str(&format!(
            "
Shown as placeholders, not decodable: {}
",
            sheet.undecodable.join(", ")
        ));
    }

    Ok(json!({ "content": [
        { "type": "text", "text": key },
        {
            "type": "image",
            "mimeType": "image/jpeg",
            "data": base64::engine::general_purpose::STANDARD.encode(&sheet.jpeg)
        }
    ]}))
}

/// Build the reply to one request, or `None` for a notification (which must
/// never be answered — an id-less message gets no response at all).
fn respond(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let is_notification = matches!(id, None | Some(Value::Null));

    let ok = |result: Value| Some(json!({"jsonrpc":"2.0","id":id,"result":result}));
    let err = |code: i32, message: String| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    };

    match method {
        "initialize" => {
            // Echo the client's protocol version when it names one.
            let ver = msg
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .cloned()
                .unwrap_or_else(|| json!("2025-06-18"));
            ok(json!({
                "protocolVersion": ver,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "storylight", "version": env!("CARGO_PKG_VERSION") }
            }))
        }
        "tools/list" => ok(json!({ "tools": tools() })),
        "tools/call" => {
            let params = msg.get("params");
            let name = params.and_then(|p| p.get("name")).and_then(|n| n.as_str());
            let args = params.and_then(|p| p.get("arguments"));
            let int = |k: &str| args.and_then(|a| a.get(k)).and_then(|v| v.as_i64());
            let text = |k: &str| args.and_then(|a| a.get(k)).and_then(|v| v.as_str());

            let result = match name {
                Some("current_screen_type") => Ok(text_reply(current_screen())),
                Some("list_collections") => list_collections(),
                Some("list_catalog_sheets") => match text("collection_id") {
                    Some(id) => list_catalog_sheets(id),
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("list_capture_times") => match text("collection_id") {
                    Some(id) => {
                        list_capture_times(id, int("limit").unwrap_or(20).clamp(1, 500) as usize)
                    }
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("get_sheet") => match text("stack_id") {
                    Some(id) => get_sheet(id, int("tile").unwrap_or(420).clamp(120, 1024) as u32),
                    None => Err("stack_id is required (see list_catalog_sheets).".into()),
                },
                other => {
                    return err(-32602, format!("Unknown tool: {}", other.unwrap_or("<none>")))
                }
            };
            match result {
                Ok(v) => ok(v),
                // A tool-level failure is tool output, not a protocol error:
                // the model should see the reason and adapt, not just fail.
                Err(e) => ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
            }
        }
        "ping" => ok(json!({})),
        _ if is_notification => None, // notifications/initialized, cancelled, ...
        _ => err(-32601, format!("Method not found: {method}")),
    }
}

/// Serve until stdin closes. Returns the process exit code.
pub fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => respond(&msg),
            Err(_) => Some(json!({
                "jsonrpc":"2.0","id":Value::Null,
                "error":{"code":-32700,"message":"Parse error"}
            })),
        };
        if let Some(reply) = reply {
            // A broken pipe means the client is gone; stop rather than spin.
            if writeln!(stdout, "{reply}").is_err() || stdout.flush().is_err() {
                return 0;
            }
        }
    }
    0
}

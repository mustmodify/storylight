//! MCP server — hosted **inside the running Storylight app**, reached over a
//! named pipe by the thin `storylight-mcp` relay (crates/mcp-proxy).
//!
//! The server logic lives here; [`serve_pipe`] runs it on a background thread of
//! the GUI process, using the app's own catalog handle and live UI-screen state.
//! Nothing spawns a second copy of the app (JW's requirement) — the relay is a
//! dependency-free byte pump, so it starts instantly, never opens the catalog,
//! and never locks `storylight.exe`. Because the reads happen in the user's own
//! app process, the MSIX %APPDATA% redirection that bites a spawned process does
//! not apply (docs/incident-2026-08-08-appdata-and-review.md).
//!
//! Transport: JSON-RPC 2.0, one JSON object per line, over
//! `\\.\pipe\storylight-mcp`. Server→client notifications ride the same pipe, so
//! the app can later forward bus events (e.g. "ranks ready") as MCP notifications
//! without the relay needing any logic.

use std::io::{BufRead, Write};
use std::sync::Arc;

use serde_json::{json, Value};

use storylight_catalog::Catalog;
use storylight_ingest::pathkey;

use crate::uistate;

/// What the pipe server needs to answer a request: the app's shared catalog
/// handle (reads only — WAL lets these run alongside the app's own writes) and
/// the live UI-screen state the webview keeps updated.
pub struct McpCtx {
    pub catalog: Arc<Catalog>,
    pub screen: uistate::Shared,
}

const SCREENS: [&str; 6] =
    ["welcome", "import", "collections", "collection", "stack", "develop"];

/// The answer to `current_screen_type`, as a sentence. Never fails: "the app
/// isn't running" is a normal answer, not an error. Because the answer comes
/// off a live pipe rather than a file, there is no staleness to reason about
/// — either the running app replies, or nothing is listening.
fn current_screen(screen: &uistate::Shared) -> String {
    // We run inside the app now, so "is it running" is always yes — just read the
    // live screen state directly instead of over a pipe.
    let raw = screen.lock().ok().and_then(|s| s.clone());
    let Some(raw) = raw else {
        return "unknown — the app is running but has not reported a screen yet. Navigate once."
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
        },
        {
            "name": "search_by_tag",
            "description":
                "Find photos carrying a tag, derived from what Storylight's index passes read — no model needed. CAMERA-FACT tags (from EXIF): 'wide'/'tall' (orientation), 'wide-angle'/'telephoto' (focal length), 'low-light' (high ISO), 'long-exposure'/'action' (shutter), 'daylight'/'night' (capture hour). DEVELOP-STATE tags (measured from the preview, i.e. how the frame looks as shot): 'underexposed'/'overexposed', 'blown-highlights'/'crushed-blacks', 'flat'/'high-contrast', 'low-key'/'high-key', 'muted'/'vivid', 'warm-cast'/'cool-cast'. Pass a collection_id to scope to one shoot, or omit it for the whole catalog. Read-only. Tags exist only for collections opened in the app at least once (the passes run in the background on open).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tag": {
                        "type": "string",
                        "description": "Camera-fact: wide, tall, wide-angle, telephoto, low-light, long-exposure, action, daylight, night. Develop-state: underexposed, overexposed, blown-highlights, crushed-blacks, flat, high-contrast, low-key, high-key, muted, vivid, warm-cast, cool-cast."
                    },
                    "collection_id": {
                        "type": "string",
                        "description": "Optional collection uuid (from list_collections) to scope the search; omit to search every collection."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "How many matching photos to list (default 50). The total count is always reported."
                    }
                },
                "required": ["tag"],
                "additionalProperties": false
            }
        }
    ])
}

fn text_reply(body: String) -> Value {
    json!({ "content": [{ "type": "text", "text": body }] })
}

fn list_collections(cat: &Catalog) -> Result<Value, String> {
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

fn list_catalog_sheets(cat: &Catalog, collection_id: &str) -> Result<Value, String> {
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

fn list_capture_times(cat: &Catalog, collection_id: &str, limit: usize) -> Result<Value, String> {
    use storylight_ingest::capture;

    let dir = collection_dir(cat, collection_id)?;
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

    // Camera-fact tags come from the EXIF the index pass stored (no re-decode
    // here). Empty until that pass has run for this collection.
    let tag_map: std::collections::HashMap<String, Vec<String>> = cat
        .analysis_under(&dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(p, exif, stats)| (p, tags_for(exif.as_deref(), stats.as_deref())))
        .collect();

    let mut out = format!(
        "{} - {} media files, {drifted} with an mtime that disagrees with EXIF, {unreadable} with no readable capture time.\n\nfilename | captured (EXIF) | mtime | drift | tags\n",
        pathkey::display(&dir),
        files.len()
    );
    for t in times.iter().take(limit) {
        let drift = match (t.captured, t.mtime) {
            (Some(c), Some(m)) if (c - m).abs() > 2 => format!("{:+} s", m - c),
            (Some(_), Some(_)) => "ok".into(),
            _ => "-".into(),
        };
        let tags = tag_map
            .get(&pathkey::canon(&t.path))
            .map(|ts| ts.join(", "))
            .unwrap_or_default();
        out.push_str(&format!(
            "{} | {} | {} | {drift} | {tags}\n",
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

/// All tags for one photo, from its stored analysis blobs — camera-fact tags
/// from the EXIF blob and develop-state tags from the stats blob. One place, so
/// search and the info listing agree.
fn tags_for(exif: Option<&str>, stats: Option<&str>) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(j) = exif {
        if let Ok(f) = serde_json::from_str::<storylight_ingest::capture::ExifFacts>(j) {
            tags.extend(storylight_ingest::capture::tags_from_exif(&f));
        }
    }
    if let Some(j) = stats {
        if let Ok(s) = serde_json::from_str::<storylight_library::ImageStats>(j) {
            tags.extend(storylight_library::tags_from_stats(&s));
        }
    }
    tags
}

/// Find photos carrying a camera-fact tag (wide / tall / low-light / night),
/// derived from the EXIF the index pass stored. Scoped to one collection if
/// given, else the whole catalog. Read-only.
fn search_by_tag(
    cat: &Catalog,
    collection_id: Option<&str>,
    tag: &str,
    limit: usize,
) -> Result<Value, String> {
    let want = tag.trim().to_ascii_lowercase();
    let scope = match collection_id {
        Some(id) => collection_dir(cat, id)?,
        None => String::new(), // whole catalog
    };
    let rows = cat.analysis_under(&scope).map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(text_reply(
            "Nothing analysed to search yet — open the collection in Storylight once so the \
             background camera-info and image-analysis passes can read it, then try again."
                .into(),
        ));
    }
    let mut matches: Vec<(String, Vec<String>)> = rows
        .into_iter()
        .filter_map(|(p, exif, stats)| {
            let tags = tags_for(exif.as_deref(), stats.as_deref());
            tags.iter().any(|t| *t == want).then_some((p, tags))
        })
        .collect();
    matches.sort();
    let where_ = collection_id
        .map(|_| pathkey::display(&scope))
        .unwrap_or_else(|| "the catalog".into());
    let total = matches.len();
    let mut out = format!("{total} photo(s) in {where_} tagged '{want}'.\n");

    // Co-occurrence: of the matches, how many ALSO carry each other tag — a quick
    // sense of the set ("low-light: 52 also tall, 14 also night") before the list.
    let mut cooc: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (_, tags) in &matches {
        for t in tags {
            if *t != want {
                *cooc.entry(t.clone()).or_default() += 1;
            }
        }
    }
    if !cooc.is_empty() {
        let mut ranked: Vec<(String, usize)> = cooc.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out.push_str("Of those, also tagged:\n");
        for (t, n) in &ranked {
            out.push_str(&format!("  {t}: {n}\n"));
        }
    }

    if total > 0 {
        out.push_str("\nphoto | tags\n");
        for (p, tags) in matches.iter().take(limit) {
            out.push_str(&format!("{} | {}\n", pathkey::display(p), tags.join(", ")));
        }
        if total > limit {
            out.push_str(&format!("... and {} more\n", total - limit));
        }
    } else {
        out.push_str("\n(The known camera-fact tags are: wide, tall, wide-angle, telephoto, low-light, long-exposure, action, daylight, night.)\n");
    }
    Ok(text_reply(out))
}

fn get_sheet(cat: &Catalog, stack_id: &str, tile: u32) -> Result<Value, String> {
    use base64::Engine;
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
fn respond(msg: &Value, ctx: &McpCtx) -> Option<Value> {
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
                Some("current_screen_type") => Ok(text_reply(current_screen(&ctx.screen))),
                Some("list_collections") => list_collections(&ctx.catalog),
                Some("list_catalog_sheets") => match text("collection_id") {
                    Some(id) => list_catalog_sheets(&ctx.catalog, id),
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("list_capture_times") => match text("collection_id") {
                    Some(id) => list_capture_times(
                        &ctx.catalog,
                        id,
                        int("limit").unwrap_or(20).clamp(1, 500) as usize,
                    ),
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("get_sheet") => match text("stack_id") {
                    Some(id) => {
                        get_sheet(&ctx.catalog, id, int("tile").unwrap_or(420).clamp(120, 1024) as u32)
                    }
                    None => Err("stack_id is required (see list_catalog_sheets).".into()),
                },
                Some("search_by_tag") => match text("tag") {
                    Some(tag) => search_by_tag(
                        &ctx.catalog,
                        text("collection_id"),
                        tag,
                        int("limit").unwrap_or(50).clamp(1, 500) as usize,
                    ),
                    None => Err("tag is required (camera-fact: wide/tall/wide-angle/telephoto/low-light/long-exposure/action/daylight/night; develop-state: underexposed/overexposed/blown-highlights/crushed-blacks/flat/high-contrast/low-key/high-key/muted/vivid/warm-cast/cool-cast).".into()),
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

/// Host the MCP server on a duplex named pipe, forever, on a background thread of
/// the running app. One client (the `storylight-mcp` relay) at a time — accept a
/// connection, serve JSON-RPC lines until it disconnects, then accept the next.
/// A pipe-creation failure is not fatal: the feature goes dark and we back off.
#[cfg(windows)]
pub fn serve_pipe(ctx: McpCtx) {
    use std::os::windows::io::FromRawHandle;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    // PIPE_ACCESS_* live under Storage::FileSystem (as in uistate.rs); the pipe
    // TYPE/MODE flags live under System::Pipes.
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    // Must match crates/mcp-proxy. NT object namespace — not %APPDATA%-redirected.
    const PIPE_NAME: PCWSTR = w!(r"\\.\pipe\storylight-mcp");

    crate::applog::sys("MCP pipe server starting");
    loop {
        let handle = unsafe {
            CreateNamedPipeW(
                PIPE_NAME,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                None,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            crate::applog::warn(
                "sys",
                &format!("MCP pipe unavailable: {}", std::io::Error::last_os_error()),
            );
            std::thread::sleep(std::time::Duration::from_secs(5));
            continue;
        }
        // Block until the relay connects. ERROR_PIPE_CONNECTED (a client that
        // raced in) is success, so we ignore the result like the UI pipe does.
        let _ = unsafe { ConnectNamedPipe(handle, None) };
        // Own the handle as a std File for line-framed JSON-RPC I/O; dropping it
        // at the end of the connection closes this instance, and the loop makes a
        // fresh one for the next client.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0 as _) };
        serve_conn(file, &ctx);
    }
}

/// Serve one connected client: JSON-RPC, one object per line, until EOF.
#[cfg(windows)]
fn serve_conn(file: std::fs::File, ctx: &McpCtx) {
    let mut writer = match file.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let reader = std::io::BufReader::new(file);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => respond(&msg, ctx),
            Err(_) => Some(json!({
                "jsonrpc":"2.0","id":Value::Null,
                "error":{"code":-32700,"message":"Parse error"}
            })),
        };
        if let Some(reply) = reply {
            // A broken pipe means the relay (or app) is gone; drop the client and
            // go back to accepting.
            if writeln!(writer, "{reply}").is_err() || writer.flush().is_err() {
                break;
            }
        }
    }
}

/// Non-Windows stub: a Unix port swaps the named pipe for a socket here.
#[cfg(not(windows))]
pub fn serve_pipe(_ctx: McpCtx) {}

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

use storylight_catalog::{Actor, Catalog, SeqId};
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
                "List the contact sheets available for a collection - one per stack (pile), with its stack_id, name and frame count. Pass a stack_id to get_sheet to see the images. Both draft stacks (the clustering pass's suggestions) and kept stacks (ones the user named, merged or carved) are stored, so both are listed and addressable; a re-cluster may replace draft stacks, so a draft's stack_id can go stale.",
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
                "For one collection, compare each frame's EXIF capture time against its filesystem mtime, and say whether any difference looks like a copy or like a camera set to another clock. Storylight shows a collection's dates from EXIF capture time once its camera-info pass has run, and falls back to mtime before that; mtime is correct for anything imported from a card (the camera stamps it) and wrong for anything that arrived by a plain copy, a Lightroom export or a restore. Pile time-ordering still uses mtime. Read-only: this diagnoses a wrong date on a tile, it does not change any file.",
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
        },
        {
            "name": "rank_stack",
            "description":
                "Rank one stack's (pile's) frames best-first by their composite rank_score and flag the suggested winner. rank_score (0-4) weights sharpness .60 / exposure .20 / contrast .12 / colourfulness .08 (docs/design/best-of-stack.md); it separates two acceptable frames ('which is best?'), unlike the acceptability score ('is it usable?'), which is shown alongside. Use it to pick the keeper out of a burst. Reads the frame files (with a cached sharpness read), so a cold cache on a large pile can take a few seconds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stack_id": { "type": "string", "description": "The stack's id from list_catalog_sheets (a uuid)." },
                    "limit": { "type": "integer", "description": "How many frames to list (default 100)." }
                },
                "required": ["stack_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_frame_metrics",
            "description":
                "Report the quality metrics for one or more named frames in a collection: the acceptability score (0-4, the weakest-issue 'is it usable?' number) with its issue breakdown (e.g. 'soft'), plus the ranking sub-scores (sharpness, exposure, contrast, colourfulness) and the composite rank_score. Use it to check whether a specific frame is sharp/usable before adding it to a selection. Decodes each frame (cached).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "The collection's id from list_collections (a uuid)." },
                    "filenames": { "type": "array", "items": { "type": "string" }, "description": "Frame filenames within the collection (e.g. '_T1A7392.CR3')." }
                },
                "required": ["collection_id", "filenames"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_frames",
            "description":
                "List a collection's frames with their pick/reject flag and camera-fact tags (wide/tall/low-light/night), optionally filtered by flag. Fast - catalog only, no image decode - so use it to enumerate or filter a shoot programmatically, then get per-frame quality from get_frame_metrics or rank_stack. Flags and tags exist only after the collection has been opened in the app at least once.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "The collection's id from list_collections (a uuid)." },
                    "flag": { "type": "string", "description": "Filter: 'pick', 'reject', 'unflagged', or 'any' (default)." },
                    "limit": { "type": "integer", "description": "How many frames to list (default 200). The total is always reported." }
                },
                "required": ["collection_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "render_frames",
            "description":
                "Export named frames as orientation-corrected JPEGs at a chosen size, written to a directory, returning the written file paths. This is an image-processing verb (there is no resource behind 'render at this size'). Uses the camera's embedded preview where present, else a raw decode; never upscales past the source. Handy for pulling web-ready copies of your picks straight out of the raws.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "The collection's id from list_collections (a uuid)." },
                    "filenames": { "type": "array", "items": { "type": "string" }, "description": "Frame filenames within the collection to render." },
                    "long_edge": { "type": "integer", "description": "Longest-edge pixels of each output (default 2048; never upscales past the source preview)." },
                    "out_dir": { "type": "string", "description": "Directory to write the JPEGs into (created if needed). Defaults to a temp folder; the reply lists the absolute paths." }
                },
                "required": ["collection_id", "filenames"],
                "additionalProperties": false
            }
        },
        {
            "name": "update_frame",
            "description":
                "Update fields on one or more frames, given as an `updates` patch object so the tool stays extensible (more fields later without a new signature). Today `updates` supports flag: 'pick', 'reject', or null to clear - the P/X/U cull, from an assistant; any other key is reported, not applied. Sends the same request the culling UI does: the catalog flag is written (queued for the XMP sidecar), a running app repaints, and the change is recorded in the library history so `undo` (or Ctrl+Z) reverses it. This is the one MCP tool that changes your library - use it only when you mean to.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "The collection's id from list_collections (a uuid)." },
                    "filenames": { "type": "array", "items": { "type": "string" }, "description": "Frame filenames within the collection to update." },
                    "updates": {
                        "type": "object",
                        "description": "Fields to set on each frame. Supported now: flag. Unknown fields are reported, not applied.",
                        "properties": {
                            "flag": { "type": ["string", "null"], "description": "'pick', 'reject', or null (also 'clear'/'unflagged') to remove the flag." }
                        }
                    },
                    "sequence_id": { "type": "string", "description": "Optional: a GUID sequence id (from a prior update_frame reply) to chain related changes onto one sequence; if omitted, a fresh one is minted." }
                },
                "required": ["collection_id", "filenames", "updates"],
                "additionalProperties": false
            }
        },
        {
            "name": "list_history",
            "description":
                "List the undo history of the library, newest first: each change (e.g. 'Pick 3 frames', 'Claude: Reject 12 frames'), who made it, and whether it is applied or undone (redo-able). Kept across restarts. Today it covers pick/reject flags; more kinds of change join as they move onto messaging.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "description": "Which history: 'library' (default)." },
                    "limit": { "type": "integer", "description": "How many entries (default 20)." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "undo",
            "description":
                "Undo the newest applied change in the library history - whoever made it, you or the user - exactly as Ctrl+Z in the app does. Refuses (and drops that step) if any photo it touches was changed since by something outside the history, rather than overwrite the newer change. This changes the library.",
            "inputSchema": {
                "type": "object",
                "properties": { "scope": { "type": "string", "description": "Which history: 'library' (default)." } },
                "additionalProperties": false
            }
        },
        {
            "name": "redo",
            "description":
                "Re-apply the most recently undone change in the library history, as Ctrl+Shift+Z does. Only possible until a new change is made. This changes the library.",
            "inputSchema": {
                "type": "object",
                "properties": { "scope": { "type": "string", "description": "Which history: 'library' (default)." } },
                "additionalProperties": false
            }
        }
    ])
}

/// The history of changes in a scope, newest first — the list a history panel
/// would show (JW: available over MCP now, the panel later).
fn list_history(cat: &Catalog, scope: &str, limit: usize) -> Result<Value, String> {
    let rows = cat.history_list(scope, limit).map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(text_reply(format!("No history in '{scope}' yet.")));
    }
    let mut out = format!(
        "History for '{scope}', newest first. `undo` reverses the newest applied step; `redo` re-applies the most recently undone.

id | when (unix) | who | what | state
"
    );
    for h in rows {
        let state = if h.undone { "undone (redo-able)" } else { "applied" };
        out.push_str(&format!("{} | {:.0} | {} | {} | {state}
", h.id, h.created_at, h.actor, h.label));
    }
    Ok(text_reply(out))
}

/// Undo or redo one step, by sending the same request Ctrl+Z / Ctrl+Shift+Z do.
fn history_step(scope: &str, redo: bool) -> Result<Value, String> {
    let topic = if redo { crate::mutations::history::REDO } else { crate::mutations::history::UNDO };
    let reply = storylight_bus::bus().call(
        storylight_bus::Message::backend(topic, json!({ "scope": scope, "actor": Actor::Assistant })),
        std::time::Duration::from_secs(30),
    )?;
    let verb = if redo { "Redid" } else { "Undid" };
    let label = reply.get("label").and_then(Value::as_str).unwrap_or("");
    let n = reply.get("changes").and_then(Value::as_array).map_or(0, |a| a.len());
    let text = match reply.get("status").and_then(Value::as_str) {
        Some("applied") => format!("{verb} \"{label}\" ({n} photo(s))."),
        Some("conflict") => format!(
            "Could not {} \"{label}\": some of its photos were changed since, and undoing would overwrite that newer change. The step was dropped. Photos: {}",
            if redo { "redo" } else { "undo" },
            reply.get("paths").map(|p| p.to_string()).unwrap_or_default()
        ),
        _ => format!("Nothing to {} in '{scope}'.", if redo { "redo" } else { "undo" }),
    };
    Ok(text_reply(text))
}

fn text_reply(body: String) -> Value {
    json!({ "content": [{ "type": "text", "text": body }] })
}

/// One-letter grade for a 0..4 score, on the health-monitor band boundaries
/// (Red <0.7 <= Orange <1.5 <= Yellow <2.5 <= Green <3.5 <= Teal): F/D/C/B/A.
/// Matches `Score::band` families (README "Scores"); shown next to the number so
/// a reader gets the grade without re-deriving the table.
fn grade(score: f32) -> char {
    if score >= 3.5 {
        'A'
    } else if score >= 2.5 {
        'B'
    } else if score >= 1.5 {
        'C'
    } else if score >= 0.7 {
        'D'
    } else {
        'F'
    }
}

/// The catalog flag as the word the culling UI uses (P/X/U -> pick/reject/-).
fn flag_word(f: i8) -> &'static str {
    match f {
        1 => "pick",
        -1 => "reject",
        _ => "-",
    }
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
            "No stacks in this collection yet, so there are no sheets. Open the collection in Storylight once so the grouping pass can build its stacks."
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

/// Rank a stack's frames best-first by the composite `rank_score`, flag the
/// suggested winner, and show each frame's ranking sub-scores and its weakest-
/// issue acceptability score. Reuses `storylight_library`'s scoring (the same the
/// drawer's trophy/auto-order use); the sharpness read is disk-cached, so a warm
/// collection is fast and a cold one costs one preview decode per frame.
fn rank_stack(cat: &Catalog, stack_id: &str, limit: usize) -> Result<Value, String> {
    let Some(pile) = cat.pile_by_uuid(stack_id).map_err(|e| e.to_string())? else {
        return Err(format!("No stack with id {stack_id}. Use list_catalog_sheets."));
    };
    if pile.paths.is_empty() {
        return Err(format!("Stack {stack_id} has no frames."));
    }
    let flags = pathkey::parent(&pile.paths[0])
        .map(|dir| cat.flags_under(dir).unwrap_or_default())
        .unwrap_or_default();

    struct Row {
        name: String,
        rank: f32,
        sharp: f32,
        exp: f32,
        con: f32,
        col: f32,
        accept: f32,
        flag: i8,
    }
    let mut rows: Vec<Row> = pile
        .paths
        .iter()
        .zip(pile.files.iter())
        .map(|(path, name)| {
            let (sharp, exp, con, col, rank) = storylight_library::rank_breakdown(path);
            let accept = storylight_library::frame_issues(path)
                .iter()
                .map(|i| i.score)
                .fold(4.0_f32, f32::min);
            let flag = flags.get(&path.to_ascii_lowercase()).copied().unwrap_or(0);
            Row { name: name.clone(), rank, sharp, exp, con, col, accept, flag }
        })
        .collect();
    // Best first; ties broken by sharpness then filename (stable), per best-of-stack.
    rows.sort_by(|a, b| {
        b.rank
            .partial_cmp(&a.rank)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.sharp.partial_cmp(&a.sharp).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.name.cmp(&b.name))
    });

    let total = rows.len();
    let mut out = format!(
        "{} - {} ({total} frames), ranked best-first\n\n# | frame | rank (grade) | sharp exp con col | accept | flag\n",
        pile.collection_name,
        pile.name.clone().unwrap_or_else(|| String::from("unnamed stack")),
    );
    for (i, r) in rows.iter().take(limit).enumerate() {
        out.push_str(&format!(
            "{}{} | {} | {:.2} ({}) | {:.2} {:.2} {:.2} {:.2} | {:.1} ({}) | {}\n",
            i + 1,
            if i == 0 { " [winner]" } else { "" },
            r.name,
            r.rank,
            grade(r.rank),
            r.sharp,
            r.exp,
            r.con,
            r.col,
            r.accept,
            grade(r.accept),
            flag_word(r.flag),
        ));
    }
    if total > limit {
        out.push_str(&format!("... and {} more\n", total - limit));
    }
    out.push_str(
        "\nrank = weighted composite (sharpness .60 / exposure .20 / contrast .12 / colour .08), 0-4; the four sub-scores are 0-1. accept = weakest-issue acceptability, 0-4. [winner] marks the suggested #1. See docs/design/best-of-stack.md.\n",
    );
    Ok(text_reply(out))
}

/// Per-frame quality for named frames: acceptability score + its issue breakdown,
/// plus the ranking sub-scores and composite. Answers "is this specific frame
/// sharp/usable?" before a frame is added to a selection.
fn get_frame_metrics(cat: &Catalog, collection_id: &str, filenames: &[String]) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more frame filenames in the collection).".into());
    }
    let flags = cat.flags_under(&dir).unwrap_or_default();
    let mut out = format!("Frame metrics - {}\n\n", pathkey::display(&dir));
    for name in filenames {
        let path = std::path::Path::new(&dir).join(name);
        if !path.is_file() {
            out.push_str(&format!("{name}: not found in this collection.\n\n"));
            continue;
        }
        let path_str = path.to_string_lossy().into_owned();
        let (sharp, exp, con, col, rank) = storylight_library::rank_breakdown(&path_str);
        let issues = storylight_library::frame_issues(&path_str);
        let accept = issues.iter().map(|i| i.score).fold(4.0_f32, f32::min);
        let flag = flags.get(&path_str.to_ascii_lowercase()).copied().unwrap_or(0);
        out.push_str(&format!("{name}\n"));
        out.push_str(&format!(
            "  acceptability {:.1} ({})   rank {:.2} ({})   flag: {}\n",
            accept,
            grade(accept),
            rank,
            grade(rank),
            flag_word(flag)
        ));
        out.push_str(&format!(
            "  rank sub-scores (0-1): sharp {:.2}, exposure {:.2}, contrast {:.2}, colour {:.2}\n",
            sharp, exp, con, col
        ));
        if issues.is_empty() {
            out.push_str("  issues: none (clean 4.0)\n");
        } else {
            for i in &issues {
                out.push_str(&format!("  issue: {} ({:.1}) - {}\n", i.kind, i.score, i.detail));
            }
        }
        out.push('\n');
    }
    Ok(text_reply(out))
}

/// Enumerate a collection's frames with flag + camera-fact tags, optionally
/// filtered by flag. Catalog-only (no decode), so it stays fast on a big shoot;
/// per-frame quality is `get_frame_metrics` / `rank_stack`.
fn list_frames(
    cat: &Catalog,
    collection_id: &str,
    flag_filter: Option<i8>,
    limit: usize,
) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("could not read {}: {e}", pathkey::display(&dir)))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && storylight_ingest::is_media_path(p))
        .collect();
    files.sort();
    if files.is_empty() {
        return Ok(text_reply(format!("{} holds no media files.", pathkey::display(&dir))));
    }
    let flags = cat.flags_under(&dir).unwrap_or_default();
    // Tags come from the stored EXIF + develop-state analysis, same as
    // list_capture_times / search_by_tag (post-#120 refactor).
    let tag_map: std::collections::HashMap<String, Vec<String>> = cat
        .analysis_under(&dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(p, exif, stats)| (p, tags_for(exif.as_deref(), stats.as_deref())))
        .collect();

    let mut rows: Vec<(String, i8, String)> = Vec::new();
    for p in &files {
        let ps = p.to_string_lossy();
        let flag = flags.get(&ps.to_ascii_lowercase()).copied().unwrap_or(0);
        if let Some(w) = flag_filter {
            if flag != w {
                continue;
            }
        }
        let tags = tag_map
            .get(&pathkey::canon(ps.as_ref()))
            .map(|t| t.join(", "))
            .unwrap_or_default();
        let name = p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        rows.push((name, flag, tags));
    }

    let scope = match flag_filter {
        Some(1) => " flagged pick",
        Some(-1) => " flagged reject",
        Some(0) => " unflagged",
        _ => "",
    };
    let total = rows.len();
    let mut out = format!(
        "{} - {total}{scope} frame(s) (of {} media files)\n\nframe | flag | tags\n",
        pathkey::display(&dir),
        files.len()
    );
    for (name, flag, tags) in rows.iter().take(limit) {
        out.push_str(&format!("{name} | {} | {tags}\n", flag_word(*flag)));
    }
    if total > limit {
        out.push_str(&format!("... and {} more\n", total - limit));
    }
    out.push_str(
        "\nPer-frame quality is in get_frame_metrics / rank_stack. Flags and tags come from the app's index pass - open the collection once if they are blank.\n",
    );
    Ok(text_reply(out))
}

/// Export named frames as oriented JPEGs at a chosen long edge into a directory,
/// returning the written paths. The one RPC-shaped tool here: "render at this
/// size" has no resource behind it. Writes files (never the catalog), so it keeps
/// the server's catalog-read-only stance; the decode is `storylight_ingest`'s
/// embedded-preview-first path (raw fallback), orientation applied.
fn render_frames(
    cat: &Catalog,
    collection_id: &str,
    filenames: &[String],
    long_edge: u32,
    out_dir: Option<&str>,
) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more frame filenames to render).".into());
    }
    let out = match out_dir {
        Some(d) if !d.trim().is_empty() => std::path::PathBuf::from(d),
        _ => std::env::temp_dir().join("storylight-mcp-exports").join(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
                .to_string(),
        ),
    };
    let out_str = out.to_string_lossy().into_owned();
    std::fs::create_dir_all(&out).map_err(|e| format!("could not create {}: {e}", pathkey::display(&out_str)))?;

    let mut written: Vec<(String, usize)> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for name in filenames {
        let src = std::path::Path::new(&dir).join(name);
        if !src.is_file() {
            failed.push((name.clone(), "not found in this collection".into()));
            continue;
        }
        match storylight_ingest::thumbnail_jpeg(&src.to_string_lossy(), long_edge) {
            Ok(bytes) => {
                let stem = src
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone());
                let dest = out.join(format!("{stem}.jpg"));
                match std::fs::write(&dest, &bytes) {
                    Ok(()) => written.push((dest.to_string_lossy().into_owned(), bytes.len())),
                    Err(e) => failed.push((name.clone(), format!("write failed: {e}"))),
                }
            }
            Err(e) => failed.push((name.clone(), e.to_string())),
        }
    }

    let mut out_txt = format!(
        "Rendered {} frame(s) at long edge {long_edge}px into {}\n\n",
        written.len(),
        pathkey::display(&out_str)
    );
    for (p, bytes) in &written {
        out_txt.push_str(&format!("{} | {} KB\n", pathkey::display(p), bytes / 1024));
    }
    if !failed.is_empty() {
        out_txt.push_str("\nFailed:\n");
        for (n, e) in &failed {
            out_txt.push_str(&format!("{n} | {e}\n"));
        }
    }
    Ok(text_reply(out_txt))
}

/// Set or clear the pick/reject flag on frames (the P/X/U cull) from an
/// assistant. It does not write the catalog itself: it sends the same `flag/set`
/// request the culling UI sends and waits for the flag receiver's reply
/// (`mutations::flag`), which applies it, records it in the library history as
/// an assistant change ("Claude: Pick 3 frames"), and publishes `flag/changed`
/// so a running app repaints.
fn update_frame(
    cat: &Catalog,
    collection_id: &str,
    filenames: &[String],
    flag: i8,
    seq: SeqId,
    ignored: &[String],
) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more frame filenames to flag).".into());
    }
    // Resolve to absolute paths, skipping any not actually in the collection so a
    // typo never writes an orphan flag row for a path with no file.
    let mut paths: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for name in filenames {
        let p = std::path::Path::new(&dir).join(name);
        if p.is_file() {
            paths.push(p.to_string_lossy().into_owned());
        } else {
            missing.push(name.clone());
        }
    }
    if paths.is_empty() {
        return Err(format!("None of those frames are in this collection: {}", missing.join(", ")));
    }
    // The same `flag/set` request the culling UI sends, so the one flag receiver
    // applies it (one transaction, all-or-nothing), records it in the library
    // history (undoable with the `undo` tool or Ctrl+Z), and publishes the
    // `flag/changed` fact a running app repaints from.
    let reply = storylight_bus::bus().call(
        storylight_bus::Message::backend(
            crate::mutations::flag::TOPIC,
            json!({ "paths": paths, "flag": flag, "actor": Actor::Assistant, "seq": seq.to_string() }),
        ),
        std::time::Duration::from_secs(30),
    )?;
    let changed = reply.get("count").and_then(Value::as_u64).unwrap_or(0);

    let word = match flag {
        1 => "pick",
        -1 => "reject",
        _ => "unflagged",
    };
    let mut out = format!(
        "Set {} frame(s) to '{word}' in {} (sequence {seq}):\n",
        paths.len(),
        pathkey::display(&dir)
    );
    for name in filenames.iter().filter(|n| !missing.contains(n)) {
        out.push_str(&format!("  {name} -> {word}\n"));
    }
    if !missing.is_empty() {
        out.push_str(&format!("\nNot found (skipped): {}\n", missing.join(", ")));
    }
    if !ignored.is_empty() {
        out.push_str(&format!(
            "\nIgnored unsupported field(s) in updates: {}. Supported today: flag.\n",
            ignored.join(", ")
        ));
    }
    out.push_str(&format!(
        "\n{changed} frame(s) actually changed (frames already at '{word}' are left alone). Wrote the catalog flag and queued it for the XMP sidecar. Undoable: the `undo` tool (or Ctrl+Z in the app) reverses this as one step. Pass sequence_id to chain more updates onto this sequence.\n"
    ));
    Ok(text_reply(out))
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
            let strings = |k: &str| -> Vec<String> {
                args.and_then(|a| a.get(k))
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default()
            };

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
                Some("rank_stack") => match text("stack_id") {
                    Some(id) => {
                        rank_stack(&ctx.catalog, id, int("limit").unwrap_or(100).clamp(1, 1000) as usize)
                    }
                    None => Err("stack_id is required (see list_catalog_sheets).".into()),
                },
                Some("get_frame_metrics") => match text("collection_id") {
                    Some(id) => {
                        let names = strings("filenames");
                        if names.is_empty() {
                            Err("filenames is required (one or more frame filenames).".into())
                        } else {
                            get_frame_metrics(&ctx.catalog, id, &names)
                        }
                    }
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("list_frames") => match text("collection_id") {
                    Some(id) => {
                        let flag_filter = match text("flag").map(|s| s.trim().to_ascii_lowercase()) {
                            Some(s) if s == "pick" || s == "picked" || s == "p" => Some(1i8),
                            Some(s) if s == "reject" || s == "rejected" || s == "x" => Some(-1i8),
                            Some(s) if s == "unflagged" || s == "none" || s == "clear" || s == "u" => {
                                Some(0i8)
                            }
                            _ => None, // "any" / unset
                        };
                        list_frames(
                            &ctx.catalog,
                            id,
                            flag_filter,
                            int("limit").unwrap_or(200).clamp(1, 5000) as usize,
                        )
                    }
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("render_frames") => match text("collection_id") {
                    Some(id) => {
                        let names = strings("filenames");
                        if names.is_empty() {
                            Err("filenames is required (one or more frame filenames).".into())
                        } else {
                            render_frames(
                                &ctx.catalog,
                                id,
                                &names,
                                int("long_edge").unwrap_or(2048).clamp(256, 8192) as u32,
                                text("out_dir"),
                            )
                        }
                    }
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("update_frame") => match text("collection_id") {
                    Some(id) => {
                        let names = strings("filenames");
                        // The updates hash keeps the tool extensible: today `flag`,
                        // more fields later without a new signature. Reuse a caller
                        // sequence_id (a GUID) or mint one (the "create if not set" rule).
                        let seq = SeqId::or_new(text("sequence_id").and_then(SeqId::parse));
                        match args.and_then(|a| a.get("updates")).and_then(|v| v.as_object()) {
                            None => Err(
                                "updates is required: an object of fields to set, e.g. {\"flag\":\"pick\"}."
                                    .into(),
                            ),
                            Some(obj) => {
                                // Parse known fields; collect the rest to report.
                                let mut flag: Option<i8> = None;
                                let mut ignored: Vec<String> = Vec::new();
                                for (k, v) in obj {
                                    match k.as_str() {
                                        "flag" => {
                                            flag = if v.is_null() {
                                                Some(0)
                                            } else {
                                                match v.as_str().map(|s| s.trim().to_ascii_lowercase()) {
                                                    Some(s) if s == "pick" || s == "picked" || s == "p" => Some(1),
                                                    Some(s) if s == "reject" || s == "rejected" || s == "x" => Some(-1),
                                                    Some(s)
                                                        if s == "clear" || s == "none"
                                                            || s == "unflagged" || s == "u" || s.is_empty() =>
                                                    {
                                                        Some(0)
                                                    }
                                                    _ => Some(i8::MIN), // present but unrecognized
                                                }
                                            };
                                        }
                                        other => ignored.push(other.to_string()),
                                    }
                                }
                                if names.is_empty() {
                                    Err("filenames is required (one or more frame filenames).".into())
                                } else {
                                    match flag {
                                        Some(v) if v == i8::MIN => {
                                            Err("updates.flag must be 'pick', 'reject', or null (clear).".into())
                                        }
                                        Some(v) => update_frame(&ctx.catalog, id, &names, v, seq, &ignored),
                                        None => Err(format!(
                                            "updates has no supported field to apply. Supported today: flag.{}",
                                            if ignored.is_empty() {
                                                String::new()
                                            } else {
                                                format!(" Ignored: {}.", ignored.join(", "))
                                            }
                                        )),
                                    }
                                }
                            }
                        }
                    }
                    None => Err("collection_id is required (see list_collections).".into()),
                },
                Some("list_history") => list_history(
                    &ctx.catalog,
                    text("scope").unwrap_or(crate::mutations::history::LIBRARY),
                    int("limit").unwrap_or(20).clamp(1, 500) as usize,
                ),
                Some(t @ ("undo" | "redo")) => history_step(
                    text("scope").unwrap_or(crate::mutations::history::LIBRARY),
                    t == "redo",
                ),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The relay (crates/mcp-proxy) serves this file as `tools/list` while the app is
    /// down, so it must match `tools()`. Regenerate with
    /// `SL_BLESS_TOOLS=1 cargo test -p storylight tools_fallback`.
    #[test]
    fn tools_fallback_matches_live_tools() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/mcp-proxy/tools_fallback.json");
        let live = tools();
        if std::env::var_os("SL_BLESS_TOOLS").is_some() {
            std::fs::write(path, serde_json::to_string(&live).unwrap()).unwrap();
            return;
        }
        let file: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("read fallback"))
            .expect("fallback is valid JSON");
        assert_eq!(file, live, "tools_fallback.json is stale; re-bless it (see the doc comment)");
    }
}

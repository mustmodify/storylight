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
//! `\\.\pipe\storylight-mcp`. The relay (crates/mcp-proxy) is lock-step: it writes one
//! request and takes the next line as its reply, so the app must never write an
//! unsolicited line. Forwarding bus events (e.g. "ranks ready") as MCP notifications
//! needs a relay that reads the pipe on its own thread and routes lines by id
//! (replies to the waiting request, id-less lines to stdout): todo #241's scope.

use std::io::Write;
use std::sync::Arc;

use serde_json::{json, Value};

use storylight_catalog::{Actor, Catalog, SeqId};
use storylight_ingest::pathkey;
use storylight_library::rubric::Score;

use crate::uistate;

/// What the pipe server needs to answer a request: the app's shared catalog
/// handle (reads only — WAL lets these run alongside the app's own writes) and
/// the live UI-screen state the webview keeps updated. Both are `Arc`s, so each
/// connected relay gets its own clone.
#[derive(Clone)]
pub struct McpCtx {
    pub catalog: Arc<Catalog>,
    pub screen: uistate::Shared,
    /// Which Locked collections are unlocked in Storylight right now (#707 item 8): the same in-memory windows the screen uses. Claude cannot
    /// open one: no tool takes a password.
    pub privacy: crate::privacy::PrivacyState,
}

thread_local! {
    /// The cancel flag of the request this thread is answering (#400). A tool that runs long reads it once
    /// ([`call_cancel`]) and checks it between tiles and frames; it is never set for a call nobody can cancel.
    static CALL_CANCEL: std::cell::RefCell<storylight_pipeline::CancelFlag> = std::cell::RefCell::new(Default::default());
}

/// The cancel flag of the call being answered on this thread. Clone it before handing work to other threads.
fn call_cancel() -> storylight_pipeline::CancelFlag {
    CALL_CANCEL.with(|c| c.borrow().clone())
}

thread_local! {
    /// The Tasks-panel task of the call being answered on this thread (#400), for [`call_progress`].
    static CALL_TASK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Say how far the call has got, in whatever unit it counts (tiles, photos), so the Tasks panel shows it.
fn call_progress(done: usize, total: usize) {
    if let Some(id) = CALL_TASK.with(|t| t.get()) {
        crate::tasks::set_total(id, total);
        crate::tasks::progress(id, done);
    }
}

/// The tools that decode pictures: one at a time across all sessions (`HEAVY`), shown in the Tasks panel while
/// they run, and cancellable from it as well as by the client.
fn is_heavy(name: &str) -> bool {
    matches!(
        name,
        "sheet_get" | "crop_get" | "stack_rank_get" | "frame_metrics_get" | "frame_analysis_get" | "frame_render" | "histogram_get" | "develop_wb_eyedropper_run" | "develop_hue_get"
    )
}

/// Tools that show in the Tasks panel while they run: the heavy ones (the test tool too, which stands in for one
/// without taking the cross-session lock, so tests running side by side do not wait on each other).
fn shows_in_panel(name: &str) -> bool {
    is_heavy(name) || cfg!(test) && name == "zz_wait_for_cancel"
}

const CANCELLED: &str = "Cancelled by the client.";

/// [`respond`] for a request the client can cancel: the tool sees `cancel` through [`call_cancel`].
pub(crate) fn respond_cancellable(msg: &Value, ctx: &McpCtx, cancel: &storylight_pipeline::CancelFlag, task: Option<u64>) -> Option<Value> {
    CALL_CANCEL.with(|c| *c.borrow_mut() = cancel.clone());
    CALL_TASK.with(|t| t.set(task));
    let reply = respond(msg, ctx);
    CALL_TASK.with(|t| t.set(None));
    CALL_CANCEL.with(|c| *c.borrow_mut() = Default::default());
    reply
}

const SCREENS: [&str; 10] =
    ["welcome", "import", "collections", "collection", "stack", "develop", "analysis", "settings", "hdr", "dev"];

/// The answer to `screen_get`, as a sentence. Never fails: "the app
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
    let said = match v.get("detail").and_then(|d| d.as_str()) {
        Some(d) if !d.is_empty() => format!("{screen} ({d})"),
        _ => screen.to_string(),
    };
    // which part of the screen, after the screen word and its detail ('stack (Hike): preview'), so a reader of the first word is unaffected
    match v.get("mode").and_then(|m| m.as_str()) {
        Some(m) if !m.is_empty() => format!("{said}: {m}"),
        _ => said,
    }
}

/// Where the user is, as the app reports it (#906): the open collection, the open stack, the photo in front and the selected photos, resolved against
/// the catalog. A collection that is Locked and shut is its name and nothing else.
struct OpenPlace {
    /// (uuid, name, shut)
    collection: Option<(String, String, bool)>,
    stack: Option<String>,
    /// The photo in front: its file name.
    photo: Option<String>,
    /// The selected photos' file names, at most the UI's cap, and how many are selected in all.
    selection: Vec<String>,
    selected: usize,
}

fn open_place(ctx: &McpCtx) -> Option<OpenPlace> {
    let raw = ctx.screen.lock().ok().and_then(|s| s.clone())?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let place = v.get("place").filter(|p| p.is_object())?;
    let text = |k: &str| place.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
    let rows = ctx.catalog.collections_with_ids().ok()?;
    let photo_path = text("photo");
    // The photo's own folder is the collection it is in (Develop can be on a photo of a collection that is not the one the library has open); the
    // open collection's uuid is for when no photo says.
    let by_photo = photo_path.as_deref().and_then(|p| rows.iter().filter(|(_, dir, _)| pathkey::is_under(p, dir)).max_by_key(|(_, dir, _)| dir.len()));
    let by_uuid = text("collection").and_then(|u| rows.iter().find(|(id, ..)| *id == u));
    let found = by_photo.or(by_uuid);
    let shut_paths = crate::privacy::shut_collections(&ctx.catalog, &ctx.privacy, std::time::Instant::now()).unwrap_or_default();
    let shut = |path: &str| shut_paths.iter().any(|(p, _)| pathkey::canon(p) == pathkey::canon(path));
    let names = |key: &str| -> Vec<String> {
        place.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|p| pathkey::file_name(p).to_string()).collect()).unwrap_or_default()
    };
    let collection = found.map(|(id, path, name)| (id.clone(), name.clone(), shut(path)));
    let closed = collection.as_ref().is_some_and(|c| c.2);
    Some(OpenPlace {
        stack: if closed { None } else { text("stack") },
        photo: if closed { None } else { photo_path.as_deref().map(|p| pathkey::file_name(p).to_string()) },
        selection: if closed { Vec::new() } else { names("selection") },
        selected: if closed { 0 } else { place.get("selected").and_then(Value::as_u64).unwrap_or(0) as usize },
        collection,
    })
}

/// The lines `screen_get` adds under the screen: where the user is. Nothing when the app has not said.
fn place_lines(ctx: &McpCtx) -> String {
    let Some(p) = open_place(ctx) else { return String::new() };
    let mut out = String::new();
    match &p.collection {
        Some((_, name, true)) => out.push_str(&format!("\nOpen collection: {name} - locked, so its photos are not named. {}", crate::privacy::locked_message(name))),
        Some((id, name, false)) => out.push_str(&format!("\nOpen collection: {name} (collection_id {id})")),
        None => {}
    }
    if let Some(s) = &p.stack {
        out.push_str(&format!("\nOpen stack: {s}"));
    }
    if let Some(f) = &p.photo {
        out.push_str(&format!("\nPhoto in front: {f} - the current photo: leave collection_id and filenames out of a per-photo tool call (develop_get, histogram_get, frame_render, photo_flag_set and the like) to act on it"));
    }
    if p.selected > 0 {
        let shown = p.selection.join(", ");
        let more = if p.selected > p.selection.len() { format!(" and {} more", p.selected - p.selection.len()) } else { String::new() };
        out.push_str(&format!("\nSelected: {} photo(s): {shown}{more}", p.selected));
    }
    out
}

/// The tools that act on photos named by `collection_id` and `filename`(s) (both required or the photo is), and whether each takes one `filename` rather
/// than a list: from the tools' own schemas, so a new tool of that shape is covered without being listed here.
fn per_photo_tools() -> &'static Vec<(String, bool)> {
    static TOOLS: std::sync::OnceLock<Vec<(String, bool)>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut out = Vec::new();
        for t in raw_tools().as_array().into_iter().flatten() {
            let Some(name) = t["name"].as_str() else { continue };
            let props = &t["inputSchema"]["properties"];
            // history_* take a collection and a filename only to narrow the library's history to one photo (leaving them out means the library), and
            // stack_set's filenames are a new stack's frames.
            if name.starts_with("history_") || name == "stack_set" || name == "units_convert" || props.get("collection_id").is_none() {
                continue;
            }
            // these take one photo or a list alike (#935), so a selection serves them when no photo is in front; the others that have a filename are single-photo
            let takes_a_list = ["histogram_get", "frame_metrics_get", "frame_analysis_get", "frame_render"].contains(&name);
            if props.get("filename").is_some() && !takes_a_list {
                out.push((name.to_string(), true));
            } else if props.get("filenames").is_some() {
                out.push((name.to_string(), false));
            }
        }
        out
    })
}

/// #906: a per-photo tool called with no `collection_id` and no filenames acts on the photo open in the app. `None`: not such a call. `Some(Err)`: it
/// is, and nothing is open (or the collection is locked). `Some(Ok((message, note)))`: the call with the ids filled in, and the sentence that
/// names the photo it used, for the front of the reply.
/// The photos a tool call names, as paths: its `collection_id` with `filename` or `filenames`, or `path` / `paths` as given. (A call with none of
/// them given has been filled with the photo in front before it gets here, #906.)
fn named_paths(ctx: &McpCtx, args: Option<&Value>) -> Vec<String> {
    let Some(a) = args else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    if let Some(p) = a.get("path").and_then(Value::as_str) {
        out.push(p.to_string());
    }
    if let Some(ps) = a.get("paths").and_then(Value::as_array) {
        out.extend(ps.iter().filter_map(|p| p.as_str().map(String::from)));
    }
    if let Some(dir) = a.get("collection_id").and_then(Value::as_str).and_then(|c| collection_dir(&ctx.catalog, c).ok()) {
        let files = a.get("filenames").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).chain(a.get("filename").and_then(Value::as_str));
        out.extend(files.filter_map(|f| frame_file(&dir, f)).map(|p| p.to_string_lossy().into_owned()));
    }
    out
}

/// The step this call is on the covered photo's card, if it is one (#1029 S4).
fn covered_step(ctx: &McpCtx, tool: &str, args: Option<&Value>) -> Option<crate::processing::StepGuard> {
    if !crate::processing::is_up() {
        return None;
    }
    crate::processing::step_begin(tool, &named_paths(ctx, args))
}

fn fill_current_photo(msg: &Value, ctx: &McpCtx) -> Option<Result<(Value, String), String>> {
    let params = msg.get("params")?;
    let name = params.get("name")?.as_str()?;
    let single = per_photo_tools().iter().find(|(n, _)| n == name)?.1;
    let args = params.get("arguments").and_then(Value::as_object);
    let given = |k: &str| args.is_some_and(|a| a.get(k).is_some_and(|v| !v.is_null()));
    if ["collection_id", "filename", "filenames", "stack_id", "paths", "path", "from_filename"].iter().any(|k| given(k)) {
        return None;
    }
    let nothing = "No photo is open; give collection_id and filenames.".to_string();
    let Some(p) = open_place(ctx) else { return Some(Err(nothing)) };
    let Some((id, collection, shut)) = p.collection.clone() else { return Some(Err(nothing)) };
    if shut {
        return Some(Err(crate::privacy::locked_message(&collection)));
    }
    let files: Vec<String> = match (&p.photo, single) {
        (Some(f), _) => vec![f.clone()],
        (None, false) if !p.selection.is_empty() => p.selection.clone(),
        _ => return Some(Err(nothing)),
    };
    let mut filled = msg.clone();
    if !filled.pointer("/params/arguments").is_some_and(Value::is_object) {
        filled["params"]["arguments"] = json!({});
    }
    let obj = filled.pointer_mut("/params/arguments")?.as_object_mut()?;
    obj.insert("collection_id".into(), json!(id));
    if single {
        obj.insert("filename".into(), json!(files[0]));
    } else {
        obj.insert("filenames".into(), json!(files));
    }
    let used = if files.len() == 1 { files[0].clone() } else { format!("{} selected photos ({})", files.len(), files.join(", ")) };
    Some(Ok((filled, format!("No ids given, so this used the photo open in Storylight: {used} in {collection} (collection_id {id})."))))
}

/// The tool definitions (name, description, input schema) are `commands::mcp_tools::TOOLS`, with the facts of each (#988). The relay's
/// fallback list, `crates/mcp-proxy/tools.json`, is written from the same table and a test keeps it equal. Adding a tool = an entry there
/// (and that file rewritten) plus an arm in `respond`'s `tools/call` match.
fn tools() -> Value {
    crate::commands::mcp_tools::tools_json()
}

/// The tools a session is offered: every tool in `tools.json` (the queries and
/// `command_list`/`command_run`) plus one per command the registry offers to
/// agents, named from its id (`photo_flag_set`). The dev tools are not among
/// them: they are the standalone server `storylight-dev-mcp` (crates/devtools),
/// which works while this app is closed.
fn listed_tools() -> Value {
    let mut all = raw_tools();
    // #906: a per-photo tool acts on the photo open in the app when it is given no ids, so its ids are not required (a client checks the call against
    // this schema), and its description says so.
    for t in all.as_array_mut().into_iter().flatten() {
        let Some(name) = t["name"].as_str().map(String::from) else { continue };
        if !per_photo_tools().iter().any(|(n, _)| *n == name) {
            continue;
        }
        if let Some(req) = t["inputSchema"]["required"].as_array_mut() {
            req.retain(|r| !matches!(r.as_str(), Some("collection_id" | "filename" | "filenames")));
        }
        let was = t["description"].as_str().unwrap_or("").to_string();
        t["description"] = json!(format!("{was} Omit collection_id and filename(s) to act on the photo open in the app (screen_get names it); the reply says which photo it used."));
    }
    all
}

/// The tools before the per-photo adjustments of [`listed_tools`].
fn raw_tools() -> Value {
    let mut all = tools();
    let list = all.as_array_mut().expect("tools.json is an array");
    for c in crate::commands::COMMANDS {
        if let Some(a) = &c.mcp {
            list.push(json!({
                "name": crate::commands::tool_name(c.id),
                "description": a.about,
                "inputSchema": serde_json::from_str::<Value>(a.params).expect("a command's agent schema is JSON"),
            }));
        }
    }
    // develop_set's setting names are DevelopEdit's own fields, so the list
    // cannot drift from the struct.
    // the four stored crop insets are refused by name: an agent's crop is crop_box (#1093)
    let mut names: Vec<String> = crate::commands::develop::normalize(&Value::Null).keys().filter(|k| !matches!(k.as_str(), "crop_left" | "crop_top" | "crop_right" | "crop_bottom")).cloned().collect();
    names.push("crop_box [x1, y1, x2, y2]".to_string());
    if let Some(tool) = all.as_array_mut().and_then(|l| l.iter_mut().find(|t| t["name"] == "develop_set")) {
        tool["inputSchema"]["properties"]["settings"]["description"] =
            json!(format!("Develop settings by name, in the units Develop shows. One or more of: {}.", names.join(", ")));
    }
    all
}

/// The history of changes in a scope, newest first — the list a history panel
/// would show (JW: available over MCP now, the panel later).
fn history_list(cat: &Catalog, state: &crate::privacy::PrivacyState, scope: &str, limit: usize) -> Result<Value, String> {
    let rows = cat.history_list(scope, limit).map_err(|e| e.to_string())?;
    let now = std::time::Instant::now();
    if rows.is_empty() {
        return Ok(text_reply(format!("No history in '{scope}' yet.")));
    }
    let mut out = format!(
        "History for '{scope}', newest first. `history_undo` reverses the newest applied step; `history_redo` re-applies the most recently undone.

id | when | who | what | state
"
    );
    for h in rows {
        let word = if h.undone { "undone (redo-able)" } else { "applied" };
        // A step in a shut Locked collection is only that: no label, name, path or actor (#707 item 8d). One whose collection cannot be told is
        // treated the same while any lock is shut.
        if crate::privacy::step_place(cat, state, &h, now) != crate::privacy::StepPlace::Free {
            out.push_str(&format!("{} | {} | - | A change in a locked collection | {word}
", h.id, fmt_stamp(Some(h.created_at as i64))));
            continue;
        }
        out.push_str(&format!("{} | {} | {} | {} | {word}
", h.id, fmt_stamp(Some(h.created_at as i64)), h.actor, h.label));
    }
    Ok(text_reply(out))
}

/// Claude's `history_undo` / `history_redo` (or the same through `command_run`) acts on the newest step of a scope; refuse it, and change
/// nothing, when that step is inside a shut Locked collection, or when its collection cannot be told while any lock is shut (#707 item 8d).
/// JW's own Undo in Storylight is not this: he owns the collections.
fn history_step_refusal(ctx: &McpCtx, tool: Option<&str>, args: Option<&Value>) -> Option<String> {
    let (redo, params) = match tool {
        Some("history_undo") => (false, args.cloned()),
        Some("history_redo") => (true, args.cloned()),
        Some("command_run") => {
            let a = args?;
            let params = match a.get("params") {
                Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
                Some(v) => Some(v.clone()),
                None => None,
            };
            match a.get("id").and_then(Value::as_str) {
                Some("history.undo") => (false, params),
                Some("history.redo") => (true, params),
                _ => return None,
            }
        }
        _ => return None,
    };
    let get = |k: &str| params.as_ref().and_then(|p| p.get(k)).and_then(Value::as_str);
    let scope = history_scope(&ctx.catalog, get("scope"), get("collection_id"), get("filename")).ok()?;
    let entry = ctx.catalog.transaction(|tx| if redo { tx.history_redo_next(&scope) } else { tx.history_undo_next(&scope) }).ok().flatten()?;
    match crate::privacy::step_place(&ctx.catalog, &ctx.privacy, &entry, std::time::Instant::now()) {
        crate::privacy::StepPlace::Free => None,
        crate::privacy::StepPlace::Shut(name) => Some(crate::privacy::locked_message(&name)),
        crate::privacy::StepPlace::Unknown => Some(crate::privacy::UNKNOWN_STEP.to_string()),
    }
}

/// What an HDR merge tool is refused with while a collection is shut and the merge's own cannot be told.
const UNKNOWN_MERGE: &str = "A collection is locked and Storylight cannot tell which collection this merge is in, so this call was refused. Unlock it in Storylight.";

/// #1075: the HDR tools name a merge, not a collection or a path, so the lock check above sees nothing in their arguments: the merge's collection is
/// read from its recipe and checked the same way. (Also for `command_run`, whose `params` may be JSON text.)
fn merge_refusal(ctx: &McpCtx, args: Option<&Value>) -> Option<String> {
    let args = args?;
    let params = match args.get("params") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        v => v.cloned(),
    };
    let merge = args.get("merge").or_else(|| params.as_ref().and_then(|p| p.get("merge"))).and_then(Value::as_str)?;
    let now = std::time::Instant::now();
    match crate::privacy::shut_collections(&ctx.catalog, &ctx.privacy, now) {
        Ok(shut) if shut.is_empty() => return None,
        Ok(_) => {}
        Err(_) => return Some(UNKNOWN_MERGE.into()),
    }
    let Some(collection) = crate::commands::hdr::recipe_json(merge).and_then(|r| r["collection"].as_str().map(String::from)) else {
        return Some(UNKNOWN_MERGE.into());
    };
    crate::privacy::mcp_refusal(&ctx.catalog, &ctx.privacy, Some(&json!({ "path": collection })), now)
}

/// The history scope a history tool addresses: one photo's Develop history when
/// `collection_id` + `filename` name a photo, else `scope` (default: the library).
fn history_scope(
    cat: &Catalog,
    scope: Option<&str>,
    collection_id: Option<&str>,
    filename: Option<&str>,
) -> Result<String, String> {
    match (collection_id, filename) {
        (Some(id), Some(f)) => {
            let dir = collection_dir(cat, id)?;
            let Some(p) = frame_file(&dir, f) else {
                return Err(format!("{f} is not in this collection. Use frame_list."));
            };
            Ok(crate::commands::develop::scope(&p.to_string_lossy()))
        }
        (None, Some(_)) | (Some(_), None) => {
            Err("To address one photo's Develop history pass both collection_id and filename.".into())
        }
        (None, None) => Ok(scope.unwrap_or(crate::commands::history::LIBRARY).to_string()),
    }
}

// ------------------------------------------------------------- stack writes
//
// Assistant stack edits (TODO #55b) send exactly the requests the culling UI
// sends — `stack.set` and `stack.name.set` — tagged `actor: assistant`. So each is
// one step in the library history ("Claude: …"), undoable by Ctrl+Z or the
// `history_undo` tool, and every screen showing the collection repaints from the
// `stack.changed` fact. Nothing here writes the catalog directly.

fn bus_request(topic: &str, payload: Value) -> Result<Value, String> {
    let by_claude = payload.get("actor").and_then(Value::as_str) == Some("assistant");
    let reply = storylight_bus::bus().call(
        storylight_bus::Message::backend(topic, payload),
        std::time::Duration::from_secs(30),
    )?;
    // A task Claude started is one Claude may cancel (`task_cancel`).
    if by_claude && topic != "task.cancel" {
        if let Some(task) = reply.get("task").and_then(Value::as_u64) {
            crate::tasks::mark_assistant(task);
        }
    }
    Ok(reply)
}

/// Name (or clear the name of) the stack `uuid` in `dir`. The name is keyed by
/// the grouping key the UI shows the stack under, so it is looked up rather
/// than built here.
fn name_stack(cat: &Catalog, dir: &str, uuid: &str, name: &str) -> Result<(), String> {
    let groupings = crate::library_cmds::shown_stacks(cat, dir)?;
    let key = groupings
        .iter()
        .find(|g| g.uuid.as_deref() == Some(uuid))
        .map(|g| g.key.clone())
        .ok_or_else(|| format!("Stack {uuid} was not found in its collection after the edit."))?;
    bus_request(
        crate::commands::name::TOPIC,
        json!({ "key": key, "name": name, "actor": Actor::Assistant }),
    )?;
    Ok(())
}

/// The stored stack `uuid` without the frames whose files have gone from its folder (#1157): what an agent is shown and edits.
fn shown_stack(cat: &Catalog, uuid: &str) -> Result<Option<storylight_catalog::StackDetail>, String> {
    let mut stack = cat.stack_by_uuid(uuid).map_err(|e| e.to_string())?;
    if let Some(s) = stack.as_mut() {
        let mut gone = crate::missing::Gone::new(cat);
        s.paths.retain(|p| !gone.has(p));
        s.files.retain(|f| s.paths.iter().any(|p| pathkey::file_name(p).eq_ignore_ascii_case(f)));
    }
    Ok(stack)
}

/// A stack's collection folder, from its first member.
fn stack_dir(stack: &storylight_catalog::StackDetail) -> Result<String, String> {
    stack.paths
        .first()
        .and_then(|p| pathkey::parent(p))
        .map(str::to_string)
        .ok_or_else(|| format!("Stack {} has no frames.", stack.uuid))
}

fn check_members(dir: &str, names: &[String]) -> Result<(), String> {
    let missing: Vec<&str> = names
        .iter()
        .filter(|f| frame_file(dir, f).is_none())
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")))
    }
}

fn create_stack(cat: &Catalog, collection_id: &str, filenames: &[String], name: Option<&str>) -> Result<Value, String> {
    if filenames.is_empty() {
        return Err("filenames is required: the frames that make up the new stack.".into());
    }
    let dir = collection_dir(cat, collection_id)?;
    check_members(&dir, filenames)?;
    let reply = bus_request(
        crate::commands::stack::TOPIC,
        json!({ "path": dir, "uuid": Value::Null, "images": filenames, "actor": Actor::Assistant }),
    )?;
    let uuid = reply.get("uuid").and_then(Value::as_str).ok_or("the stack request returned no stack id")?.to_string();
    if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
        name_stack(cat, &dir, &uuid, n)?;
    }
    Ok(text_reply(format!(
        "Created stack {uuid} with {} frame(s){}. Frames were taken out of any stack they were in \
         (a frame is in one stack at most). One undoable step in the library history.",
        filenames.len(),
        name.map(|n| format!(", named \"{n}\"")).unwrap_or_default()
    )))
}

/// Change a stack's members and/or name. Membership is computed here as one new
/// set — (replace, or current) + add + merged stacks − remove — and sent as one
/// request, so the whole edit is one undo step.
#[allow(clippy::too_many_arguments)]
fn update_stack(
    cat: &Catalog,
    stack_id: &str,
    replace: Option<Vec<String>>,
    add: &[String],
    remove: &[String],
    merge_stacks: &[String],
    name: Option<&str>,
) -> Result<Value, String> {
    let Some(stack) = shown_stack(cat, stack_id)? else {
        return Err(format!("No stack with id {stack_id}. Use sheet_list."));
    };
    let dir = stack_dir(&stack)?;
    let membership_change =
        replace.is_some() || !add.is_empty() || !remove.is_empty() || !merge_stacks.is_empty();
    if !membership_change && name.is_none() {
        return Err("Nothing to change: pass filenames / add_filenames / remove_filenames / merge_stacks and/or name.".into());
    }

    let mut summary = Vec::new();
    if membership_change {
        let mut set: Vec<String> = replace.unwrap_or_else(|| stack.files.clone());
        let mut merged = 0;
        for other in merge_stacks {
            if other == stack_id {
                continue;
            }
            let Some(o) = shown_stack(cat, other)? else {
                return Err(format!("No stack with id {other} to merge. Use sheet_list."));
            };
            if stack_dir(&o)? != dir {
                return Err(format!("Stack {other} is in a different collection; stacks only merge within one."));
            }
            set.extend(o.files);
            merged += 1;
        }
        set.extend(add.iter().cloned());
        set.retain(|f| !remove.contains(f));
        set.sort();
        set.dedup();
        if set.is_empty() {
            return Err("That would leave the stack empty. To dissolve it, use stack_set with dissolve: true.".into());
        }
        check_members(&dir, &set)?;
        bus_request(
            crate::commands::stack::TOPIC,
            json!({ "path": dir, "uuid": stack_id, "images": set, "actor": Actor::Assistant }),
        )?;
        summary.push(format!("now {} frame(s) (was {})", set.len(), stack.files.len()));
        if merged > 0 {
            summary.push(format!("merged {merged} stack(s) in - they no longer exist"));
        }
    }
    if let Some(n) = name {
        name_stack(cat, &dir, stack_id, n)?;
        summary.push(if n.trim().is_empty() { "name cleared".into() } else { format!("named \"{}\"", n.trim()) });
    }
    Ok(text_reply(format!(
        "Stack {stack_id}: {}. Each change is one undoable step in the library history.",
        summary.join("; ")
    )))
}

fn delete_stack(cat: &Catalog, stack_id: &str) -> Result<Value, String> {
    let Some(stack) = shown_stack(cat, stack_id)? else {
        return Err(format!("No stack with id {stack_id}. Use sheet_list."));
    };
    let dir = stack_dir(&stack)?;
    bus_request(
        crate::commands::stack::TOPIC,
        json!({ "path": dir, "uuid": stack_id, "images": Value::Null, "actor": Actor::Assistant }),
    )?;
    Ok(text_reply(format!(
        "Dissolved stack {stack_id}: its {} frame(s) are now unstacked (no photo is deleted or changed). \
         One undoable step in the library history.",
        stack.files.len()
    )))
}

/// Undo or redo one step, by sending the same request Ctrl+Z / Ctrl+Shift+Z do.
fn history_step(scope: &str, redo: bool, step: Option<i64>) -> Result<Value, String> {
    let topic = if redo { crate::commands::history::REDO } else { crate::commands::history::UNDO };
    // Without a step id the assistant reverses only its own step; naming the id of the step on top is the
    // deliberate way to reverse anyone's (#379).
    let mut payload = json!({ "scope": scope, "actor": Actor::Assistant });
    match step {
        Some(id) => payload["expected"] = json!(id),
        None => payload["own_only"] = json!(true),
    }
    let reply = storylight_bus::bus().call(storylight_bus::Message::backend(topic, payload), std::time::Duration::from_secs(30))?;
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
        Some(status @ ("stale" | "not_yours")) => {
            let top = reply.get("top").cloned().unwrap_or(Value::Null);
            let (id, who, what) = (
                top.get("id").and_then(Value::as_i64).unwrap_or(0),
                top.get("actor").and_then(Value::as_str).unwrap_or("someone"),
                top.get("label").and_then(Value::as_str).unwrap_or(""),
            );
            let verb = if redo { "redo" } else { "undo" };
            let why = if status == "stale" { "that is not the step you named" } else { "it is not your step" };
            format!(
                "Nothing changed. The newest step is now #{id} by {who}: \"{what}\" - {why}. To {verb} it anyway, call again with step {id}; to {verb} your own step, wait until it is on top (history_list shows the order)."
            )
        }
        _ => format!("Nothing to {} in '{scope}'.", if redo { "redo" } else { "undo" }),
    };
    let text = match reply.get("note").and_then(Value::as_str) {
        Some(note) => format!("{text} {note}"),
        None => text,
    };
    Ok(text_reply(text))
}

/// The reply while the region model is being downloaded (#1132).
fn on_its_way(getting: &str) -> String {
    format!("{getting} It is downloaded once (see the Tasks panel; models_list says when it is in), and what you asked for goes ahead by itself when it lands.")
}

fn text_reply(body: String) -> Value {
    json!({ "content": [{ "type": "text", "text": body }] })
}

/// `units_convert` (#935): points, sizes and rects between full-size pixels (the one unit every tool speaks) and fractions, percent, the
/// pixels of an image a tool returned, and the cropped view. Names a photo (`collection_id` + `filename`) or gives its `width` and
/// `height`; with a photo, `cropped` reads that photo's own crop and turns.
fn units_convert_tool(cat: &Catalog, args: &Value) -> Result<String, String> {
    use crate::units::{convert, CropView, Frame};
    let num = |k: &str| args.get(k).and_then(Value::as_f64);
    let mut view = None;
    let frame = match (args.get("collection_id").and_then(Value::as_str), args.get("filename").and_then(Value::as_str)) {
        (Some(cid), Some(name)) => {
            let dir = collection_dir(cat, cid)?;
            let file = frame_file(&dir, name).ok_or_else(|| format!("{name} is not in this collection (see frame_list)."))?;
            let path = file.to_string_lossy().into_owned();
            let dims = cat.dims_under(&dir).map_err(|e| e.to_string())?;
            let (w, h) = dims.get(&storylight_catalog::pathkey::canon(&path)).copied().ok_or_else(|| format!("{name}'s size is not known yet."))?;
            if let Some(stored) = cat.develop_get(&path).ok().flatten().and_then(|(j, _)| serde_json::from_str::<Value>(&j).ok()) {
                let f = |k: &str| stored.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                if stored.get("straighten").and_then(Value::as_f64).unwrap_or(0.0) != 0.0 || f("flip_h") != 0.0 || stored.get("flip_h").and_then(Value::as_bool) == Some(true) || stored.get("flip_v").and_then(Value::as_bool) == Some(true) {
                    view = None;
                } else {
                    view = Some(CropView { left: f("crop_left"), top: f("crop_top"), right: f("crop_right"), bottom: f("crop_bottom"), quarters: stored.get("rotate_quarters").and_then(Value::as_i64).unwrap_or(0) as i32 });
                }
            } else {
                view = Some(CropView { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0, quarters: 0 });
            }
            Frame { w: w as f64, h: h as f64 }
        }
        _ => match (num("width"), num("height")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Frame { w, h },
            _ => return Err("name the photo (collection_id and filename) or give its full-size width and height in pixels.".into()),
        },
    };
    let out = convert(args, frame, view)?;
    Ok(serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?)
}

/// `note` in front of a text reply's text.
fn prepend_text(mut reply: Value, note: &str) -> Value {
    if let Some(t) = reply.pointer_mut("/content/0/text") {
        if let Some(old) = t.as_str() {
            *t = Value::String(format!("{note}{old}"));
        }
    }
    reply
}

/// What a tool that measures on demand (#535) says when it had to wait: nothing under a second, else how long and, when the machine
/// was the hold-up, why (the health gate's own cause, the same words as the UI's "Waiting:" line), so Claude can tell JW.
fn wait_note(waited: std::time::Duration, cause: Option<&str>) -> Option<String> {
    if waited <= std::time::Duration::from_secs(1) {
        return None;
    }
    let secs = waited.as_secs_f64().round() as u64;
    Some(match cause {
        Some(c) => format!("Measured after waiting {secs} s: {c}."),
        None => format!("Measured after waiting {secs} s."),
    })
}

/// Run a tool that may measure frames now, and add [`wait_note`] to the end of its text when it waited.
fn with_wait_note(run: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    let started = std::time::Instant::now();
    let mut reply = run()?;
    let cause = crate::health::latest().and_then(|h| h.wait_cause());
    if let Some(note) = wait_note(started.elapsed(), cause.as_deref()) {
        if let Some(t) = reply.pointer_mut("/content/0/text") {
            if let Some(old) = t.as_str() {
                *t = Value::String(format!("{old}\n{note}\n"));
            }
        }
    }
    Ok(reply)
}

/// A text histogram of scores by grade (A..F, the README's bands), with the
/// range and median — what an assistant needs to choose a sensible `min_score`
/// rather than guess one. Empty input reads as such.
fn grade_histogram(label: &str, scores: &[f32]) -> String {
    if scores.is_empty() {
        return format!("{label}: no frames scored.\n");
    }
    let mut sorted = scores.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let mut out = format!(
        "{label} ({} frames): min {:.1}, median {:.1}, max {:.1}\n",
        sorted.len(),
        sorted[0],
        median,
        sorted[sorted.len() - 1]
    );
    let widest = ['A', 'B', 'C', 'D', 'F']
        .iter()
        .map(|g| sorted.iter().filter(|&&s| Score::new(s).letter() == *g).count())
        .max()
        .unwrap_or(0)
        .max(1);
    for (g, range) in [('A', "3.5+   "), ('B', "2.5-3.5"), ('C', "1.5-2.5"), ('D', "0.7-1.5"), ('F', "<0.7   ")] {
        let n = sorted.iter().filter(|&&s| Score::new(s).letter() == g).count();
        let bar = "#".repeat((n * 30).div_ceil(widest));
        out.push_str(&format!("  {g} {range} | {n:>4} {bar}\n"));
    }
    out
}

/// The photos an Auto run left alone, for the agent's answer (#1143): their file names; empty when it left none.
fn left_alone_names(reply: &Value) -> String {
    let names: Vec<&str> = reply["not_raw"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(storylight_ingest::pathkey::file_name)).collect()).unwrap_or_default();
    if names.is_empty() {
        String::new()
    } else {
        format!("\nLeft alone, not raw: {}.", names.join(", "))
    }
}

/// A frame in a collection folder, by file name: `Some` only when `name` is a
/// bare file name (no separators, no `..`, no drive) and the file exists. So a
/// tool can't be pointed at a file outside the collection it names.
fn frame_file(dir: &str, name: &str) -> Option<std::path::PathBuf> {
    let bare = std::path::Path::new(name).file_name() == Some(std::ffi::OsStr::new(name));
    let p = std::path::Path::new(dir).join(name);
    // a photo, not any file in the folder: a sidecar or a stray file would get a flag row (MCP-29)
    (bare && p.is_file() && storylight_ingest::is_media_path(&p)).then_some(p)
}

/// The catalog flag as the word the culling UI uses (P/K/X/U -> pick/keep/reject/-).
fn flag_word(f: i8) -> &'static str {
    match f {
        1 => "pick",
        2 => "keep",
        -1 => "reject",
        _ => "-",
    }
}

/// A frame's flag from a `flags_under` map. The map's keys are canonical
/// (lowercase, forward slashes); a path built with `read_dir` or `Path::join`
/// mixes separators on Windows, so it is canonicalised before the lookup (#216).
fn flag_in(flags: &std::collections::BTreeMap<String, i8>, path: &str) -> i8 {
    flags.get(&pathkey::canon(path)).copied().unwrap_or(0)
}

/// The flags of every folder `paths` sit in, merged (a sheet may mix folders).
fn flags_for(cat: &Catalog, paths: &[String]) -> std::collections::BTreeMap<String, i8> {
    let mut dirs: Vec<String> = paths.iter().filter_map(|p| pathkey::parent(&pathkey::canon(p)).map(str::to_string)).collect();
    dirs.sort();
    dirs.dedup();
    dirs.iter().flat_map(|d| cat.flags_under(d).unwrap_or_default()).collect()
}

/// The flag of each of `paths`, in order.
fn sheet_flags(cat: &Catalog, paths: &[String]) -> Vec<i8> {
    let flags = flags_for(cat, paths);
    paths.iter().map(|p| flag_in(&flags, p)).collect()
}

/// What `collection_list` shows (#90): `place` is "all", "library" (every collection that is not in an Overflow place) or "overflow"; the list is
/// paged by `offset` and `limit`; a folder in which every catalogued file failed to decode holds nothing to show and is left out unless
/// `show_undecodable`. A Locked collection that is shut is by name only, so it is never judged by what is inside it.
fn collection_list(cat: &Catalog, state: &crate::privacy::PrivacyState, place: &str, offset: usize, limit: usize, show_undecodable: bool) -> Result<Value, String> {
    if !matches!(place, "all" | "library" | "overflow") {
        return Err(format!("place is 'all', 'library' or 'overflow', not '{place}'."));
    }
    let rows = cat.collections_with_ids().map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(text_reply("The catalog has no collections yet.".into()));
    }
    let settings = cat.settings();
    let privacy = cat.collection_privacy_all().map_err(|e| e.to_string())?;
    let now = std::time::Instant::now();
    // The ones this list is about, in the catalog's order; the page is cut from them.
    let mut kept = Vec::new();
    let mut hidden = 0usize;
    for (uuid, path, name) in rows {
        if place != "all" && storylight_catalog::is_read_only_in(&settings, &path) != (place == "overflow") {
            continue;
        }
        let p = privacy.get(&pathkey::canon(&path)).cloned().unwrap_or_default();
        let shut = p.locked && !state.is_open(&p, now);
        let summary = if shut { None } else { Some(cat.photo_summary_in(&path).map_err(|e| e.to_string())?) };
        if !show_undecodable && summary.as_ref().is_some_and(|s| s.photos > 0 && s.undecodable == s.photos) {
            hidden += 1;
            continue;
        }
        kept.push((uuid, path, name, p, shut, summary));
    }
    let total = kept.len();
    if total == 0 {
        let mut said = format!("No collections{} to list.", if place == "all" { String::new() } else { format!(" in place '{place}'") });
        if hidden > 0 {
            said.push_str(&format!(" {hidden} folder(s) holding only files that could not be decoded are hidden (show_undecodable lists them)."));
        }
        return Ok(text_reply(said));
    }
    let mut out = String::from(
        "collection_id | name | frames | dates | stacks | tags | path | access | status\n",
    );
    let statuses = cat.collection_statuses().map_err(|e| e.to_string())?;
    let status_ids = cat.collection_status_map().map_err(|e| e.to_string())?;
    let status_of = |path: &str| status_ids.get(&pathkey::canon(path)).and_then(|id| statuses.iter().find(|s| s.id == *id)).map(|s| s.name.clone()).unwrap_or_else(|| "-".to_string());
    let unopened = kept.iter().filter(|k| k.5.as_ref().is_some_and(|s| s.photos == 0)).count();
    let page: Vec<_> = kept.iter().skip(offset).take(limit).collect();
    for (uuid, path, name, p, shut, summary) in &page {
        let access = crate::privacy::access_words(p, state, now);
        // A Locked collection that is not unlocked in Storylight is its name and nothing else: no counts, dates, tags or folder (#707 item 8c)
        let Some(s) = summary.as_ref().filter(|_| !shut) else {
            out.push_str(&format!("{uuid} | {name} | - | - | - | - | - | {access} | -\n"));
            continue;
        };
        let (mut stacks, mut singles) = cat.stack_counts(uuid).map_err(|e| e.to_string())?;
        if !crate::missing::in_dir(cat, path).is_empty() {
            // as the grid shows them: what has gone from the folder is not counted (#1157)
            let shown = crate::library_cmds::shown_stacks(cat, path)?;
            let frames: Vec<usize> = shown.iter().filter(|g| g.uuid.is_some()).map(|g| g.frames.len()).collect();
            stacks = frames.iter().filter(|n| **n > 1).count();
            singles = frames.iter().filter(|n| **n == 1).count();
        }
        let photos = crate::missing::photos_shown(cat, path, s.photos); // a bracket is one photo (#1113)
        out.push_str(&format!(
            "{uuid} | {name} | {} | {} | {} | {} | {}\n",
            if s.photos == 0 { "-".to_string() } else { photos.to_string() },
            fmt_date_range(s.captured),
            if stacks + singles == 0 {
                "-".to_string()
            } else {
                format!("{stacks} (+{singles} single)")
            },
            match (s.photos, s.indexed) {
                (0, _) => "-".to_string(),
                (n, i) if i >= n => "yes".to_string(),
                (n, i) => format!("{i}/{n}"),
            },
            format!("{} | {access} | {}", pathkey::display(path), status_of(path))
        ));
    }
    out.push_str(
        "\naccess: '-' means nothing special; 'locked' means the user locked it with a password in Storylight, and every tool that touches it is refused until they unlock it there \
         ('unlocked in Storylight for N more minutes' means it is open now, and closes by itself); 'archived' and 'sensitive' are the user's own marks and change nothing for you. \
         You cannot unlock anything: ask the user.\n\nframes, dates, stacks and tags come from the catalog, so they fill in once a \
         collection has been opened in Storylight: '-' means not yet. frames counts the photos \
         the catalog has seen (an exposure bracket's raws count as one), which is fewer than the folder holds until it has been opened \
         (a 1 is usually a flag carried in from a sidecar). dates = EXIF capture range. tags = \
         whether the index pass has read every frame (frame_list and photo_search need it).\n",
    );
    out.push_str(&format!(
        "status = the collection's status, one of the user's own ('-' means none): {}. collection_status_set changes it.\n",
        if statuses.is_empty() { "the user has defined none".to_string() } else { statuses.iter().map(|s| format!("{} ({})", s.name, s.color)).collect::<Vec<_>>().join(", ") }
    ));
    if unopened > 0 {
        out.push_str(&format!("{unopened} collection(s) have not been opened yet.\n"));
    }
    // The window, and how to move it: the whole list can be hundreds of collections (Overflow's).
    let first = if page.is_empty() { 0 } else { offset + 1 };
    let last = offset + page.len();
    out.push_str(&format!(
        "showing {first}-{last} of {total} collections{}.",
        if place == "all" { String::new() } else { format!(" in place '{place}'") }
    ));
    if page.is_empty() {
        out.push_str(&format!(" The offset {offset} is past the end."));
    } else if last < total {
        out.push_str(&format!(" The next page is offset={last} (limit={limit})."));
    }
    out.push('\n');
    if hidden > 0 {
        out.push_str(&format!("{hidden} folder(s) holding only files that could not be decoded are not listed (show_undecodable: true lists them).\n"));
    }
    Ok(text_reply(out))
}

/// A collection's capture range as dates: one day, or "first to last".
fn fmt_date_range(range: Option<(i64, i64)>) -> String {
    use chrono::TimeZone;
    let day = |s: i64| {
        chrono::Local
            .timestamp_opt(s, 0)
            .single()
            .map(|t| t.format("%Y-%m-%d").to_string())
    };
    match range.map(|(lo, hi)| (day(lo), day(hi))) {
        Some((Some(a), Some(b))) if a == b => a,
        Some((Some(a), Some(b))) => format!("{a} to {b}"),
        _ => "-".into(),
    }
}

fn sheet_list(cat: &Catalog, collection_id: &str) -> Result<Value, String> {
    let Some(row) = cat.collection_row_for_uuid(collection_id).map_err(|e| e.to_string())? else {
        return Err(format!("No collection with id {collection_id}. Use collection_list."));
    };
    let mut stacks = cat.stacks_with_ids(row).map_err(|e| e.to_string())?;
    let gone = crate::missing::in_dir(cat, &collection_dir(cat, collection_id)?);
    for s in &mut stacks {
        s.2.retain(|f| !gone.contains(&f.to_lowercase()));
    }
    stacks.retain(|s| !s.2.is_empty());
    // Frames in no stack: a dissolved stack leaves its frames loose, and grouping
    // does not take them back. They have no stack_id, so list the filenames;
    // stack_set with collection_id + filenames stacks them again.
    let mut loose: Vec<String> = collection_dir(cat, collection_id)
        .and_then(|dir| cat.images_of(&dir).map_err(|e| e.to_string()))
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.filename)
        .filter(|f| !gone.contains(&f.to_lowercase()))
        .collect();
    if stacks.is_empty() && loose.is_empty() {
        return Ok(text_reply(
            "No stacks in this collection yet, so there are no sheets. Open the collection in Storylight once so the stacking pass can build its stacks."
                .into(),
        ));
    }
    // In shoot order (filenames are camera-sequential), each with its first and
    // last frame, so a stack can be tied back to a place in the shoot; single
    // frames are counted, not listed one per line (a skill-only cull found 17
    // of 39 "stacks" were singles, burying the real ones).
    let mut stacks: Vec<(String, Option<String>, Vec<String>)> = stacks
        .into_iter()
        .map(|(u, n, mut f)| {
            f.sort();
            (u, n, f)
        })
        .collect();
    stacks.sort_by(|a, b| a.2.first().cmp(&b.2.first()));
    let dir = collection_dir(cat, collection_id).unwrap_or_default();
    let units = crate::library_cmds::units_of(cat, &dir).unwrap_or_default();
    let stacked: std::collections::HashSet<String> =
        stacks.iter().flat_map(|p| p.2.iter().map(|f| f.to_ascii_lowercase())).collect();
    let (multi, singles): (Vec<_>, Vec<_>) = stacks.into_iter().partition(|p| p.2.len() > 1);
    let mut out = format!(
        "{} stack(s) for collection {collection_id}, in shoot order (+ {} single frame(s) below):\n\
         stack_id | name | frames | first - last\n",
        multi.len(),
        singles.len()
    );
    for (uuid, name, files) in &multi {
        out.push_str(&format!(
            "{uuid} | {} | {} | {} - {}\n",
            name.as_deref().unwrap_or("(unnamed)"),
            crate::library_cmds::photos_among(&units, &files.iter().map(|f| pathkey::canon(&pathkey::join(&dir, f))).collect::<Vec<_>>()),
            files.first().map(String::as_str).unwrap_or(""),
            files.last().map(String::as_str).unwrap_or(""),
        ));
    }
    if !singles.is_empty() {
        out.push_str("\nSingle frames (stack_id | frame):\n");
        for (uuid, _, files) in &singles {
            out.push_str(&format!("{uuid} | {}\n", files.first().map(String::as_str).unwrap_or("")));
        }
    }
    loose.retain(|f| !stacked.contains(&f.to_ascii_lowercase()));
    loose.sort();
    if multi.is_empty() && singles.is_empty() {
        out.push_str(
            "\nThere are no stacks: every stack was dissolved, or the stacking pass has not run \
             (open the collection in Storylight once).\n",
        );
    }
    if !loose.is_empty() {
        out.push_str(&format!(
            "\n{} unstacked frame(s), in no stack and with no stack_id (a dissolved stack leaves its frames here); \
             make a stack of them with stack_set (collection_id + filenames): {}\n",
            loose.len(),
            loose.join(", ")
        ));
    }
    Ok(text_reply(out))
}

/// Resolve a collection uuid to the folder it lives in.
fn collection_dir(cat: &storylight_catalog::Catalog, collection_id: &str) -> Result<String, String> {
    collection_row(cat, collection_id).map(|(path, _)| path)
}

fn fmt_stamp(secs: Option<i64>) -> String {
    use chrono::TimeZone;
    match secs.and_then(|s| chrono::Local.timestamp_opt(s, 0).single()) {
        Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "-".into(),
    }
}

fn capture_time_list(cat: &Catalog, collection_id: &str, limit: usize) -> Result<Value, String> {
    use storylight_ingest::capture;

    let dir = collection_dir(cat, collection_id)?;
    let removed = cat.excluded_files(&dir).unwrap_or_default(); // removed from Storylight (#859)
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("could not read {}: {e}", pathkey::display(&dir)))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && storylight_ingest::is_media_path(p))
        .filter(|p| !p.file_name().is_some_and(|n| removed.contains(&n.to_string_lossy().to_ascii_lowercase())))
        .collect();
    files.sort();
    if files.is_empty() {
        return Ok(text_reply(format!("{} holds no media files.", pathkey::display(&dir))));
    }

    let times: Vec<_> = files.iter().map(|p| capture::times_of(p)).collect();
    let drifted = times.iter().filter(|t| t.drifted(2)).count();
    let unreadable = times.iter().filter(|t| t.captured.is_none()).count();

    // Camera-fact tags come from the EXIF the index pass stored (no re-decode
    // here). Empty until that pass has run for this collection. Derived for the rows shown only (#272).
    let edits = cat.tag_edits_under(&dir).unwrap_or_default();
    let facts = analysis_facts_under(cat, &dir);
    let tag_map = tags_of_shown(&facts, times.iter().take(limit).map(|t| pathkey::canon(&t.path)), |p, exif, stats| tags_for(p, exif, stats, &edits));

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

/// The stored EXIF and stats of the photos under a folder (subfolders included), by canonical path: one catalog read, no
/// file touched.
type AnalysisFacts = std::collections::HashMap<String, (String, Option<String>, Option<String>)>;

fn analysis_facts_under(cat: &Catalog, dir: &str) -> AnalysisFacts {
    cat.analysis_under(dir).unwrap_or_default().into_iter().map(|(p, exif, stats)| (pathkey::canon(&p), (p, exif, stats))).collect()
}

/// The tags of the photos a listing shows, by canonical path, and only of those: deriving one reads the frame's analysis
/// record from disk (a stat and a parse), so a listing of 30 rows must not do it for every photo below the folder (#272).
/// `derive` gets the path, the stored EXIF and the stored stats.
fn tags_of_shown(
    facts: &AnalysisFacts,
    shown: impl IntoIterator<Item = String>,
    mut derive: impl FnMut(&str, Option<&str>, Option<&str>) -> Vec<String>,
) -> std::collections::HashMap<String, Vec<String>> {
    let mut out = std::collections::HashMap::new();
    for key in shown {
        if let Some((p, exif, stats)) = facts.get(&key) {
            let tags = derive(p, exif.as_deref(), stats.as_deref());
            out.insert(key, tags);
        }
    }
    out
}

/// All tags for one photo: camera-fact tags from the catalog's EXIF blob,
/// develop-state tags from its stats blob, and subject tags (person, people,
/// face, no-people) from the frame's analysis record (read, never decoded).
/// [`storylight_library::tags::FrameTags`] is the one derivation, shared with
/// the Analysis report's Tags section, so search, the listings and the report
/// agree.
fn tags_for(path: &str, exif: Option<&str>, stats: Option<&str>, edits: &TagEdits) -> Vec<String> {
    frame_tags_for(path, exif, stats, edits).all()
}

/// The hand corrections of tags (#691) of the photos in a folder, by canonical path.
type TagEdits = std::collections::BTreeMap<String, std::collections::BTreeMap<String, storylight_catalog::TagEdit>>;

/// [`tags_for`], with the corrections kept apart, for a listing that marks them.
fn frame_tags_for(path: &str, exif: Option<&str>, stats: Option<&str>, edits: &TagEdits) -> storylight_library::tags::FrameTags {
    let corrections = edits.get(&pathkey::canon(path)).cloned().map(crate::library_cmds::corrections_from).unwrap_or_default();
    storylight_library::tags::FrameTags::stored(path, exif, stats, &corrections)
}

/// Find photos carrying a tag ([`tags_for`]: camera-fact, develop-state or
/// subject). Scoped to one collection if given, else the whole catalog.
/// Read-only.
/// [`photo_search`] that leaves out the Locked collections that are not unlocked in Storylight, and says how many it did not search (#707 item 8e).
/// Naming a locked collection is refused before this is reached; this is the whole-catalog search.
fn photo_search_unlocked(ctx: &McpCtx, collection_id: Option<&str>, tag: Option<&str>, caption: Option<&str>, text: Option<&str>, limit: usize) -> Result<Value, String> {
    let shut = if collection_id.is_none() { crate::privacy::shut_collections(&ctx.catalog, &ctx.privacy, std::time::Instant::now())? } else { Vec::new() };
    let skip: Vec<String> = shut.iter().map(|(p, _)| p.clone()).collect();
    let mut reply = photo_search(&ctx.catalog, collection_id, tag, caption, text, limit, &skip)?;
    if !shut.is_empty() {
        let note = format!("\n{} locked collection{} not searched.", shut.len(), if shut.len() == 1 { "" } else { "s" });
        if let Some(t) = reply.pointer_mut("/content/0/text") {
            if let Some(s) = t.as_str() {
                *t = Value::String(format!("{s}{note}"));
            }
        }
    }
    Ok(reply)
}

/// `photo_search` with `words` (#790 step 2): the photos that best fit a phrase, from their stored image-text embeddings. Says so, and does nothing
/// else, where the text side of the model is not installed. A Locked collection that is not unlocked is left out (the ranking never reads it).
fn photo_search_words(ctx: &McpCtx, collection_id: Option<&str>, words: &str, limit: usize) -> Result<Value, String> {
    if !storylight_library::describe_words::words_available() {
        return Ok(text_reply(
            "Searching by what the photos show needs Storylight's image-text model (its text side), which is not installed here. Use tag, caption or text instead.".into(),
        ));
    }
    let scope = match collection_id {
        Some(id) => collection_dir(&ctx.catalog, id)?,
        None => String::new(),
    };
    let hits = crate::library_cmds::words_hits(&ctx.catalog, &ctx.privacy, words, &scope, limit, &|| false)?;
    let where_ = collection_id.map(|_| pathkey::display(&scope)).unwrap_or_else(|| "the catalog".into());
    if hits.is_empty() {
        return Ok(text_reply(format!(
            "No photo in {where_} fits '{}' yet. Only photos Storylight has already read with the image-text model are searched (open a collection once so its analysis pass runs).",
            words.trim()
        )));
    }
    let mut out = format!("{} photo(s) in {where_} that best fit '{}', best first.

score | photo
", hits.len(), words.trim());
    for h in &hits {
        out.push_str(&format!("{:.1} | {}
", h.score, pathkey::display(&h.hit.hit.path)));
    }
    Ok(text_reply(out))
}

fn photo_search(
    cat: &Catalog,
    collection_id: Option<&str>,
    tag: Option<&str>,
    caption: Option<&str>,
    text: Option<&str>,
    limit: usize,
    skip: &[String],
) -> Result<Value, String> {
    let skipped = |p: &str| skip.iter().any(|s| pathkey::canon(p) == pathkey::canon(s) || pathkey::is_under(p, s));
    let scope = match collection_id {
        Some(id) => collection_dir(cat, id)?,
        None => String::new(), // whole catalog
    };
    // Caption and text searches read the catalog's full-text index (#529, #697): every word, any order, a word may be part of
    // a longer one. `caption` looks in captions only; `text` in filenames, captions and tags.
    let by_column = |text: Option<&str>, column: Option<&str>| -> Result<Option<std::collections::BTreeMap<String, String>>, String> {
        match text.map(str::trim).filter(|c| !c.is_empty()) {
            Some(t) => Ok(Some(
                cat.photos_matching(&scope, t, column, usize::MAX / 2)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|(p, c)| (p, c.unwrap_or_default()))
                    .collect(),
            )),
            None => Ok(None),
        }
    };
    let by_caption = by_column(caption, Some("caption"))?;
    let by_text = by_column(text, None)?;
    // With both, a photo must be in both.
    let by_caption = match (by_caption, by_text) {
        (Some(a), Some(b)) => Some(a.into_iter().filter(|(p, _)| b.contains_key(p)).collect()),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let described = match (caption.map(str::trim).filter(|c| !c.is_empty()), text.map(str::trim).filter(|c| !c.is_empty())) {
        (Some(c), _) => ("whose caption contains", c),
        (None, Some(t)) => ("matching", t),
        _ => ("", ""),
    };
    let Some(tag) = tag.map(str::trim).filter(|t| !t.is_empty()) else {
        let mut gone = crate::missing::Gone::new(cat);
        let found: std::collections::BTreeMap<String, String> = by_caption.ok_or("tag, caption or text is required.")?.into_iter().filter(|(p, _)| !skipped(p) && !gone.has(p)).collect();
        let where_ = collection_id.map(|_| pathkey::display(&scope)).unwrap_or_else(|| "the catalog".into());
        let mut out = format!("{} photo(s) in {where_} {} '{}'.\n", found.len(), described.0, described.1);
        if !found.is_empty() {
            out.push_str("\nphoto | caption\n");
            for (p, c) in found.iter().take(limit) {
                out.push_str(&format!("{} | {}\n", pathkey::display(p), c.replace('\n', " ")));
            }
            if found.len() > limit {
                out.push_str(&format!("... and {} more\n", found.len() - limit));
            }
        }
        return Ok(text_reply(out));
    };
    let want = tag.to_ascii_lowercase();
    let mut gone = crate::missing::Gone::new(cat);
    // The tags are read from the index's tags line (#697), not from every photo's analysis record.
    let mut matches: Vec<(String, Vec<String>)> = cat
        .photos_with_tag(&scope, &want)
        .map_err(|e| e.to_string())?
        .into_iter()
        // With a caption or text too, both must hold.
        .filter(|(p, _)| by_caption.as_ref().map_or(true, |m| m.contains_key(&pathkey::canon(p))))
        .filter(|(p, _)| !skipped(p) && !gone.has(p))
        .collect();
    if matches.is_empty() {
        let indexing = cat.collections_with_untagged().map(|c| !c.is_empty()).unwrap_or(false);
        if indexing || cat.analysis_under(&scope).map(|r| r.is_empty()).unwrap_or(false) {
            return Ok(text_reply(
                "Nothing tagged yet — open the collection in Storylight once so the background camera-info and \
                 image-analysis passes can read it (tags are indexed in the background right after), then try again."
                    .into(),
            ));
        }
    }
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
        out.push_str("\n(The known tags. Camera-fact: wide, tall, wide-angle, telephoto, low-light, long-exposure, action, daylight, night. Develop-state: underexposed, overexposed, blown-highlights, crushed-blacks, flat, high-contrast, low-key, high-key, muted, vivid, warm-cast, cool-cast. Subject, once the person and face detectors have measured the frame: person, people, face, no-people. Expression, from the face models: smiling, eyes-closed. Object, from the same detector run: animal, bird, cat, dog, horse, sheep, cow, elephant, bear, zebra, giraffe, bicycle, car, motorbike, aeroplane, train, truck, boat, tie, frisbee, skis, snowboard, sports-ball, kite, skateboard, surfboard, wine-glass, book.)\n");
    }
    Ok(text_reply(out))
}

/// Which frames a contact sheet shows. A kept or draft stack is the original
/// case; the other two cover a folder that was never clustered, a hand-picked
/// selection, and "every Nth frame across the shoot" — the look-over an assistant
/// otherwise builds with hand-rolled montage scripts (TODO #153).
enum SheetSource {
    Stack(String),
    Frames { collection_id: String, filenames: Vec<String> },
    /// `stride` 0 = pick one that spreads `count` tiles across the whole shoot.
    Sample { collection_id: String, stride: usize },
}

/// The upper bound on tiles per sheet. A vision model downscales the whole
/// upload to ~1.15 MP, so past this each tile is too small to judge anything;
/// page with `offset` instead.
const SHEET_MAX_TILES: usize = 60;

/// A collection's `(folder, display name)` from its uuid.
fn collection_row(cat: &Catalog, collection_id: &str) -> Result<(String, String), String> {
    let rows = cat.collections_with_ids().map_err(|e| e.to_string())?;
    rows.into_iter()
        .find(|(uuid, ..)| uuid == collection_id)
        .map(|(_, path, name)| (path, name))
        .ok_or_else(|| format!("No collection with id {collection_id}. Use collection_list."))
}

/// A collection folder's media files, in filename order — the order
/// `frame_list` shows, so a sample's "every 10th" matches what it lists.
fn collection_media(cat: &Catalog, dir: &str) -> Result<Vec<std::path::PathBuf>, String> {
    let removed = cat.excluded_files(dir).unwrap_or_default(); // removed from Storylight (#859): not the collection's photos any more
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("could not read {}: {e}", pathkey::display(dir)))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && storylight_ingest::is_media_path(p))
        .filter(|p| !p.file_name().is_some_and(|n| removed.contains(&n.to_string_lossy().to_ascii_lowercase())))
        .collect();
    files.sort();
    Ok(files)
}

fn sheet_get(cat: &Catalog, source: SheetSource, tile: u32, count: usize, offset: usize, original: bool) -> Result<Value, String> {
    use base64::Engine;
    let count = count.clamp(1, SHEET_MAX_TILES);

    // Resolve the source to (paths, title, how-to-get-the-next-page). Paging is
    // by `offset` in every mode: into the stack / the filename list, or — for a
    // sample — the index of the first sampled frame.
    let (paths, title, total, more): (Vec<String>, String, usize, Option<usize>) = match source {
        SheetSource::Stack(id) => {
            let Some(stack) = shown_stack(cat, &id)? else {
                return Err(format!("No stack with id {id}. Use sheet_list."));
            };
            if stack.paths.is_empty() {
                return Err(format!("Stack {id} has no frames."));
            }
            let total = stack.paths.len();
            let page: Vec<String> = stack.paths.into_iter().skip(offset).take(count).collect();
            let title = format!(
                "{} - {} ({total} frames)",
                stack.collection_name,
                stack.name.unwrap_or_else(|| String::from("unnamed stack")),
            );
            let next = offset + page.len();
            (page, title, total, (next < total).then_some(next))
        }
        SheetSource::Frames { collection_id, filenames } => {
            let (dir, name) = collection_row(cat, &collection_id)?;
            let total = filenames.len();
            let mut page = Vec::new();
            let mut missing = Vec::new();
            for f in filenames.iter().skip(offset).take(count) {
                if let Some(p) = frame_file(&dir, f) {
                    page.push(p.to_string_lossy().into_owned());
                } else {
                    missing.push(f.as_str());
                }
            }
            if !missing.is_empty() {
                return Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let next = offset + page.len();
            (page, format!("{name} - {total} chosen frames"), total, (next < total).then_some(next))
        }
        SheetSource::Sample { collection_id, stride } => {
            let (dir, name) = collection_row(cat, &collection_id)?;
            let files = collection_media(cat, &dir)?;
            let total = files.len();
            if total == 0 {
                return Err(format!("{} holds no media files.", pathkey::display(&dir)));
            }
            let stride = if stride == 0 { total.div_ceil(count).max(1) } else { stride };
            let page: Vec<String> = files
                .iter()
                .skip(offset)
                .step_by(stride)
                .take(count)
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            if page.is_empty() {
                return Err(format!("offset {offset} is past the end ({total} frames)."));
            }
            let next = offset + stride * page.len();
            let title = format!("{name} - every {} of {total} frames, from #{}", ordinal(stride), offset + 1);
            (page, title, total, (next < total).then_some(next))
        }
    };

    // Flags come from the catalog so the sheet shows the culling already done.
    let flags = flags_for(cat, &paths);
    let frames = storylight_library::sheet::frames_from_paths(&paths, &|p: &str| flag_in(&flags, p));
    let cols = storylight_library::sheet::default_cols(frames.len());
    // Each tile is the photo as it is NOW: the current render, or one drawn here when it is missing or stale (#1091). Never the camera's own JPEG: a photo
    // that can't be drawn is a placeholder, named with its reason.
    let drawn_now = std::cell::Cell::new(0usize);
    let failed = std::cell::RefCell::new(Vec::<(String, String)>::new());
    let cancel = call_cancel();
    let tiles_done = std::cell::Cell::new(0usize);
    let source = |path: &str, px: u32| -> Option<Vec<u8>> {
        if cancel.is_set() {
            return None; // the rest of the tiles are placeholders at once; the call answers "cancelled" below
        }
        call_progress(tiles_done.get(), frames.len());
        tiles_done.set(tiles_done.get() + 1);
        if original {
            return match crate::rendered::original_thumb(cat, path, px, &cancel) {
                Ok(bytes) => {
                    drawn_now.set(drawn_now.get() + 1);
                    Some(bytes)
                }
                Err(why) => {
                    failed.borrow_mut().push((path.to_string(), why));
                    None
                }
            };
        }
        match crate::rendered::fresh_thumb(cat, path, px) {
            Ok((bytes, made)) => {
                if made {
                    drawn_now.set(drawn_now.get() + 1);
                }
                Some(bytes)
            }
            Err(why) => {
                failed.borrow_mut().push((path.to_string(), why));
                None
            }
        }
    };
    let sheet = storylight_library::sheet::render_with(&frames, &title, tile, cols, &source)
        .map_err(|e| format!("could not render the sheet: {e}"))?;
    if cancel.is_set() {
        return Err(CANCELLED.into());
    }
    let failed = failed.into_inner();

    let mut key = format!("{title}\n{} tiles, {} columns, reading order:\n", frames.len(), sheet.cols);
    for (n, name) in &sheet.index {
        key.push_str(&format!("{n}. {name}\n"));
    }
    if !sheet.undecodable.is_empty() {
        key.push_str(&format!("\nShown as placeholders, not decodable: {}\n", sheet.undecodable.join(", ")));
    }
    key.push_str(&pictures_line(&frames, drawn_now.get(), &failed, original));
    if let Some(next) = more {
        key.push_str(&format!(
            "\nMore frames remain ({total} in all): call again with offset {next} for the next sheet.\n"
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

/// The sheet's line about its pictures (#1091): every tile is the photo as it is now (Storylight's own render, edits shown); how many had to be drawn for this
/// call; and the frames that could not be drawn, named with the reason (their tiles are placeholders, never the camera's JPEG).
fn pictures_line(frames: &[storylight_library::sheet::SheetFrame], drawn_now: usize, failed: &[(String, String)], original: bool) -> String {
    let shown = frames.len().saturating_sub(failed.len());
    let mut s = String::new();
    if shown > 0 && original {
        s.push_str(&format!("\nPictures: {shown} ORIGINALS (Storylight's own render of the raw with no edits, drawn fresh for this call; not the photos as they are now)"));
        s.push_str(".\n");
    } else if shown > 0 {
        s.push_str(&format!("\nPictures: {shown} as the photos are now (Storylight's own render, edits shown)"));
        if drawn_now > 0 {
            s.push_str(&format!(", {drawn_now} drawn fresh for this call"));
        }
        s.push_str(".\n");
    }
    if !failed.is_empty() {
        let name_of = |p: &str| frames.iter().find(|f| f.path == p).map(|f| f.filename.clone()).unwrap_or_else(|| p.to_string());
        s.push_str("Not drawn (no picture is given for these): ");
        s.push_str(&failed.iter().map(|(p, why)| format!("{}: {why}", name_of(p))).collect::<Vec<_>>().join("; "));
        s.push_str(".\n");
    }
    s
}

/// "frame" for 1, "2nd frame", "10th frame" — for a sheet title.
fn ordinal(n: usize) -> String {
    if n == 1 {
        return "frame".into();
    }
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix} frame")
}

/// Rank a stack's frames best-first by the composite `rank_score`, flag the
/// suggested winner, and show each frame's ranking sub-scores and its weakest-
/// issue acceptability score. Reuses `storylight_library`'s scoring (the same the
/// drawer's trophy/auto-order use); the sharpness read is disk-cached, so a warm
/// collection is fast and a cold one costs one preview decode per frame.
fn stack_rank_get(cat: &Catalog, stack_id: &str, limit: usize) -> Result<Value, String> {
    let Some(stack) = shown_stack(cat, stack_id)? else {
        return Err(format!("No stack with id {stack_id}. Use sheet_list."));
    };
    if stack.paths.is_empty() {
        return Err(format!("Stack {stack_id} has no frames."));
    }
    let flags = pathkey::parent(&stack.paths[0])
        .map(|dir| cat.flags_under(dir).unwrap_or_default())
        .unwrap_or_default();
    // A score the user set by hand replaces the measured one (#710).
    let hand = pathkey::parent(&stack.paths[0]).map(|dir| cat.scores_under(dir).unwrap_or_default()).unwrap_or_default();

    struct Row {
        name: String,
        rank: f32,
        sharp: f32,
        exp: f32,
        con: f32,
        col: f32,
        accept: f32,
        flag: i8,
        /// Nothing could be measured (an unreadable file): last, and never the winner (#373).
        unmeasured: bool,
        /// The score the user set by hand, if any, and the measured rank it replaced.
        hand: Option<(f32, f32)>,
    }
    // Each frame is judged in its burst (the stack's frames with their capture
    // times), as the app's own ranking does.
    let times: std::collections::HashMap<String, Option<i64>> = pathkey::parent(&stack.paths[0])
        .map(|dir| cat.images_of(dir).unwrap_or_default().into_iter().map(|i| (i.path, i.captured_at)).collect())
        .unwrap_or_default();
    let frames: Vec<(String, Option<i64>)> =
        stack.paths.iter().map(|path| (path.clone(), times.get(&pathkey::canon(path)).copied().flatten())).collect();
    // A client that cancels stops the measuring between frames; what was measured is stored, so asking again goes on from there (#667).
    let cancel = call_cancel();
    let Some(ranked) = storylight_library::rank_stack_until(&frames, &|| cancel.is_set()) else {
        return Err(CANCELLED.into());
    };
    let mut rows: Vec<Row> = ranked
        .into_iter()
        .zip(stack.paths.iter().zip(stack.files.iter()))
        .map(|(((sharp, exp, con, col, rank), issues), (path, name))| {
            let mut accept = issues.iter().map(|i| i.score).fold(4.0_f32, f32::min);
            let flag = flag_in(&flags, path);
            let mut unmeasured = issues.iter().any(|i| i.kind == "unmeasured");
            let mut rank = rank;
            let mut hand_row = None;
            if let Some(h) = hand.get(&pathkey::canon(path)) {
                let h = f32::from(*h) / 100.0;
                hand_row = Some((h, rank));
                (rank, accept, unmeasured) = (h, h, false);
            }
            Row { name: name.clone(), rank, sharp, exp, con, col, accept, flag, unmeasured, hand: hand_row }
        })
        .collect();
    // Best first; ties broken by sharpness then filename (stable), per best-of-stack. A rejected frame sorts by its
    // rank like any other but never wins (storylight_library::winner).
    rows.sort_by(|a, b| {
        a.unmeasured
            .cmp(&b.unmeasured)
            .then(b.rank.partial_cmp(&a.rank).unwrap_or(std::cmp::Ordering::Equal))
            .then(b.sharp.partial_cmp(&a.sharp).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.name.cmp(&b.name))
    });
    let contenders: Vec<storylight_library::winner::Contender> =
        rows.iter().map(|r| storylight_library::winner::Contender { rank: (!r.unmeasured).then_some(r.rank), rejected: r.flag == -1, dng: r.name.to_ascii_lowercase().ends_with(".dng") }).collect();
    let winner = storylight_library::winner::decide(&contenders).winner;

    let total = rows.len();
    let mut out = format!(
        "{} - {} ({total} frames), ranked best-first\n\n# | frame | rank (grade) | sharp exp con col | accept | flag\n",
        stack.collection_name,
        stack.name.clone().unwrap_or_else(|| String::from("unnamed stack")),
    );
    // Scores this close are noise, not a verdict (a cull saw 3.77 vs 3.75 and
    // 3.15 vs 3.15 decide "winners"): mark every frame within RANK_TIE of the
    // top as tied, so the caller knows to choose by eye.
    const RANK_TIE: f32 = 0.05;
    let top = winner.map(|w| rows[w].rank).unwrap_or(0.0);
    let eligible = |r: &Row| !r.unmeasured && r.flag != -1;
    let tied = rows.iter().filter(|r| eligible(r) && top - r.rank <= RANK_TIE).count();
    for (i, r) in rows.iter().take(limit).enumerate() {
        let tag = match (Some(i) == winner, eligible(r) && tied > 1 && top - r.rank <= RANK_TIE) {
            _ if r.unmeasured => " [unmeasured: could not be read]",
            _ if r.flag == -1 => " [rejected]",
            (_, true) => " [tied for top]",
            (true, false) => " [winner]",
            _ => "",
        };
        let rank_text = match r.hand {
            Some((h, measured)) => format!("{h:.2} (yours; measured {measured:.2})"),
            None => format!("{:.2}", r.rank),
        };
        out.push_str(&format!(
            "{}{} | {} | {} ({}) | {:.2} {:.2} {:.2} {:.2} | {:.1} ({}) | {}\n",
            i + 1,
            tag,
            r.name,
            rank_text,
            Score::new(r.rank).letter(),
            r.sharp,
            r.exp,
            r.con,
            r.col,
            r.accept,
            Score::new(r.accept).letter(),
            flag_word(r.flag),
        ));
    }
    if total > limit {
        out.push_str(&format!("... and {} more\n", total - limit));
    }
    out.push_str(
        "\nrank = weighted composite (sharpness .60 / exposure .20 / contrast .12 / colour .08), 0-4; the four sub-scores are 0-1. accept = weakest-issue acceptability, 0-4. [winner] marks the suggested #1, the best frame that is not rejected (a rejected frame is listed in rank order, marked [rejected], and never wins); a score you set by hand reads `1.24 (yours; measured ...)` and replaces the measured one; [tied for top] means the top scores are within 0.05 - noise, so choose among them by eye. The score sees sharpness and tone, not expression, gesture or closed eyes. See docs/design/best-of-stack.md.\n",
    );
    Ok(text_reply(out))
}

/// Per-frame quality for named frames: acceptability score + its issue breakdown,
/// plus the ranking sub-scores and composite. Answers "is this specific frame
/// sharp/usable?" before a frame is added to a selection.
/// The most photos one `histogram_get` call measures: each is developed on the GPU.
const HISTOGRAM_MAX_FRAMES: usize = 16;

/// `histogram_get`: numbers about each photo AS DEVELOPED (its stored edit applied, or with
/// `edited` false the photo as an untouched one), measured on the same render `frame_render`
/// makes, shrunk to fit `long_edge`. JSON, in the order asked (#623). Develops each photo, so it
/// needs the GPU; a photo that cannot be developed is listed with the reason, not dropped.
fn histogram_get(cat: &Catalog, collection_id: &str, filenames: &[String], edited: bool, long_edge: u32, region: &Region) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() || filenames.len() > HISTOGRAM_MAX_FRAMES {
        return Err(format!("filenames is 1 to {HISTOGRAM_MAX_FRAMES} photos, got {}.", filenames.len()));
    }
    let missing: Vec<&str> = filenames.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
    if !missing.is_empty() {
        return Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")));
    }
    let mut photos = Vec::with_capacity(filenames.len());
    let cancel = call_cancel();
    for (i, name) in filenames.iter().enumerate() {
        if cancel.is_set() {
            return Err(CANCELLED.into());
        }
        call_progress(i, filenames.len());
        let src = frame_file(&dir, name).expect("checked above");
        let src_str = pathkey::canon(&src.to_string_lossy());
        let measured = crate::export::develop_photo_as(cat, &src_str, Some(long_edge), &cancel, &mut |_, _| true, edited)
            .map_err(|e| e.message())
            .and_then(|d| {
                let frame = storylight_library::histogram::measure_rgb8(d.image.w, d.image.h, &d.image.rgb).ok_or_else(|| "the developed picture is empty".to_string())?;
                // inside the faces or people, on the same picture, with the crop of the edit that was developed
                let area = match region {
                    Region::Frame => None,
                    Region::Detected(kind) => {
                        let edit = if edited { crate::stored_edit(cat, &src_str).ok().flatten().unwrap_or_default() } else { Default::default() };
                        Some(region_report(kind, &src, &edit, d.image.w, d.image.h, &d.image.rgb, photo_frame(cat, &src.to_string_lossy())))
                    }
                    Region::Box(b) => {
                        let (on, clipped) = box_in_view(cat, &src_str, *b, edited)?;
                        let hist = measure_box(d.image.w, d.image.h, &d.image.rgb, on).ok_or("the box holds no pixel of the developed picture: make it larger")?;
                        let in_crop = on.map(|v| (v as f64 * 1e6).round() / 1e6);
                        Some(json!({ "kind": "box", "box": b, "box_in_crop": in_crop, "clipped_by_crop": clipped, "histogram": hist }))
                    }
                };
                Ok((frame, area))
            });
        photos.push(match measured {
            Ok((h, Some(area))) => json!({ "filename": name, "edited": edited, "histogram": h, "region": area }),
            Ok((h, None)) => json!({ "filename": name, "edited": edited, "histogram": h }),
            Err(why) => json!({ "filename": name, "failed": why }),
        });
    }
    serde_json::to_string_pretty(&json!({ "measured_on": format!("the developed picture shrunk to fit {long_edge} px, 8 bits a channel; brightness is Rec. 709 luma of the encoded values"), "photos": photos }))
        .map(text_reply)
        .map_err(|e| e.to_string())
}

/// The values of the given settings on a photo as Develop shows them now (a raw's capture sharpening included).
fn shown_settings(cat: &Catalog, path: &str, settings: &serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    let params = cat.develop_get(path).ok().flatten().map(|(j, _)| j).unwrap_or_default();
    let (shown, _) = crate::commands::develop::as_shown(&params, storylight_ingest::is_raw_path(std::path::Path::new(path)));
    let mut out: serde_json::Map<String, Value> = settings.keys().filter_map(|k| shown.get(k).map(|v| (k.clone(), v.clone()))).collect();
    masks_to_interface(cat, path, &mut out);
    out
}

/// The `changed` map of develop_get with the four crop insets folded into the one `crop_box` an agent speaks (#1093); the crop's own values are
/// not repeated (the box is in `settings`).
fn crop_names_to_box(changed: serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for (k, v) in changed {
        if matches!(k.as_str(), "crop_left" | "crop_top" | "crop_right" | "crop_bottom") {
            out.insert("crop_box".into(), Value::Null);
        } else {
            out.insert(k, v);
        }
    }
    out
}

/// A photo's upright full size in pixels (#935): what every place a tool speaks is measured in. None while its size is not known.
fn photo_frame(cat: &Catalog, path: &str) -> Option<crate::units::Frame> {
    let dir = std::path::Path::new(path).parent()?.to_string_lossy().into_owned();
    let key = storylight_catalog::pathkey::canon(path);
    let (mut w, mut h) = cat.dims_under(&dir).ok()?.get(&key).copied()?;
    // A raw's size stored before #1190 is the sensor plane's, and its collection may not have been opened since: read its header now.
    // A file that cannot be read keeps the size it has.
    let file = std::path::Path::new(path);
    if storylight_ingest::is_raw_path(file) && !cat.paths_with_dims(&dir).ok()?.contains(&key) {
        if let Some(facts) = storylight_ingest::capture::read_exif(file) {
            (w, h) = facts.width.zip(facts.height).unwrap_or((w, h));
            crate::library_cmds::store_exif(cat, vec![(key, facts)]);
        }
    }
    Some(crate::units::Frame { w: w as f64, h: h as f64 })
}

/// A spot as an agent gives it (#1093): long-edge proportions, the photo's LONG side is 1.0 and the short side its fraction (x across, y down, from
/// the top-left of the upright, uncropped photo). Returned as fractions of the photo's width and height, which the colour readers take inside.
/// Refused, with the bounds and the frame named, when it is off the photo.
fn agent_spot(cat: &Catalog, path: &str, x: f64, y: f64) -> Result<(f64, f64), String> {
    let f = photo_frame(cat, path).ok_or_else(|| format!("The size of {path} is not known yet, so a place on it cannot be read (open the collection once)."))?;
    let (mx, my) = (f.w / f.long(), f.h / f.long());
    if !(x.is_finite() && y.is_finite()) || x < 0.0 || y < 0.0 || x > mx + 1e-9 || y > my + 1e-9 {
        return Err(format!(
            "x and y are long-edge proportions (the photo's long side is 1.0; upright, uncropped, from the top-left). Got ({x}, {y}); on this photo x is 0 to {mx:.6} and y 0 to {my:.6}. The {}. units_convert turns pixels into them.",
            f.note()
        ));
    }
    Ok(((x / mx).clamp(0.0, 1.0), (y / my).clamp(0.0, 1.0)))
}

/// The crop and quarter turns between the uncropped photo an agent names places on and the view Develop shows (what the colour readers take). Refused
/// when the edit straightens or flips, which this does not map.
fn develop_view(cat: &Catalog, path: &str) -> Result<crate::units::CropView, String> {
    let Some(e) = crate::stored_edit(cat, path).ok().flatten() else {
        return Ok(crate::units::CropView { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0, quarters: 0 });
    };
    if e.straighten != 0.0 || e.flip_h || e.flip_v {
        return Err("This photo's edit straightens or flips it, and a place cannot be mapped through that yet.".into());
    }
    Ok(crate::units::CropView { left: e.crop_left.into(), top: e.crop_top.into(), right: e.crop_right.into(), bottom: e.crop_bottom.into(), quarters: e.rotate_quarters.into() })
}

/// A place on the uncropped photo (fractions of its width and height) as fractions of the view Develop shows. `what` names the place in the refusal.
fn to_view(cat: &Catalog, path: &str, fx: f64, fy: f64, what: &str) -> Result<(f64, f64), String> {
    use crate::units::{point_from_pixels, Space};
    let f = photo_frame(cat, path).ok_or_else(|| format!("The size of {path} is not known yet."))?;
    let [vx, vy] = point_from_pixels(Space::Cropped(develop_view(cat, path)?), f, [fx * f.w, fy * f.h])?;
    if !(-1e-6..=1.0 + 1e-6).contains(&vx) || !(-1e-6..=1.0 + 1e-6).contains(&vy) {
        return Err(format!("{what} is outside the crop of {path}, so there is nothing there to read."));
    }
    Ok((vx.clamp(0.0, 1.0), vy.clamp(0.0, 1.0)))
}

/// An agent's spot (long-edge, uncropped) as fractions of the view Develop shows; refused when the crop leaves it out.
fn view_spot(cat: &Catalog, path: &str, x: f64, y: f64) -> Result<(f64, f64), String> {
    let (fx, fy) = agent_spot(cat, path, x, y)?;
    to_view(cat, path, fx, fy, &format!("({x}, {y})"))
}

/// Back again, for a reply: a fraction of the view as long-edge proportions of the uncropped photo.
fn view_to_long(cat: &Catalog, path: &str, x: f64, y: f64) -> Option<[f64; 2]> {
    use crate::units::{point_from_pixels, point_to_pixels, Space};
    let f = photo_frame(cat, path)?;
    let px = point_to_pixels(Space::Cropped(develop_view(cat, path).ok()?), f, [x, y]).ok()?;
    point_from_pixels(Space::LongEdge, f, px).ok()
}

/// Which picture the proportions are of, for a reply (#935): always the whole UNCROPPED, upright photo, whatever crop the user or an agent has set;
/// when a crop is set the reply says so and where it is, so nobody reads the numbers as of the cropped view (units_convert's `cropped` system maps them).
fn frame_note(cat: &Catalog, path: &str) -> String {
    let crop = crate::stored_edit(cat, path).ok().flatten().filter(|e| e.crop_left != 0.0 || e.crop_top != 0.0 || e.crop_right != 0.0 || e.crop_bottom != 0.0);
    match crop {
        Some(e) => format!(
            "uncropped photo; a crop is set (it keeps x {:.6} to {:.6}, y {:.6} to {:.6} of it), and these numbers stay of the whole uncropped photo, not of the crop",
            e.crop_left,
            1.0 - e.crop_right,
            e.crop_top,
            1.0 - e.crop_bottom
        ),
        None => "uncropped photo (no crop is set)".to_string(),
    }
}

/// Where a place is, in both units, for a reply, given as FRACTIONS of the photo's width and height (what the readers take inside): "(0.500000, 0.333333)
/// = (3000.00, 1333.33) px of the 6000 x 4000 frame", the first pair in the agents' long-edge unit (the long side is 1.0). 6 decimals (pixel-exact work
/// needs 6 or more); the pixels only when the photo's size is known.
fn place_text(cat: &Catalog, path: &str, x: f64, y: f64) -> String {
    match photo_frame(cat, path) {
        Some(f) => format!("({:.6}, {:.6}) = ({:.2}, {:.2}) px of the {} x {} {}; {}", x * f.w / f.long(), y * f.h / f.long(), x * f.w, y * f.h, f.w, f.h, frame_note(cat, path), f.note()),
        None => format!("({x:.6}, {y:.6})"),
    }
}

/// Where each shape of a photo's masks landed, in both units (#935): a radial's centre and radii, a linear's ends, a polygon's corners, each as
/// long-edge proportions (6 decimals) and as pixels of the full-size photo. Empty when the photo has no shape or its size is not known. A slip
/// (an ellipse where a circle was meant, a place off by a factor of the other edge) shows in the pixels.
fn shape_echo(cat: &Catalog, path: &str) -> String {
    let Some(frame) = photo_frame(cat, path) else { return String::new() };
    let Some(Value::Array(mut masks)) = cat.develop_get(path).ok().flatten().and_then(|(j, _)| serde_json::from_str::<Value>(&j).ok()).and_then(|v| v.get("masks").cloned()) else {
        return String::new();
    };
    crate::units::masks_from_stored(&mut masks, frame); // now in full-size pixels
    let both = |px: f64, _side: f64| format!("{:.6} ({:.2} px)", px / frame.long(), px);
    let mut lines = Vec::new();
    for m in &masks {
        let name = m.get("name").and_then(Value::as_str).or_else(|| m.get("id").and_then(Value::as_str)).unwrap_or("mask");
        for c in m.get("components").and_then(Value::as_array).into_iter().flatten() {
            let n = |k: &str| c.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            match c.get("kind").and_then(Value::as_str) {
                Some("radial") => lines.push(format!(
                    "  {name}: radial centre ({}, {}), rx {}, ry {}",
                    both(n("cx"), frame.w),
                    both(n("cy"), frame.h),
                    both(n("rx"), frame.w),
                    both(n("ry"), frame.h)
                )),
                Some("linear") => lines.push(format!("  {name}: linear from ({}, {}) to ({}, {})", both(n("x0"), frame.w), both(n("y0"), frame.h), both(n("x1"), frame.w), both(n("y1"), frame.h))),
                Some("polygon") => {
                    let pts: Vec<String> = c
                        .get("points")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|p| Some(format!("({}, {})", both(p.get(0)?.as_f64()?, frame.w), both(p.get(1)?.as_f64()?, frame.h))))
                        .collect();
                    lines.push(format!("  {name}: polygon, {} corners: {}", pts.len(), pts.join(" ")));
                }
                _ => {}
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("\nWhere the shapes landed, as long-edge proportions (the long side is 1.0) and pixels of the {} x {} {}; {}:\n{}", frame.w, frame.h, frame_note(cat, path), frame.note(), lines.join("\n"))
}

/// The `masks` of a settings map, stored form -> the agent's long-edge proportions (#935).
fn masks_to_interface(cat: &Catalog, path: &str, settings: &mut serde_json::Map<String, Value>) {
    if let (Some(Value::Array(masks)), Some(frame)) = (settings.get_mut("masks"), photo_frame(cat, path)) {
        crate::units::masks_stored_to_agent(masks, frame);
    }
    if let (Some(Value::Array(spots)), Some(frame)) = (settings.get_mut("removals"), photo_frame(cat, path)) {
        crate::units::spots_stored_to_agent(spots, frame);
    }
    // the crop: the stored insets (0..1 of each side of the turned frame) are an internal form; an agent gets ONE box in the long-edge unit (#1093)
    if ["crop_left", "crop_top", "crop_right", "crop_bottom"].iter().any(|k| settings.contains_key(*k)) {
        let get = |k: &str| settings.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let view = crate::units::CropView {
            left: get("crop_left"),
            top: get("crop_top"),
            right: get("crop_right"),
            bottom: get("crop_bottom"),
            quarters: crate::stored_edit(cat, path).ok().flatten().map(|e| e.rotate_quarters).unwrap_or(0),
        };
        for k in ["crop_left", "crop_top", "crop_right", "crop_bottom"] {
            settings.remove(k);
        }
        if let Some(frame) = photo_frame(cat, path) {
            let a = crate::units::point_to_pixels(crate::units::Space::Cropped(view), frame, [0.0, 0.0]);
            let b = crate::units::point_to_pixels(crate::units::Space::Cropped(view), frame, [1.0, 1.0]);
            if let (Ok(a), Ok(b)) = (a, b) {
                let (lo, hi) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
                let l = |v: f64| (v / frame.long() * 1e9).round() / 1e9;
                settings.insert("crop_box".into(), json!([l(lo[0]), l(lo[1]), l(hi[0]), l(hi[1])]));
            }
        }
    }
}

/// The `masks` of a request, the agent's long-edge proportions -> the stored form, for the photo at `path`. Refused by name when the photo's
/// size is not known (a mask in pixels cannot be placed without it).
fn masks_from_interface(cat: &Catalog, path: &str, settings: &mut serde_json::Map<String, Value>) -> Result<(), String> {
    // #935: crop_box [x1, y1, x2, y2] (long-edge proportions of the full-size photo, upright, top-left) is the crop in the same unit as everything
    // else; the edit stores insets (0..1 of the turned frame), so it is converted here for this photo, through the photo's pixels (which is
    // where a crop is whole pixels)
    let exact = settings.remove("crop_exact").and_then(|v| v.as_bool()).unwrap_or(false);
    if let Some(k) = ["crop_left", "crop_top", "crop_right", "crop_bottom"].iter().find(|k| settings.contains_key(**k)) {
        return Err(format!("{k} is not an agent setting any more: a crop is ONE box, crop_box [x1, y1, x2, y2] in long-edge proportions (the photo's long side is 1.0), the same unit as every place; develop_get shows it. The whole photo is [0, 0, 1, {{short side}}] (see the frame in any reply)."));
    }
    if let Some(b) = settings.remove("crop_box") {
        let v: Vec<f64> = b.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if v.len() != 4 || !(v[0] < v[2] && v[1] < v[3]) {
            return Err("crop_box is [x1, y1, x2, y2] in long-edge proportions of the full-size photo (the long side is 1.0; x across, y down) with x1 < x2 and y1 < y2.".into());
        }
        let frame = photo_frame(cat, path).ok_or_else(|| format!("Not applied: the size of {path} is not known yet, so crop_box cannot be placed on it."))?;
        let (mx, my) = (frame.w / frame.long(), frame.h / frame.long());
        if let Some(bad) = v.iter().enumerate().find(|(i, n)| !(0.0..=if i % 2 == 0 { mx } else { my } + 1e-9).contains(*n)) {
            return Err(format!("crop_box is long-edge proportions: {} is outside them; x is 0 to {mx:.6} and y 0 to {my:.6}. The {}.", bad.1, frame.note()));
        }
        // the turn this request sets, else the photo's own
        let quarters = match settings.get("rotate_quarters").and_then(Value::as_i64) {
            Some(q) => q,
            None => crate::stored_edit(cat, path).ok().flatten().map(|e| e.rotate_quarters.into()).unwrap_or(0),
        };
        let mut ins = crate::units::crop_box_to_insets(frame, [v[0] * frame.long(), v[1] * frame.long(), v[2] * frame.long(), v[3] * frame.long()], exact)?;
        // [left, top, right, bottom] of the upright photo to those of the turned frame: each clockwise quarter moves every side one on (#1191)
        ins.rotate_right(quarters.rem_euclid(4) as usize);
        for (k, val) in [("crop_left", ins[0]), ("crop_top", ins[1]), ("crop_right", ins[2]), ("crop_bottom", ins[3])] {
            settings.insert(k.into(), json!(val));
        }
    }
    if let Some(Value::Array(spots)) = settings.get_mut("removals") {
        let frame = photo_frame(cat, path).ok_or_else(|| format!("Not applied: the size of {path} is not known yet, so places cannot be set on it."))?;
        crate::units::spots_agent_to_stored(spots, frame)?;
    }
    if let Some(Value::Array(masks)) = settings.get_mut("masks") {
        let has_places = masks.iter().any(|m| m["components"].as_array().is_some_and(|c| c.iter().any(|c| matches!(c["kind"].as_str(), Some("radial" | "linear" | "polygon")))));
        if has_places {
            let frame = photo_frame(cat, path).ok_or_else(|| format!("Not applied: the size of {path} is not known yet, so places cannot be set on it."))?;
            crate::units::masks_agent_to_stored(masks, frame)?;
        }
    }
    Ok(())
}

/// A setting's value for a reply: a number with at most three decimals ("0.3", "5"), anything else as it is.
fn shown_value(v: &Value) -> String {
    match v.as_f64() {
        Some(n) => {
            let t = format!("{n:.3}");
            t.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        None => v.to_string(),
    }
}

/// "b.jpg: exposure 0 -> 0.3, temp 0 -> 5": every setting whose value changed, before and after; None when none did.
fn before_after(name: &str, before: &serde_json::Map<String, Value>, after: &serde_json::Map<String, Value>) -> Option<String> {
    let parts: Vec<String> = after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .map(|(k, v)| format!("{k} {} -> {}", before.get(k).map(shown_value).unwrap_or_else(|| "unset".into()), shown_value(v)))
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(format!("{name}: {}", parts.join(", ")))
    }
}

/// A face or person box (fractions of the upright frame) on the developed picture (fractions of the crop): the crop
/// takes its insets off each edge; what the crop cuts off a box is clipped away, and a box the crop removes is None.
fn box_on_picture(b: [f32; 4], crop: [f32; 4]) -> Option<[f32; 4]> {
    let [l, t, r, bt] = crop;
    let (w, h) = (1.0 - l - r, 1.0 - t - bt);
    if w <= 1e-4 || h <= 1e-4 {
        return None;
    }
    let out = [((b[0] - l) / w).max(0.0), ((b[1] - t) / h).max(0.0), ((b[2] - l) / w).min(1.0), ((b[3] - t) / h).min(1.0)];
    (out[2] - out[0] > 1e-4 && out[3] - out[1] > 1e-4).then_some(out)
}

/// An agent's box `[x1, y1, x2, y2]` (long-edge proportions of the uncropped photo) as fractions of the picture that is measured (#1095).
/// The box is mapped through the crop and quarter turns, as a spot is (#1125); what the crop cuts off it is left out (the flag says so), and a box
/// wholly outside the crop, off the photo, or on a straightened or flipped photo is refused. `edited` false measures the photo untouched, so nothing is mapped.
fn box_in_view(cat: &Catalog, path: &str, b: [f64; 4], edited: bool) -> Result<([f32; 4], bool), String> {
    use crate::units::{point_from_pixels, Space};
    let (a, z) = (agent_spot(cat, path, b[0], b[1])?, agent_spot(cat, path, b[2], b[3])?);
    if !edited {
        return Ok(([a.0 as f32, a.1 as f32, z.0 as f32, z.1 as f32], false));
    }
    let f = photo_frame(cat, path).ok_or_else(|| format!("The size of {path} is not known yet."))?;
    let view = develop_view(cat, path)?;
    let at = |p: (f64, f64)| point_from_pixels(Space::Cropped(view), f, [p.0 * f.w, p.1 * f.h]);
    let (p, q) = (at(a)?, at(z)?);
    // a quarter turn swaps which corner is the top left
    let whole = [p[0].min(q[0]), p[1].min(q[1]), p[0].max(q[0]), p[1].max(q[1])];
    let kept = whole.map(|v| v.clamp(0.0, 1.0));
    if kept[2] - kept[0] <= 1e-6 || kept[3] - kept[1] <= 1e-6 {
        return Err(format!("The box is outside the crop of {path}, so there is nothing there to read."));
    }
    let clipped = whole.iter().zip(&kept).any(|(w, k)| (w - k).abs() > 1e-6);
    Ok((kept.map(|v| v as f32), clipped))
}

/// The numbers of the pixels inside `b` (fractions of the picture); None for a box with no pixels.
fn measure_box(w: u32, h: u32, rgb: &[u8], b: [f32; 4]) -> Option<storylight_library::histogram::PictureHistogram> {
    storylight_library::histogram::measure_rgb8_box(w, h, rgb, b)
}

/// What `histogram_get`'s `region` asks to measure besides the whole picture.
enum Region {
    Frame,
    /// The stored boxes of a kind: "face" or "person".
    Detected(&'static str),
    /// A box the agent names: `[x1, y1, x2, y2]`, long-edge proportions of the uncropped photo (#1095).
    Box([f64; 4]),
}

impl Region {
    fn parse(v: Option<&Value>) -> Result<Region, String> {
        const BOX: &str = "a box is {\"box\": [x1, y1, x2, y2]} in long-edge proportions of the full-size photo, with x1 < x2 and y1 < y2";
        match v {
            None | Some(Value::Null) => Ok(Region::Frame),
            Some(Value::String(s)) => match s.as_str() {
                "frame" => Ok(Region::Frame),
                "face" => Ok(Region::Detected("face")),
                "person" => Ok(Region::Detected("person")),
                other => Err(format!("region is \"frame\" (default), \"face\", \"person\" or a box, not \"{other}\"; {BOX}.")),
            },
            Some(o) => {
                let n: Vec<f64> = o.get("box").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                let four = o.get("box").and_then(Value::as_array).is_some_and(|a| a.len() == 4);
                if !four || n.len() != 4 || !(n[0] < n[2] && n[1] < n[3]) {
                    return Err(format!("region: {BOX}."));
                }
                Ok(Region::Box([n[0], n[1], n[2], n[3]]))
            }
        }
    }
}

/// The most boxes of a kind `histogram_get` measures in one photo (the largest faces; people in the order found).
const REGION_MAX_BOXES: usize = 4;

/// The places of one detected box in a `histogram_get` region reply (#935). `whole` is the box on the full-size photo, `on` the same box on the
/// developed (cropped) picture, the one that was measured.
/// - `box`: long-edge proportions of the full-size photo (the long side is 1.0), 6 decimals; null when the photo's size is not known: the unit every tool takes, so an agent that copies it into another tool
///   (a crop_box, a mask's place) gets the right place by default.
/// - `box_pixels`: the same in pixels of the full-size photo.
/// - `box_in_crop`: proportions of the DEVELOPED (cropped) picture, for reading the histogram's place only; it is never passed back to a tool.
fn box_fields(whole: [f32; 4], on: [f32; 4], frame: Option<crate::units::Frame>) -> Value {
    // `whole` is fractions of the photo's width and height (what the detectors store); the agent's unit is long-edge, so it needs the frame
    let px = frame.map(|f| {
        let (a, z) = (crate::units::fractions_to_spot(f, whole[0] as f64, whole[1] as f64), crate::units::fractions_to_spot(f, whole[2] as f64, whole[3] as f64));
        [a[0], a[1], z[0], z[1]].map(|v| (v * 1e3).round() / 1e3)
    });
    let photo = px.map(|p| p.map(|v| (v / frame.map(|f| f.long()).unwrap_or(1.0) * 1e6).round() / 1e6));
    json!({ "box": photo, "box_pixels": px, "box_in_crop": on.map(|v| (v as f64 * 1e6).round() / 1e6) })
}

/// What `histogram_get`'s `region` says about one developed photo: the numbers inside each face or person box,
/// or why there are none (no detections, or an edit whose rotation or flip the boxes are not mapped through).
fn region_report(kind: &str, src: &std::path::Path, edit: &crate::DevelopEdit, w: u32, h: u32, rgb: &[u8], frame: Option<crate::units::Frame>) -> Value {
    let boxes = match kind {
        "face" => storylight_library::stored_face_boxes(src),
        _ => storylight_library::stored_person_boxes(src),
    };
    let Some(boxes) = boxes.filter(|b| !b.is_empty()) else {
        return json!({ "kind": kind, "found": 0, "note": format!("no {kind} was found in this frame (or its analysis has not run: frame_analysis_get shows what is stored)") });
    };
    if edit.rotate_quarters.rem_euclid(4) != 0 || edit.flip_h || edit.flip_v || edit.straighten != 0.0 {
        return json!({ "kind": kind, "found": boxes.len(), "note": "this photo's edit rotates, flips or straightens it, and the boxes are not mapped through that yet: measure the whole picture, or clear that part of the edit" });
    }
    let crop = [edit.crop_left, edit.crop_top, edit.crop_right, edit.crop_bottom];
    let measured: Vec<Value> = boxes
        .iter()
        .take(REGION_MAX_BOXES)
        .filter_map(|b| box_on_picture(*b, crop).map(|on| (*b, on)))
        .filter_map(|(whole, b)| {
            measure_box(w, h, rgb, b).map(|hist| {
                let mut fields = box_fields(whole, b, frame);
                fields["histogram"] = json!(hist);
                fields
            })
        })
        .collect();
    if measured.is_empty() {
        return json!({ "kind": kind, "found": boxes.len(), "note": format!("every {kind} box lies outside the crop") });
    }
    json!({ "kind": kind, "found": boxes.len(), "boxes": measured })
}

/// The photos a call names, one way everywhere (#935): `filename` (one photo) or `filenames` (several), not both; empty when neither is given.
fn photo_names(args: Option<&Value>) -> Result<Vec<String>, String> {
    let list = args.and_then(|a| a.get("filenames")).and_then(Value::as_array).map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    let one = args.and_then(|a| a.get("filename")).and_then(Value::as_str).filter(|s| !s.is_empty());
    match (one, list) {
        (Some(_), Some(_)) => Err("Pass filename (one photo) or filenames (several), not both.".into()),
        (Some(n), None) => Ok(vec![n.to_string()]),
        (None, list) => Ok(list.unwrap_or_default()),
    }
}

/// The hue-by-saturation histogram of the pixels a mask selects, as text: the non-empty hue rows, then four saturation columns.
fn hue_histogram_text(what: &str, bins: &[[u32; 4]; 12], used: u32, selected: u32) -> String {
    let names = ["red", "orange", "yellow", "yellow-green", "green", "spring green", "cyan", "azure", "blue", "violet", "magenta", "rose"];
    let mut out = format!(
        "Colours in {what}, as a hue range mask reads them (the photo's own White Balance and Exposure on; {used} of the {selected} pixels the mask selects counted, blown and black ones left out). Rows are hue bins of 30 degrees centred on 0, 30, 60 ...; columns are saturation 0-25%, 25-50%, 50-75%, 75-100%.\n"
    );
    for (i, row) in bins.iter().enumerate() {
        if row.iter().sum::<u32>() > 0 {
            out.push_str(&format!("{:>3} deg {:<13} {:>7} {:>7} {:>7} {:>7}\n", i * 30, names[i], row[0], row[1], row[2], row[3]));
        }
    }
    out
}

/// `develop_get`: each named photo's stored Develop edit as Develop shows it, JSON, in the
/// order asked. A name that is not in the collection refuses the whole call.
fn develop_get(cat: &Catalog, collection_id: &str, filenames: &[String]) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more photo filenames in the collection).".into());
    }
    let missing: Vec<&str> = filenames.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
    if !missing.is_empty() {
        return Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")));
    }
    let photos: Vec<Value> = filenames
        .iter()
        .filter_map(|name| frame_file(&dir, name).map(|p| (name, p)))
        .map(|(name, p)| {
            let path = p.to_string_lossy().into_owned();
            let params = cat.develop_get(&path).ok().flatten().map(|(j, _)| j).unwrap_or_default();
            let (mut settings, changed) = crate::commands::develop::as_shown(&params, storylight_ingest::is_raw_path(&p));
            let mut changed = crop_names_to_box(changed);
            // The lens correction as the photo shows it (#688): its own choice, else the setting; and the profile its lens has.
            let own = settings.get("lens_correction").and_then(Value::as_bool);
            settings.insert("lens_correction".into(), json!(crate::lens::wanted(cat, own)));
            masks_to_interface(cat, &path, &mut settings);
            if changed.contains_key("crop_box") {
                changed.insert("crop_box".into(), settings.get("crop_box").cloned().unwrap_or(Value::Null));
            }
            // What Auto proposed (#71): shown with whether a slider has been moved since ("edited").
            let auto_edited = serde_json::from_str::<crate::DevelopEdit>(&params).ok().filter(|e| e.auto.is_some()).map(|e| crate::commands::auto::is_edited(&e));
            let mut photo = json!({ "filename": name, "edited": !changed.is_empty(), "settings": settings, "changed": changed });
            if let Some(edited) = auto_edited {
                photo["auto_edited"] = json!(edited);
            }
            if storylight_ingest::is_raw_path(&p) {
                photo["lens_correction_is"] = json!(if own.is_some() { "the photo's own choice" } else { "the default (Settings: Apply lens corrections to new photos)" });
                let lens = crate::lens::explain(cat, &path);
                photo["lens_profile"] = json!(lens.as_ref().ok().map(|(_, n)| n));
                photo["lens_profile_reason"] = json!(lens.as_ref().err().map(crate::lens::Why::text));
            }
            photo
        })
        .collect();
    serde_json::to_string_pretty(&json!({ "photos": photos })).map(text_reply).map_err(|e| e.to_string())
}

fn frame_metrics_get(cat: &Catalog, collection_id: &str, filenames: &[String]) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more frame filenames in the collection).".into());
    }
    let flags = cat.flags_under(&dir).unwrap_or_default();
    let hand_scores = cat.scores_under(&dir).unwrap_or_default();
    let mut out = String::new();
    let mut accepts: Vec<f32> = Vec::new();
    let cancel = call_cancel();
    for (i, name) in filenames.iter().enumerate() {
        // A client that cancels stops it between frames (#667); what it measured is stored.
        if cancel.is_set() {
            return Err(CANCELLED.into());
        }
        call_progress(i, filenames.len());
        let Some(path) = frame_file(&dir, name) else {
            out.push_str(&format!("{name}: not found in this collection.\n\n"));
            continue;
        };
        let path_str = path.to_string_lossy().into_owned();
        let (sharp, exp, con, col, rank) = storylight_library::rank_breakdown(&path_str);
        let issues = storylight_library::frame_issues(&path_str);
        let measured_accept = issues.iter().map(|i| i.score).fold(4.0_f32, f32::min);
        // A score the user set by hand replaces both (#710).
        let hand = hand_scores.get(&pathkey::canon(&path_str)).map(|h| f32::from(*h) / 100.0);
        let (accept, rank_shown) = hand.map_or((measured_accept, rank), |h| (h, h));
        accepts.push(accept);
        let flag = flag_in(&flags, &path_str);
        out.push_str(&format!("{name}\n"));
        out.push_str(&format!(
            "  acceptability {:.1} ({})   rank {:.2} ({})   flag: {}\n",
            accept,
            Score::new(accept).letter(),
            rank_shown,
            Score::new(rank_shown).letter(),
            flag_word(flag)
        ));
        if hand.is_some() {
            out.push_str(&format!("  score {:.2} (yours; measured acceptability {measured_accept:.1}, rank {rank:.2})\n", rank_shown));
        }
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
    // The spread first, so a caller choosing a frame_render min_score sees the
    // distribution before the per-frame detail.
    let mut head = format!("Frame metrics - {}\n\n", pathkey::display(&dir));
    if accepts.len() > 1 {
        head.push_str(&grade_histogram("Acceptability", &accepts));
        head.push('\n');
    }
    out.insert_str(0, &head);
    Ok(text_reply(out))
}

/// Everything measured or derived about named frames, grouped as the Analysis
/// view shows it (storylight_library::presenter): name | value (unit) | grade
/// per row. The same report the app draws, as text.
fn frame_analysis_get(cat: &Catalog, collection_id: &str, filenames: &[String]) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() {
        return Err("filenames is required (one or more frame filenames in the collection).".into());
    }
    let mut out = String::new();
    let cancel = call_cancel();
    for (i, name) in filenames.iter().enumerate() {
        // A client that cancels stops it between frames (#667); what it measured is stored.
        if cancel.is_set() {
            return Err(CANCELLED.into());
        }
        call_progress(i, filenames.len());
        let Some(path) = frame_file(&dir, name) else {
            out.push_str(&format!("{name}: not found in this collection.\n\n"));
            continue;
        };
        let path_str = path.to_string_lossy().into_owned();
        let stored = crate::library_cmds::stored_facts(cat, &path_str);
        let report = storylight_library::presenter::photo_report(&path_str, stored);
        out.push_str(&format!("{name}\n{}\n", report.to_text()));
        // #935: the boxes and landmarks as long-edge proportions of the full-size photo (6 decimals), the unit every tool takes, with the same place in pixels
        if let (Some(o), Some(f)) = (&report.overlay, photo_frame(cat, &path_str)) {
            let px = |x: f32, y: f32| {
                let p = crate::units::fractions_to_spot(f, x as f64, y as f64);
                let l = crate::units::pixels_to_long(f, p[0], p[1]);
                format!("({:.6}, {:.6}) [{:.1}, {:.1} px]", l[0], l[1], p[0], p[1])
            };
            let mut lines = Vec::new();
            for b in o.persons.iter().chain(o.faces.iter()) {
                let mut l = format!("  {}: top-left {}, bottom-right {}", b.label, px(b.x1, b.y1), px(b.x2, b.y2));
                if !b.landmarks.is_empty() {
                    l.push_str(&format!("; landmarks (eyes, nose, mouth corners) {}", b.landmarks.iter().map(|p| px(p[0], p[1])).collect::<Vec<_>>().join(" ")));
                }
                lines.push(l);
            }
            for b in &o.objects {
                lines.push(format!("  {}: top-left {}, bottom-right {}", b.label, px(b.x1, b.y1), px(b.x2, b.y2)));
            }
            if !lines.is_empty() {
                out.push_str(&format!("Places as long-edge proportions of the full-size photo (the long side is 1.0, from the top-left; the unit crop_get, develop_set and units_convert take), with pixels in brackets; the frame is {} x {} px, {}:\n{}\n\n", f.w, f.h, f.note(), lines.join("\n")));
            }
        }
    }
    out.push_str(
        "Grades are 0 (worst) to 4 (best); '-' means nothing grades that value or it could not be measured. Pixel measures are on the camera's embedded preview, not the raw. Blown area counts toward frame_metrics_get' acceptability (as the issue 'blown') and the rank's exposure once a frame has been measured for it.\n",
    );
    Ok(text_reply(out))
}

/// A tool's `flag` word as the stored flag: pick 1, keep 2, reject -1, undecided 0; "any" or anything
/// else is `None` (no filter).
/// The `flag` argument of a listing: unset or "any" is no filter; pick, keep, reject or undecided filter; anything else is refused, not read
/// as "any" (which returned every frame to a caller who mistyped a filter, MCP-27).
fn flag_filter_arg(flag: Option<&str>) -> Result<Option<i8>, String> {
    match flag.map(str::trim) {
        None | Some("") => Ok(None),
        Some(f) if f.eq_ignore_ascii_case("any") => Ok(None),
        Some(f) => parse_flag_filter(f).map(Some).ok_or_else(|| format!("flag is pick, keep, reject, undecided or any, not '{f}'.")),
    }
}

/// What the shapes of a collection's photos come from (#1101): the stored sizes and the edits' crops. Catalog only, no decode.
struct Shapes {
    dims: std::collections::BTreeMap<String, (u32, u32)>,
    crops: std::collections::BTreeMap<String, [f32; 5]>,
}

impl Shapes {
    fn under(cat: &Catalog, dir: &str) -> Shapes {
        Shapes { dims: cat.dims_under(dir).unwrap_or_default(), crops: cat.crops_under(dir).unwrap_or_default() }
    }

    fn of(&self, key: &str) -> Option<storylight_library::filter::Orientation> {
        storylight_library::filter::orientation(self.dims.get(key).copied(), self.crops.get(key).copied())
    }
}

/// The filenames of a collection's frames that pass `filter`, in collection order: the one rule (storylight_library::filter) over the stored flags and shortlist.
fn filtered_names(cat: &Catalog, dir: &str, filter: &storylight_library::filter::Filter) -> Result<Vec<String>, String> {
    let flags = cat.flags_under(dir).unwrap_or_default();
    let shortlist = cat.shortlist_under(dir).unwrap_or_default();
    let shapes = Shapes::under(cat, dir);
    Ok(collection_media(cat, dir)?
        .iter()
        .filter(|p| {
            let ps = p.to_string_lossy();
            let key = pathkey::canon(ps.as_ref());
            filter.matches(flag_in(&flags, &ps), shortlist.contains(&key), shapes.of(&key))
        })
        .filter_map(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
        .collect())
}

/// The frames a tool call asks for: `filter` (the Filter card's value, the page's string or {flags, shortlisted}) and/or the older one-flag `flag`; both
/// together is refused. `None` is every frame.
fn filter_arg(args: Option<&Value>, flag: Option<&str>) -> Result<Option<storylight_library::filter::Filter>, String> {
    use storylight_library::filter::Filter;
    let given = args.and_then(|a| a.get("filter")).filter(|v| !v.is_null());
    match (given, flag_filter_arg(flag)?) {
        (Some(_), Some(_)) => Err("Pass filter or flag, not both.".into()),
        (Some(v), None) => Filter::from_value(v).map(Some),
        (None, Some(w)) => Ok(Some(Filter { picks: w == 1, kept: w == 2, unflagged: w == 0, rejects: w == -1, shortlisted: false, orientation: None })),
        (None, None) => Ok(None),
    }
}

fn parse_flag_filter(s: &str) -> Option<i8> {
    match s.trim().to_ascii_lowercase().as_str() {
        "pick" | "picked" | "p" => Some(1),
        "keep" | "kept" | "k" => Some(2),
        "reject" | "rejected" | "x" => Some(-1),
        "undecided" | "unflagged" | "none" | "clear" | "u" => Some(0),
        _ => None,
    }
}

/// Enumerate a collection's frames with flag + camera-fact tags, optionally
/// filtered by flag. Catalog-only (no decode), so it stays fast on a big shoot;
/// per-frame quality is `frame_metrics_get` / `stack_rank_get`.
fn frame_list(
    cat: &Catalog,
    collection_id: &str,
    filter: Option<storylight_library::filter::Filter>,
    sort_time: bool,
    limit: usize,
    offset: usize,
    counts_only: bool,
) -> Result<Value, String> {
    let dir = collection_dir(cat, collection_id)?;
    let files = collection_media(cat, &dir)?;
    if files.is_empty() {
        return Ok(text_reply(format!("{} holds no media files.", pathkey::display(&dir))));
    }
    let flags = cat.flags_under(&dir).unwrap_or_default();
    // Tags come from the stored EXIF + develop-state analysis, same as
    // capture_time_list / photo_search (post-#120 refactor), derived for the rows shown only (#272).
    let edits = cat.tag_edits_under(&dir).unwrap_or_default();
    let facts = analysis_facts_under(cat, &dir);

    // The capture time the catalog stored (EXIF, else the grouping scan's guess): no file is read.
    let captured: std::collections::HashMap<String, i64> = cat
        .images_of(&dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| i.captured_at.map(|t| (i.path, t)))
        .collect();

    let captions = cat.captions_under(&dir).unwrap_or_default();
    let shortlist = cat.shortlist_under(&dir).unwrap_or_default();
    let mut rows: Vec<(String, i8, String, Option<i64>, String)> = Vec::new(); // name, flag, canonical key, captured, caption
    // the Filter card's counts over the whole collection (not what the filter shows): the one rule, storylight_library::filter (#1091)
    let mut card = Vec::with_capacity(files.len());
    let shapes = Shapes::under(cat, &dir);
    // #1113: a bracket is one photo, with one flag (the strongest of its members'), counted once
    let units = crate::library_cmds::units_of(cat, &dir).unwrap_or_default();
    let mut unit_flags: std::collections::HashMap<&str, Vec<i8>> = std::collections::HashMap::new();
    for (path, unit) in &units {
        unit_flags.entry(unit.as_str()).or_default().push(flag_in(&flags, path));
    }
    // ...and it is on the shortlist for the card when any member is, as the page counts it
    let listed: std::collections::HashSet<&str> = units.iter().filter(|(path, _)| shortlist.contains(*path)).map(|(_, unit)| unit.as_str()).collect();
    let mut counted = std::collections::HashSet::new();
    for p in &files {
        let ps = p.to_string_lossy();
        let key = pathkey::canon(ps.as_ref());
        let unit = units.get(&key);
        let flag = match unit {
            Some(u) => crate::commands::flag::unit_flag(&unit_flags[u.as_str()]),
            None => flag_in(&flags, &ps),
        };
        let on_list = shortlist.contains(&key);
        let shape = shapes.of(&key);
        if counted.insert(unit.unwrap_or(&key).clone()) {
            card.push((flag, on_list || unit.is_some_and(|u| listed.contains(u.as_str())), shape));
        }
        if let Some(f) = &filter {
            if !f.matches(flag, on_list, shape) {
                continue;
            }
        }
        let name = p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let at = captured.get(&key).copied();
        let caption = captions.get(&key).cloned().unwrap_or_default();
        rows.push((name, flag, key, at, caption));
    }
    if sort_time {
        // Shoot order: the camera's counter wraps (_T1A9999 then _T1A0001), so the name is not it.
        // A frame with no stored time goes last, by name.
        rows.sort_by(|a, b| (a.3.is_none(), a.3, &a.0).cmp(&(b.3.is_none(), b.3, &b.0)));
    }

    let c = storylight_library::filter::counts(card);
    let counts_line = format!("Filter card counts (the whole collection, an exposure bracket counted once): {} picks, {} kept, {} undecided, {} rejects, {} shortlisted, {} portrait, {} landscape, {} other shape{}.\n", c.picks, c.kept, c.unflagged, c.rejects, c.shortlisted, c.portrait, c.landscape, c.other, if c.unmeasured > 0 { format!(", {} not measured yet", c.unmeasured) } else { String::new() });
    let scope_owned = match &filter {
        Some(f) => format!(" matching filter '{}'", f.text()),
        None => String::new(),
    };
    let scope = scope_owned.as_str();
    let total = rows.len();
    if counts_only {
        return Ok(text_reply(format!("{} - {} media files.\n{counts_line}{total} match the filter.\n", pathkey::display(&dir), files.len())));
    }
    let order = if sort_time { ", in capture-time order" } else { "" };
    // A caption column only when a frame of the folder has one (photo_caption_set writes them).
    let with_captions = !captions.is_empty();
    // A shortlist column only when the collection has a shortlist (photo_shortlist_set writes it, #839).
    let with_shortlist = !shortlist.is_empty();
    let mut out = format!(
        "{} - {total}{scope} frame(s) (of {} media files){order}\n{counts_line}\nframe | flag | captured | tags{}{}\n",
        pathkey::display(&dir),
        files.len(),
        if with_captions { " | caption" } else { "" },
        if with_shortlist { " | shortlist" } else { "" }
    );
    let tag_map = tags_of_shown(&facts, rows.iter().skip(offset).take(limit).map(|r| r.2.clone()), |p, exif, stats| {
        let f = frame_tags_for(p, exif, stats, &edits);
        // Claude can tell a correction from a detection: a hand-added tag reads `bird (yours)`, a removed one is
        // listed as `removed: bear` (#691).
        let mut t: Vec<String> = f.all().into_iter().map(|t| if f.added.contains(&t) { format!("{t} (yours)") } else { t }).collect();
        t.extend(f.removed.iter().map(|r| format!("removed: {r}")));
        t
    });
    for (name, flag, key, at, caption) in rows.iter().skip(offset).take(limit) {
        let tags = tag_map.get(key).map(|t| t.join(", ")).unwrap_or_default();
        let cap = if with_captions { format!(" | {}", caption.replace('\n', " ")) } else { String::new() };
        let sl = if with_shortlist { if shortlist.contains(key) { " | shortlisted" } else { " | " } } else { "" };
        out.push_str(&format!("{name} | {} | {} | {tags}{cap}{sl}\n", flag_word(*flag), fmt_stamp(*at)));
    }
    if total > offset + limit {
        out.push_str(&format!("... and {} more (next offset {})\n", total - offset - limit, offset + limit));
    }
    out.push_str(
        "\nPer-frame quality is in frame_metrics_get / stack_rank_get. Flags and tags come from the app's index pass - open the collection once if they are blank.\n",
    );
    Ok(text_reply(out))
}

/// One 100% crop for `crop_get` (#646): of the developed photo (`thumb-generated`, edits shown,
/// through the full-resolution path) when `want` is Generated and the graphics device can draw it,
/// never of the camera's own JPEG (#1091). Returns the crop, the frame's size, the crop's
/// corner, the kind used and, when it is not the kind asked for, why.
fn crop_one(
    cat: &Catalog,
    src: &str,
    x: f32,
    y: f32,
    size: u32,
    want: crate::rendered::ThumbKind,
    overlay: Option<(&str, bool)>,
    original: bool,
) -> Result<(image::RgbImage, (u32, u32), (u32, u32), crate::rendered::ThumbKind, Option<String>), String> {
    if overlay.is_some() && want != crate::rendered::ThumbKind::Generated {
        return Err("A mask overlay needs the developed photo (kind thumb-generated).".into());
    }
    use crate::rendered::ThumbKind;
    if want == ThumbKind::Generated {
        match crate::export::develop_crop(cat, src, x, y, size, overlay, &call_cancel(), original) {
            Ok((img, dims, corner)) => {
                let rgb = image::RgbImage::from_raw(img.w, img.h, img.rgb).ok_or("the developed crop does not match its size")?;
                return Ok((rgb, dims, corner, ThumbKind::Generated, None));
            }
            // never swapped for the camera's JPEG (#1091, JW: "No camera previews."): the frame is named with the reason and no picture is given
            Err(f) => return Err(f.message()),
        }
    }
    Err("no picture can be given for this frame".into())
}

/// `kind` of crop_get: `thumb-generated` (the default, and the only one).
fn parse_crop_kind(v: Option<&str>) -> Result<crate::rendered::ThumbKind, String> {
    use crate::rendered::ThumbKind;
    match v {
        None => Ok(ThumbKind::Generated),
        Some(w) if w == ThumbKind::Generated.as_str() => Ok(ThumbKind::Generated),
        Some(w) if w == ThumbKind::Embedded.as_str() => Err("kind 'thumb-embedded' is gone: no tool gives the camera's own JPEG. The default (thumb-generated) is the photo as it is now.".into()),
        Some(w) => Err(format!("kind is 'thumb-generated' (the default), not '{w}'.")),
    }
}

/// What a crop was cut from, for the reply.
fn crop_source_note(kind: crate::rendered::ThumbKind, why: &Option<String>) -> String {
    use crate::rendered::ThumbKind;
    match (kind, why) {
        (ThumbKind::Generated, _) => "Source: thumb-generated at 100%, the developed photo with the user's edits (the full-resolution path, not the camera's JPEG).".to_string(),
        (ThumbKind::Embedded, _) => String::new(), // never made: crops are only of the developed photo (#1091)
    }
}

/// Where a loupe with no x/y is centred (#162): the camera's AF point from the maker notes (Canon CR3), else the middle of the
/// largest face already detected, else the frame's centre. The `String` says which one it was, for the reply.
fn default_loupe_centre(src: &std::path::Path) -> ((f32, f32), String) {
    let af = storylight_ingest::afpoint::af_point(src);
    // The stored detections are only read when there is no AF point to use.
    let faces = if af.is_some() { Vec::new() } else { storylight_library::crop_hints(&src.to_string_lossy()).map(|h| h.faces).unwrap_or_default() };
    loupe_centre_from(af, &faces)
}

/// [`default_loupe_centre`]'s choice, from what was found: the AF point, else the first (largest) face box, else the middle.
fn loupe_centre_from(af: Option<(f32, f32)>, faces: &[[f32; 4]]) -> ((f32, f32), String) {
    if let Some((x, y)) = af {
        return ((x, y), format!("the camera's AF point (the point it focused on, from the maker notes) at x {x:.2}, y {y:.2} (fractions of the frame)"));
    }
    if let Some(f) = faces.first() {
        let (x, y) = ((f[0] + f[2]) / 2.0, (f[1] + f[3]) / 2.0);
        return ((x, y), format!("the largest face found in the frame, at x {x:.2}, y {y:.2} (this file has no AF point to read)"));
    }
    ((0.5, 0.5), "the middle of the frame (no AF point in this file, and no face found in it)".to_string())
}

/// The loupe (#162): a 100% crop of one frame, so focus can be checked by eye
/// rather than taken from a sharpness grade. With no `x`/`y` it is centred on the AF point, else the largest face, else the
/// middle ([`default_loupe_centre`]), and the reply says which.
fn crop_get(cat: &Catalog, collection_id: &str, filename: &str, at: (Option<f64>, Option<f64>), size: u32, want: crate::rendered::ThumbKind, overlay: Option<(&str, bool)>, original: bool) -> Result<Value, String> {
    use base64::Engine;
    let dir = collection_dir(cat, collection_id)?;
    let Some(src) = frame_file(&dir, filename) else {
        return Err(format!("{filename} is not in this collection (see frame_list)."));
    };
    let path = src.to_string_lossy().into_owned();
    let ((x, y), centred) = match long_xy_to_fractions(cat, &path, at)? {
        (None, None) => {
            let ((x, y), how) = default_loupe_centre(&src);
            match to_view(cat, &path, x.into(), y.into(), "That point") {
                _ if original => ((x, y), format!("Centred on {how}.")),
                Ok((vx, vy)) => ((vx as f32, vy as f32), format!("Centred on {how}.")),
                // the crop leaves it out
                Err(_) if develop_view(cat, &path).is_ok() => ((0.5, 0.5), "The camera's point or the face is outside the crop, so this is the middle of the cropped picture.".to_string()),
                // straightened or flipped: the point is not mapped, so it is only near
                Err(_) => ((x, y), format!("Centred near {how} (approximately: the edit straightens or flips the photo).")),
            }
        }
        (x, y) => (crop_point(cat, &path, (x.unwrap_or(0.5), y.unwrap_or(0.5)), original)?, "Centred where you asked (x/y).".to_string()),
    };
    let (crop, (w, h), (left, top), kind, why) = crop_one(cat, &src.to_string_lossy(), x, y, size, want, overlay, original)?;
    let side = crop.width();
    let (place, note) = crop_box_text(cat, &path, original, (w, h), (left, top), side);
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(crop)
        .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    let key = format!(
        "{filename} - a {side}x{side} px crop at 100% from the {w}x{h} frame, top-left at ({left}, {top}) {place}; scale 1: one image pixel is one photo pixel; the {note}). {centred} {} Move with x/y: the centre, as long-edge proportions (the photo's long side is 1.0; x across, y down, from the top-left of the upright, uncropped photo).\n",
        if original { "Source: ORIGINAL, Storylight's own render of the raw with NO edits (no crop, Auto, masks or removals); not the photo as it is now.".to_string() } else { crop_source_note(kind, &why) },
    );
    Ok(json!({ "content": [
        { "type": "text", "text": key },
        {
            "type": "image",
            "mimeType": "image/jpeg",
            "data": base64::engine::general_purpose::STANDARD.encode(&jpeg)
        }
    ]}))
}

/// An agent's long-edge x/y (each optional) as fractions of the photo's width and height, for the colour and crop code inside; refused with the bounds named.
fn long_xy_to_fractions(cat: &Catalog, path: &str, at: (Option<f64>, Option<f64>)) -> Result<(Option<f32>, Option<f32>), String> {
    if at.0.is_none() && at.1.is_none() {
        return Ok((None, None));
    }
    let (fx, fy) = agent_spot(cat, path, at.0.unwrap_or(0.0), at.1.unwrap_or(0.0))?;
    Ok((at.0.map(|_| fx as f32), at.1.map(|_| fy as f32)))
}

/// The centre `crop_one` takes for a place on the uncropped photo (fractions of it): the same place in the view Develop shows, unless `original`
/// asks for the raw with no edits.
fn crop_point(cat: &Catalog, path: &str, (fx, fy): (f32, f32), original: bool) -> Result<(f32, f32), String> {
    if original {
        return Ok((fx, fy));
    }
    let (x, y) = to_view(cat, path, fx.into(), fy.into(), "That spot").map_err(|why| format!("{why} With original: true crop_get shows that spot of the unedited raw."))?;
    Ok((x as f32, y as f32))
}

/// Where a crop's box is, for the reply: long-edge proportions of the uncropped photo, mapped back through the edit's crop and turns, with its pixels
/// there; and what "the frame" is. A straightened or flipped photo cannot be mapped, so the reply says the numbers are of the picture as edited.
fn crop_box_text(cat: &Catalog, path: &str, original: bool, (w, h): (u32, u32), (left, top): (u32, u32), side: u32) -> (String, String) {
    let view = if original { None } else { Some(develop_view(cat, path)) };
    let edited = match &view {
        Some(Ok(v)) => v.left != 0.0 || v.top != 0.0 || v.right != 0.0 || v.bottom != 0.0 || v.quarters % 4 != 0,
        _ => false,
    };
    let note = crate::units::Frame { w: w as f64, h: h as f64 }.note();
    let (fw, fh) = (w as f64, h as f64);
    if edited {
        let corner = |x: u32, y: u32| view_to_long(cat, path, x as f64 / fw, y as f64 / fh);
        if let (Some(a), Some(b), Some(f)) = (corner(left, top), corner(left + side, top + side), photo_frame(cat, path)) {
            let (x0, x1, y0, y1) = (a[0].min(b[0]), a[0].max(b[0]), a[1].min(b[1]), a[1].max(b[1]));
            let px = |v: f64| (v * f.long()).round();
            return (
                format!("= long-edge proportions x {x0:.6} to {x1:.6}, y {y0:.6} to {y1:.6} of the full-size photo (pixels x {} to {}, y {} to {} there", px(x0), px(x1), px(y0), px(y1)),
                format!("frame is the photo cropped and turned as edited; the full-size photo is {}", f.note()),
            );
        }
    }
    if let Some(Err(_)) = view {
        return (format!("(pixels of the picture as edited, which is straightened or flipped, so not places on the uncropped photo: x {left} to {}, y {top} to {}", left + side, top + side), note);
    }
    let long = w.max(h) as f64;
    (
        format!(
            "= long-edge proportions x {:.6} to {:.6}, y {:.6} to {:.6} of the full-size photo (pixels x {left} to {}, y {top} to {}",
            left as f64 / long,
            (left + side) as f64 / long,
            top as f64 / long,
            (top + side) as f64 / long,
            left + side,
            top + side
        ),
        note,
    )
}

/// The most frames `crop_get` lays side by side: one Winnow page.
const CROP_MAX_FRAMES: usize = 8;

/// `crop_get` across frames (#623): the same x/y of each frame (fractions of the upright
/// frame, so frames of different sizes show the same part of the picture), 100% each, in
/// one image numbered like `sheet_get`, to compare focus, eyes or a face across a burst
/// without one call and one image per frame.
fn crop_get_many(cat: &Catalog, collection_id: &str, filenames: &[String], at: (Option<f64>, Option<f64>), size: u32, want: crate::rendered::ThumbKind, original: bool) -> Result<Value, String> {
    use base64::Engine;
    let dir = collection_dir(cat, collection_id)?;
    if filenames.is_empty() || filenames.len() > CROP_MAX_FRAMES {
        return Err(format!("filenames is 1 to {CROP_MAX_FRAMES} frames (a Winnow page), got {}.", filenames.len()));
    }
    let missing: Vec<&str> = filenames.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
    if !missing.is_empty() {
        return Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")));
    }
    // x/y are long-edge proportions of the FIRST frame; the same relative spot (fractions of the upright frame) is cut from each
    let first = frame_file(&dir, &filenames[0]).expect("checked above");
    let (fx, fy) = long_xy_to_fractions(cat, &first.to_string_lossy(), at)?;
    let asked = fx.is_some() || fy.is_some();
    let (x, y) = (fx.unwrap_or(0.5), fy.unwrap_or(0.5));
    let mut panels = Vec::with_capacity(filenames.len());
    let mut key = String::new();
    for name in filenames {
        let src = frame_file(&dir, name).expect("checked above");
        // One frame at a time: the picture is dropped once its square is cut.
        let path = src.to_string_lossy().into_owned();
        // with no x/y it is the middle of the picture as shown
        let (cx, cy) = if asked { crop_point(cat, &path, (x, y), original).map_err(|e| format!("{name}: {e}"))? } else { (x, y) };
        let (crop, (w, h), (left, top), kind, _why) = crop_one(cat, &path, cx, cy, size, want, None, original).map_err(|e| format!("{name}: {e}"))?;
        let side = crop.width();
        let (place, _) = crop_box_text(cat, &path, original, (w, h), (left, top), side);
        key.push_str(&format!(
            "{}. {name} - {side}x{side} px at 100% (scale 1) from the {w}x{h} frame, box {place}), {}.\n",
            panels.len() + 1,
            kind.as_str(),
        ));
        panels.push(storylight_library::sheet::CropPanel { filename: name.clone(), image: crop });
    }
    let cols = storylight_library::sheet::default_cols(panels.len()).min(4);
    let title = format!("{} frames, the same spot (x {:.2}, y {:.2})", panels.len(), x, y);
    let sheet = storylight_library::sheet::render_crops(&panels, &title, cols).map_err(|e| format!("could not render the crops: {e}"))?;
    let head = format!(
        "{title}\n{} panels, {} columns, reading order. Each panel is the developed photo at 100% (edits shown).\n",
        panels.len(),
        sheet.cols
    );
    Ok(json!({ "content": [
        { "type": "text", "text": format!("{head}{key}") },
        { "type": "image", "mimeType": "image/jpeg", "data": base64::engine::general_purpose::STANDARD.encode(&sheet.jpeg) }
    ]}))
}

/// Where frame_render writes: the caller's `out_dir`, which must be absolute (a
/// relative one would be resolved against the app's own working folder, which the
/// caller cannot see, and the reply would then name a folder it never wrote to,
/// #393), else a fresh temporary folder.
fn export_dir(out_dir: Option<&str>) -> Result<std::path::PathBuf, String> {
    match out_dir {
        Some(d) if !d.trim().is_empty() => {
            let p = std::path::PathBuf::from(d.trim());
            if !p.is_absolute() {
                return Err(format!(
                    "out_dir must be an absolute path (for example C:/Users/you/albums/june); '{d}' is relative to a folder you cannot see. Pass the full path, or leave out_dir out for a short default folder."
                ));
            }
            Ok(p)
        }
        _ => Ok(std::env::temp_dir().join("storylight-mcp-exports").join(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).to_string(),
        )),
    }
}

/// An absolute, plain spelling of `p` (no `\?\` prefix) without touching the disk.
pub(crate) fn plain_absolute(p: &std::path::Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
}

/// `p` with every junction and symlink resolved, without the `\\?\` prefix. A folder that does not
/// exist yet is its nearest existing parent resolved, plus the rest as written.
fn real_path(p: &std::path::Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut rest = Vec::new();
    let mut base = abs.clone();
    loop {
        if let Ok(real) = std::fs::canonicalize(&base) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return plain_absolute(&out);
        }
        match (base.file_name().map(|n| n.to_os_string()), base.parent().map(|d| d.to_path_buf())) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                base = parent;
            }
            _ => return plain_absolute(&abs),
        }
    }
}

/// frame_render writes files the assistant chose a folder for; that folder must
/// not be one where photos live, or a re-encode could replace an original (a
/// JPEG, or the JPEG half of a RAW+JPEG pair). Refused: any registered
/// collection, and the library root, with everything under them.
pub(crate) fn refuse_library_dir(cat: &Catalog, out: &std::path::Path) -> Result<(), String> {
    let here = plain_absolute(out);
    // Where the folder really is: a junction or symlink under a harmless name can point into the library (#625).
    let real_here = real_path(out);
    let mut homes: Vec<String> = cat.collections_with_ids().unwrap_or_default().into_iter().map(|(_, p, _)| p).collect();
    let settings = cat.settings();
    if !settings.default_import_path().is_empty() {
        homes.push(settings.default_import_path().to_string());
    }
    for o in settings.other_folders() {
        if !o.path.trim().is_empty() {
            homes.push(o.path.clone()); // every other listed folder, read in place or not, is no place to render into either (#870, #896)
        }
    }
    for home in homes {
        let real_home = real_path(std::path::Path::new(&home));
        let inside = |p: &str, h: &str| pathkey::canon(p) == pathkey::canon(h) || pathkey::is_under(p, h);
        if inside(&here, &home) || inside(&real_here, &home) || inside(&real_here, &real_home) || inside(&here, &real_home) {
            return Err(format!(
                "out_dir {} is inside the photo library ({}). Choose a folder outside the library, or leave out_dir out for a temporary one: rendering here could replace an original.",
                pathkey::display(&here),
                pathkey::display(&home)
            ));
        }
    }
    Ok(())
}

/// Write `bytes` as `<stem>.jpg` in `dir` without replacing anything: when the
/// name is taken (the filesystem decides, so IMG_1.JPG counts as IMG_1.jpg on
/// NTFS) the next free `<stem>-2.jpg`, `-3`, ... is used. A write that fails
/// leaves no half file behind.
fn write_new_jpeg(dir: &std::path::Path, stem: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    for n in 1u32.. {
        let name = if n == 1 { format!("{stem}.jpg") } else { format!("{stem}-{n}.jpg") };
        let dest = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(mut f) => {
                return match f.write_all(bytes).and_then(|_| f.flush()) {
                    Ok(()) => Ok(dest),
                    Err(e) => {
                        drop(f);
                        let _ = std::fs::remove_file(&dest);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// The most frames a `frame_render` reply lists one by one; above it the reply is a summary and
/// the per-file sizes go to `manifest.json` (`verbose: true` lists them anyway).
const RENDER_LIST_MAX: usize = 20;

/// The lowest JPEG quality `max_kb` will go down to: below it a photo looks damaged.
const MIN_BUDGET_QUALITY: u8 = 60;

/// The longest path a render may produce (Python and other tools on Windows stop at 260).
const MAX_RENDER_PATH: usize = 240;

/// What a `frame_render` call asks for.
struct RenderRequest<'a> {
    filenames: Vec<String>,
    /// Render every frame with this flag (1 pick, 2 keep, -1 reject, 0 undecided) instead of `filenames`.
    flag: Option<storylight_library::filter::Filter>,
    exclude: Vec<String>,
    /// The long edges to write, largest first.
    edges: Vec<u32>,
    /// The caller named `long_edges`: each file carries its edge in its name (`<stem>-<edge>.jpg`).
    several: bool,
    quality: u8,
    max_kb: Option<u32>,
    out_dir: Option<&'a str>,
    min_score: Option<f32>,
    verbose: bool,
    /// A dry run (#646): these Develop settings on top of each frame's stored edit; nothing is stored.
    settings: Option<serde_json::Map<String, Value>>,
    /// Draw this mask (its id, and whether as its grey alpha alone) over the one frame, as Develop's overlay does (#935).
    mask: Option<(String, bool)>,
    /// The raw with no edits at all (#1091 `original`).
    original: bool,
}

/// One JPEG `frame_render` wrote.
struct RenderedFile {
    path: String,
    source: String,
    w: u32,
    h: u32,
    bytes: usize,
    /// The quality it was encoded at, when `max_kb` chose it.
    quality: Option<u8>,
}

/// The frames a `frame_render` call covers: the named ones, or every frame with `flag`, minus
/// `exclude` (matched without regard to case), in filename order for a flag.
fn select_render_frames(
    cat: &Catalog,
    dir: &str,
    filenames: &[String],
    flag: Option<storylight_library::filter::Filter>,
    exclude: &[String],
) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = match (filenames.is_empty(), flag) {
        (false, Some(_)) => return Err("Pass filenames or flag/filter, not both.".into()),
        (true, None) => {
            return Err("filenames (one or more frame filenames) or flag ('pick', 'keep', 'reject' or 'undecided') or filter (the Filter card's value) is required.".into())
        }
        (false, None) => filenames.to_vec(),
        (true, Some(want)) => filtered_names(cat, dir, &want)?,
    };
    let skip: std::collections::HashSet<String> = exclude.iter().map(|n| n.to_ascii_lowercase()).collect();
    names.retain(|n| !skip.contains(&n.to_ascii_lowercase()));
    if names.is_empty() {
        return Err("No frames to render: the flag and exclude left none.".into());
    }
    Ok(names)
}

/// Encode with `encode(quality)`. Without `max_kb` that is `quality` itself. With it, the highest
/// quality from [`MIN_BUDGET_QUALITY`] up to `quality` whose file fits `max_kb` KB, or the lowest
/// when none does (the last value says so). Returns the bytes, the quality used and whether it
/// still missed the budget.
fn encode_within<E>(
    quality: u8,
    max_kb: Option<u32>,
    mut encode: impl FnMut(u8) -> Result<Vec<u8>, E>,
) -> Result<(Vec<u8>, u8, bool), E> {
    let Some(kb) = max_kb else {
        return Ok((encode(quality)?, quality, false));
    };
    let budget = kb as usize * 1024;
    let top = encode(quality)?;
    if top.len() <= budget {
        return Ok((top, quality, false));
    }
    let (mut lo, mut hi) = (MIN_BUDGET_QUALITY.min(quality), quality);
    let floor = encode(lo)?;
    if floor.len() > budget {
        return Ok((floor, lo, true));
    }
    // `lo` fits and `hi` does not: narrow to the highest that does.
    let mut best = (floor, lo);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let bytes = encode(mid)?;
        if bytes.len() <= budget {
            best = (bytes, mid);
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok((best.0, best.1, false))
}

/// `rgb` (w x h) shrunk so its long side is `edge` pixels.
fn shrink_rgb(rgb: &[u8], w: u32, h: u32, edge: u32) -> (Vec<u8>, u32, u32) {
    let scale = edge as f64 / w.max(h) as f64;
    let (nw, nh) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    let view = image::ImageBuffer::<image::Rgb<u8>, &[u8]>::from_raw(w, h, rgb).expect("a w x h RGB buffer");
    let small = image::imageops::resize(&view, nw, nh, image::imageops::FilterType::Lanczos3);
    (small.into_raw(), nw, nh)
}

/// Where a render goes when the caller named no `out_dir`: a short folder in the user's pictures,
/// named for the collection.
fn default_render_dir(collection_name: &str) -> std::path::PathBuf {
    let name: String = collection_name
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '-' } else { c })
        .take(60)
        .collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    let base = storylight_ingest::localdata::profile_dir()
        .map(|p| p.join("Pictures").join("Storylight renders"))
        .unwrap_or_else(|| std::env::temp_dir().join("storylight-mcp-exports"));
    base.join(if name.is_empty() { "render" } else { &name })
}

/// Refuse an `out_dir` whose longest output path would pass [`MAX_RENDER_PATH`].
fn check_render_path(out: &std::path::Path, longest_stem: usize, several: bool) -> Result<(), String> {
    let dir = plain_absolute(out);
    // "\" + stem + "-<edge>" + ".jpg"
    let longest = dir.chars().count() + 1 + longest_stem + if several { 5 } else { 0 } + 4;
    if longest > MAX_RENDER_PATH {
        return Err(format!(
            "out_dir {} is too long: its longest file would be {longest} characters, past {MAX_RENDER_PATH} \
             (Python and other tools on Windows stop at 260). Use a shorter folder, or leave out_dir out for a short default.",
            pathkey::display(&dir)
        ));
    }
    Ok(())
}

/// Add `files` to `<out>/manifest.json` (`{"files": {"name.jpg": {w, h, kb, source, quality?}}}`),
/// keeping what an earlier render into the same folder put there.
fn write_manifest(out: &std::path::Path, files: &[RenderedFile]) -> Result<std::path::PathBuf, String> {
    let path = out.join("manifest.json");
    let mut all: serde_json::Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("files").and_then(Value::as_object).cloned())
        .unwrap_or_default();
    for f in files {
        let name = std::path::Path::new(&f.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut entry = json!({ "w": f.w, "h": f.h, "kb": f.bytes / 1024, "source": f.source });
        if let Some(q) = f.quality {
            entry["quality"] = json!(q);
        }
        all.insert(name, entry);
    }
    let text = serde_json::to_string_pretty(&json!({ "files": all })).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("could not write {}: {e}", pathkey::display(&path.to_string_lossy())))?;
    Ok(path)
}

/// What `frame_render` found, for the reply.
struct RenderReport {
    out: String,
    edges: Vec<u32>,
    frames: usize,
    files: Vec<RenderedFile>,
    not_enlarged: Vec<(String, u32, u32)>,
    over_budget: Vec<(String, usize)>,
    failed: Vec<(String, String)>,
    held_back: Vec<(String, f32, String)>,
    scores: Vec<f32>,
    min_score: Option<f32>,
    max_kb: Option<u32>,
    quality: u8,
    manifest: Option<String>,
    manifest_error: Option<String>,
    summary: bool,
}

fn render_reply(r: &RenderReport) -> String {
    let edge_txt = r.edges.iter().map(|e| e.to_string()).collect::<Vec<_>>().join(", ");
    let mut t = if r.summary {
        let mb = r.files.iter().map(|f| f.bytes).sum::<usize>() as f64 / (1024.0 * 1024.0);
        let mut s = format!(
            "Rendered {} frame(s) as {} file(s), {mb:.1} MB, long edge {edge_txt}px, into {}\n",
            r.frames - r.failed.len() - r.held_back.len(),
            r.files.len(),
            pathkey::display(&r.out)
        );
        let used: Vec<u8> = r.files.iter().filter_map(|f| f.quality).collect();
        if let (Some(lo), Some(hi)) = (used.iter().min(), used.iter().max()) {
            s.push_str(&format!("JPEG quality used {lo}-{hi} to fit max_kb {}.\n", r.max_kb.unwrap_or(0)));
        } else if r.quality != 100 {
            s.push_str(&format!("JPEG quality {}.\n", r.quality));
        }
        match (&r.manifest, &r.manifest_error) {
            (Some(m), _) => s.push_str(&format!(
                "{} lists every file's width, height and size; pass verbose: true to list them here.\n",
                pathkey::display(m)
            )),
            (None, Some(e)) => s.push_str(&format!("manifest.json was not written: {e}\n")),
            _ => {}
        }
        s
    } else {
        let mut s = format!(
            "Rendered {} file(s) at long edge {edge_txt}px into {}\n\n",
            r.files.len(),
            pathkey::display(&r.out)
        );
        for f in &r.files {
            let q = f.quality.map(|q| format!(" | q{q}")).unwrap_or_default();
            s.push_str(&format!("{} | {}x{}{q} | {} KB\n", pathkey::display(&f.path), f.w, f.h, f.bytes / 1024));
        }
        if let Some(m) = &r.manifest {
            s.push_str(&format!("\nThe same sizes are in {}.\n", pathkey::display(m)));
        }
        if let Some(e) = &r.manifest_error {
            s.push_str(&format!("\nmanifest.json was not written: {e}\n"));
        }
        s
    };
    if !r.not_enlarged.is_empty() {
        let line = |n: &(String, u32, u32)| format!("{} | written at {}x{}\n", n.0, n.1, n.2);
        if r.summary && r.not_enlarged.len() > 10 {
            t.push_str(&format!(
                "\n{} frame(s) were smaller than a long edge and are written at their own size (see the manifest).\n",
                r.not_enlarged.len()
            ));
        } else {
            t.push_str("\nNot enlarged (the source is smaller than a long edge, so each is written at its own size):\n");
            for n in &r.not_enlarged {
                t.push_str(&line(n));
            }
        }
    }
    if !r.over_budget.is_empty() {
        t.push_str(&format!(
            "\nOver max_kb {} even at quality {MIN_BUDGET_QUALITY} (written at {MIN_BUDGET_QUALITY} anyway):\n",
            r.max_kb.unwrap_or(0)
        ));
        for (n, kb) in &r.over_budget {
            t.push_str(&format!("{n} | {kb} KB\n"));
        }
    }
    if !r.failed.is_empty() {
        t.push_str("\nFailed:\n");
        for (n, e) in &r.failed {
            t.push_str(&format!("{n} | {e}\n"));
        }
    }
    if let Some(bar) = r.min_score {
        t.push('\n');
        if r.held_back.is_empty() {
            t.push_str(&format!("Minimum-score check: every frame met min_score {bar:.1}.\n"));
        } else {
            t.push_str(&format!(
                "Held back: acceptability below min_score {bar:.1}, NOT written. \
                 Tell the user; render these without min_score only if they still want them:\n"
            ));
            for (n, s, why) in &r.held_back {
                t.push_str(&format!("{n} | {s:.1} ({}) | {why}\n", Score::new(*s).letter()));
            }
        }
        t.push('\n');
        t.push_str(&grade_histogram("Acceptability of the requested frames", &r.scores));
    }
    t
}

#[cfg(test)]
static RENDER_DEVELOPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Render frames as JPEGs, developed: each with its stored Develop edit (the defaults when it
/// has none), as Develop shows it, fitted to a chosen long edge (or several, from the one
/// develop), into a directory, returning the written paths. The frames are named, or every frame
/// with a flag. A frame whose picture is smaller than a long edge is written at its own size
/// (never enlarged) and named in the reply. Up to 4096 px the picture is drawn from the working
/// image in one pass (about a Develop frame); a longer edge goes through the full-resolution
/// tiles (`export.rs`). `max_kb` picks the highest JPEG quality that fits. It needs the graphics
/// device the export uses: a frame that cannot be developed is listed as failed with the plain
/// reason. Above [`RENDER_LIST_MAX`] frames the reply is a summary and `manifest.json` in the
/// folder lists every file. The one RPC-shaped tool here: "render at this size" has no resource
/// behind it. Writes files (never the catalog), so it keeps the server's catalog-read-only stance.
fn frame_render(cat: &Catalog, collection_id: &str, req: RenderRequest) -> Result<Value, String> {
    let (dir, collection_name) = collection_row(cat, collection_id)?;
    if req.original && (req.settings.is_some() || req.mask.is_some()) {
        return Err("original is the raw with no edits: it does not go with settings or mask.".into());
    }
    let names = select_render_frames(cat, &dir, &req.filenames, req.flag, &req.exclude)?;
    // a mask the photo lacks is refused before anything is drawn or written (#935)
    if let Some((id, _)) = &req.mask {
        let [name] = names.as_slice() else { return Err("mask goes with ONE photo: give filename, not a flag or a list.".into()) };
        let src = frame_file(&dir, name).ok_or_else(|| format!("{name} is not in this collection."))?;
        crate::export::mask_slot(cat, &pathkey::canon(&src.to_string_lossy()), id).map_err(|f| f.message())?;
    }
    // The minimum-score check (TODO #156): score every requested frame first, so the
    // reply can show the whole spread and name exactly what was held back —
    // a soft frame once reached an album because nothing checked.
    let mut scores: Vec<f32> = Vec::new();
    let mut held_back: Vec<(String, f32, String)> = Vec::new();
    let mut to_render: Vec<&String> = Vec::new();
    for name in &names {
        let path = frame_file(&dir, name);
        match (req.min_score, path) {
            (Some(bar), Some(path)) => {
                let issues = storylight_library::frame_issues(&path.to_string_lossy());
                let accept = issues.iter().map(|i| i.score).fold(4.0_f32, f32::min);
                scores.push(accept);
                if accept < bar {
                    let why = issues
                        .iter()
                        .map(|i| format!("{}: {}", i.kind, i.detail))
                        .collect::<Vec<_>>()
                        .join("; ");
                    held_back.push((name.clone(), accept, why));
                    continue;
                }
                to_render.push(name);
            }
            _ => to_render.push(name),
        }
    }
    let out = match out_dir_given(req.out_dir) {
        true => export_dir(req.out_dir)?,
        false => default_render_dir(&collection_name),
    };
    refuse_library_dir(cat, &out)?;
    let longest_stem = names
        .iter()
        .map(|n| std::path::Path::new(n).file_stem().map_or(n.chars().count(), |s| s.to_string_lossy().chars().count()))
        .max()
        .unwrap_or(0);
    check_render_path(&out, longest_stem, req.several)?;
    let out_str = out.to_string_lossy().into_owned();
    std::fs::create_dir_all(&out).map_err(|e| format!("could not create {}: {e}", pathkey::display(&out_str)))?;

    let big = req.edges.iter().copied().max().unwrap_or(2048);
    let mut files: Vec<RenderedFile> = Vec::new();
    let mut not_enlarged: Vec<(String, u32, u32)> = Vec::new();
    let mut over_budget: Vec<(String, usize)> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    let to_render_total = to_render.len();
    for (i, name) in to_render.into_iter().enumerate() {
        call_progress(i, to_render_total);
        let Some(src) = frame_file(&dir, name) else {
            failed.push((name.clone(), "not found in this collection".into()));
            continue;
        };
        let src_str = pathkey::canon(&src.to_string_lossy());
        #[cfg(test)]
        RENDER_DEVELOPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // One develop at the largest edge; the smaller sizes are shrunk from it.
        let cancel = call_cancel();
        if cancel.is_set() {
            return Err(CANCELLED.into());
        }
        let developed = match (&req.mask, &req.settings) {
            _ if req.original => crate::export::develop_photo_as(cat, &src_str, Some(big), &cancel, &mut |_, _| true, false),
            (Some((id, alpha)), settings) => crate::export::develop_photo_masked(cat, &src_str, Some(big), &cancel, settings.as_ref(), (id, *alpha)),
            (None, Some(settings)) => crate::export::develop_photo_settings(cat, &src_str, Some(big), &cancel, &mut |_, _| true, settings),
            (None, None) => crate::export::develop_photo(cat, &src_str, Some(big), &cancel, &mut |_, _| true),
        };
        let developed = match developed {
            Ok(d) => d,
            Err(e) => {
                failed.push((name.clone(), e.message()));
                continue;
            }
        };
        let (dw, dh) = (developed.image.w, developed.image.h);
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
        let mut frame_failed = None;
        for &edge in &req.edges {
            let shrunk;
            let (rgb, w, h): (&[u8], u32, u32) = if edge >= dw.max(dh) {
                (&developed.image.rgb, dw, dh)
            } else {
                shrunk = shrink_rgb(&developed.image.rgb, dw, dh, edge);
                (&shrunk.0, shrunk.1, shrunk.2)
            };
            let encoded = encode_within(req.quality, req.max_kb, |q| {
                storylight_ingest::export_file::encode_jpeg(rgb, w, h, q, &developed.meta)
            });
            let (bytes, used, over) = match encoded {
                Ok(v) => v,
                Err(e) => {
                    frame_failed = Some(format!("{e:#}"));
                    break;
                }
            };
            let file_stem = if req.several { format!("{stem}-{edge}") } else { stem.clone() };
            match write_new_jpeg(&out, &file_stem, &bytes) {
                Ok(dest) => {
                    let path = dest.to_string_lossy().into_owned();
                    if over {
                        over_budget.push((pathkey::display_name(&path).to_string(), bytes.len() / 1024));
                    }
                    files.push(RenderedFile {
                        path,
                        source: name.clone(),
                        w,
                        h,
                        bytes: bytes.len(),
                        quality: req.max_kb.map(|_| used),
                    });
                    if dw.max(dh) < edge {
                        not_enlarged.push((name.clone(), dw, dh));
                    }
                }
                Err(e) => {
                    frame_failed = Some(format!("write failed: {e}"));
                    break;
                }
            }
        }
        if let Some(why) = frame_failed {
            failed.push((name.clone(), why));
        }
    }
    not_enlarged.dedup();

    let (manifest, manifest_error) = match write_manifest(&out, &files) {
        Ok(p) => (Some(p.to_string_lossy().into_owned()), None),
        Err(e) => (None, Some(e)),
    };
    Ok(text_reply(render_reply(&RenderReport {
        out: out_str,
        edges: req.edges.clone(),
        frames: names.len(),
        files,
        not_enlarged,
        over_budget,
        failed,
        held_back,
        scores,
        min_score: req.min_score,
        max_kb: req.max_kb,
        quality: req.quality,
        manifest,
        manifest_error,
        summary: names.len() > RENDER_LIST_MAX && !req.verbose,
    })))
}

/// Whether the caller named an `out_dir`.
fn out_dir_given(out_dir: Option<&str>) -> bool {
    out_dir.is_some_and(|d| !d.trim().is_empty())
}

/// Set or clear the pick/reject flag on frames (the P/X/U cull) from an
/// assistant. It does not write the catalog itself: it sends the same `photo.flag.set`
/// request the culling UI sends and waits for the flag receiver's reply
/// (`commands::flag`), which applies it, records it in the library history as
/// an assistant change ("Claude: Pick 3 frames"), and publishes `photo.flag.changed`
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
        if let Some(p) = frame_file(&dir, name) {
            paths.push(p.to_string_lossy().into_owned());
        } else {
            missing.push(name.clone());
        }
    }
    if paths.is_empty() {
        return Err(format!("None of those frames are in this collection: {}", missing.join(", ")));
    }
    // The same `photo.flag.set` request the culling UI sends, so the one flag receiver
    // applies it (one transaction, all-or-nothing), records it in the library
    // history (undoable with the `history_undo` tool or Ctrl+Z), and publishes the
    // `photo.flag.changed` fact a running app repaints from.
    let reply = storylight_bus::bus().call(
        storylight_bus::Message::backend(
            crate::commands::flag::TOPIC,
            json!({ "paths": paths, "flag": crate::commands::flag::word_of_flag(flag), "actor": Actor::Assistant, "seq": seq.to_string() }),
        ),
        std::time::Duration::from_secs(30),
    )?;
    let changed = reply.get("count").and_then(Value::as_u64).unwrap_or(0);

    let word = match flag {
        1 => "pick",
        2 => "keep",
        -1 => "reject",
        _ => "undecided",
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
        "\n{changed} file(s) actually changed (files already at '{word}' are left alone; a flag on one raw of an exposure bracket flags all of them). Wrote the catalog flag and queued it for the XMP sidecar. Undoable: the `history_undo` tool (or Ctrl+Z in the app) reverses this as one step. Each update_frame call is its own undo step; calls are not chained.\n"
    ));
    Ok(text_reply(out))
}

/// Run a command the registry offers to agents, translating the tool's
/// arguments (collection ids, filenames, stack ids) into the command's request.
fn agent_call(ctx: &McpCtx, spec: &crate::commands::CommandSpec, args: Option<&Value>) -> Result<Value, String> {
    let text = |k: &str| args.and_then(|a| a.get(k)).and_then(|v| v.as_str());
    let strings = |k: &str| -> Vec<String> {
        args.and_then(|a| a.get(k))
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    match spec.id {
        "photo.flag.set" => {
            let Some(id) = text("collection_id") else {
                return Err("collection_id is required (see collection_list).".into());
            };
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required (one or more frame filenames).".into());
            }
            // Present and null (or 'clear') removes the flag; absent is an error.
            let flag = match args.and_then(|a| a.get("flag")) {
                None => return Err("flag is required: 'pick', 'keep', 'reject', or null (clear).".into()),
                Some(Value::Null) => 0,
                Some(v) => match v.as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
                    Some("pick" | "picked" | "p") => 1,
                    Some("keep" | "kept" | "k") => 2,
                    Some("reject" | "rejected" | "x") => -1,
                    Some("clear" | "none" | "undecided" | "unflagged" | "u" | "") => 0,
                    _ => return Err("flag must be 'pick', 'keep', 'reject', or null (clear).".into()),
                },
            };
            let seq = SeqId::or_new(text("sequence_id").and_then(SeqId::parse));
            update_frame(&ctx.catalog, id, &names, flag, seq, &[])
        }
        "stack.set" => match (text("stack_id"), args.and_then(|a| a.get("dissolve")).and_then(Value::as_bool)) {
            (Some(id), Some(true)) => delete_stack(&ctx.catalog, id),
            (Some(id), _) => update_stack(
                &ctx.catalog,
                id,
                args.and_then(|a| a.get("filenames")).map(|_| strings("filenames")),
                &strings("add_filenames"),
                &strings("remove_filenames"),
                &strings("merge_stacks"),
                text("name"),
            ),
            (None, Some(true)) => Err("dissolve needs a stack_id (see sheet_list).".into()),
            (None, _) => match text("collection_id") {
                Some(id) => create_stack(&ctx.catalog, id, &strings("filenames"), text("name")),
                None => Err("collection_id is required to make a stack (see collection_list); to change one, pass stack_id (see sheet_list).".into()),
            },
        },
        "stack.name.set" => {
            let id = text("stack_id").ok_or("stack_id is required (see sheet_list).")?;
            let name = text("name").ok_or("name is required (an empty string clears it).")?;
            let Some(stack) = shown_stack(&ctx.catalog, id)? else {
                return Err(format!("No stack with id {id}. Use sheet_list."));
            };
            name_stack(&ctx.catalog, &stack_dir(&stack)?, id, name)?;
            Ok(text_reply(format!(
                "Stack {id}: {}. One undoable step in the library history.",
                if name.trim().is_empty() { "name cleared".to_string() } else { format!("named \"{}\"", name.trim()) }
            )))
        }
        "stack.order.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let items = args
                .and_then(|a| a.get("order"))
                .and_then(Value::as_array)
                .ok_or("order is required: a list of {stack_id} or {filename}, first to last.")?;
            let mut order = Vec::with_capacity(items.len());
            for item in items {
                if let Some(u) = item.get("stack_id").and_then(Value::as_str) {
                    if ctx.catalog.stack_by_uuid(u).map_err(|e| e.to_string())?.is_none() {
                        return Err(format!("No stack with id {u}. Use sheet_list."));
                    }
                    order.push(json!({ "stack": u }));
                } else if let Some(f) = item.get("filename").and_then(Value::as_str) {
                    check_members(&dir, &[f.to_string()])?;
                    order.push(json!({ "photo": f }));
                } else {
                    return Err(format!("Each order entry names a stack or a frame, {{\"stack_id\": ...}} or {{\"filename\": ...}}; got {item}."));
                }
            }
            bus_request(
                crate::commands::order::TOPIC,
                json!({ "path": dir, "order": order, "actor": Actor::Assistant }),
            )?;
            Ok(text_reply(format!(
                "Placed {} item(s) first to last; anything not listed keeps its place after them. One undoable step in the library history.",
                order.len()
            )))
        }
        "develop.wb.eyedropper.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let one = strings("filenames");
            let filename = text("filename").or(if one.len() == 1 { Some(one[0].as_str()) } else { None }).ok_or("filename is required (one photo; a filenames list of one is fine).")?;
            let file = frame_file(&dir, filename).ok_or_else(|| format!("Not found in this collection: {filename}. Use frame_list."))?;
            let coord = |k: &str| {
                args.and_then(|a| a.get(k)).and_then(Value::as_f64).ok_or(format!("{k} is required: a long-edge proportion (the photo's long side is 1.0; x across, y down, from the top-left)."))
            };
            let (x, y) = (coord("x")?, coord("y")?);
            let (ux, uy) = agent_spot(&ctx.catalog, &file.to_string_lossy(), x, y)?;
            let at = place_text(&ctx.catalog, &file.to_string_lossy(), ux, uy);
            let (fx, fy) = view_spot(&ctx.catalog, &file.to_string_lossy(), x, y)?;
            let reply = bus_request(
                "develop.wb.eyedropper.run",
                json!({ "path": file.to_string_lossy(), "x": fx, "y": fy, "actor": Actor::Assistant }),
            )?;
            let num = |k: &str| reply.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            Ok(text_reply(format!(
                "White balance set from the spot at {at} of {filename}: Temp {:+.1} (was {:+.1}), Tint {:+.1} (was {:+.1}). ONE undoable step in that photo's own Develop history (history_undo with collection_id + filename). If the photo is open in Develop it repaints by itself.",
                num("temp"),
                num("was_temp"),
                num("tint"),
                num("was_tint"),
            )))
        }
        "develop.wb.match.run" => {
            let mut p = args.cloned().unwrap_or_else(|| json!({}));
            let from = text("from").ok_or("from is required: the photo whose spot to match.")?.to_string();
            let coord = |v: Option<&Value>, k: &str| v.and_then(Value::as_f64).ok_or(format!("{k} is required: a long-edge proportion (the photo's long side is 1.0; x across, y down, from the top-left)."));
            let (x, y) = view_spot(&ctx.catalog, &from, coord(p.get("x"), "x")?, coord(p.get("y"), "y")?)?;
            p["x"] = json!(x);
            p["y"] = json!(y);
            if let Some(spots) = p.get_mut("spots").and_then(Value::as_object_mut) {
                for (path, s) in spots.iter_mut() {
                    let (x, y) = view_spot(&ctx.catalog, path, coord(s.get("x"), "x")?, coord(s.get("y"), "y")?)?;
                    *s = json!({ "x": x, "y": y });
                }
            }
            p["actor"] = json!(Actor::Assistant);
            let mut reply = bus_request("develop.wb.match.run", p)?;
            let back = |place: &mut Value, path: &str| {
                if let (Some(x), Some(y)) = (place["x"].as_f64(), place["y"].as_f64()) {
                    if let Some([lx, ly]) = view_to_long(&ctx.catalog, path, x, y) {
                        place["x"] = json!(crate::units::round9(lx));
                        place["y"] = json!(crate::units::round9(ly));
                    }
                }
            };
            if let Some(results) = reply.get_mut("results").and_then(Value::as_array_mut) {
                for r in results {
                    let path = r["path"].as_str().unwrap_or("").to_string();
                    back(&mut r["measured_at"], &path);
                }
            }
            if let Some(reference) = reply.get_mut("reference") {
                back(reference, &from);
            }
            Ok(text_reply(serde_json::to_string_pretty(&reply).map_err(|e| e.to_string())?))
        }
        "photo.label.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to label (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let label = args.and_then(|a| a.get("label")).cloned().ok_or("label is required: red, yellow, green, blue or purple, or null to clear it.")?;
            let reply = bus_request(
                crate::commands::label::TOPIC,
                json!({ "paths": paths, "label": label, "actor": Actor::Assistant }),
            )?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            let said = reply
                .get("label")
                .and_then(Value::as_str)
                .map(|c| format!("Labelled {c}:"))
                .unwrap_or_else(|| "Cleared the color label on".to_string());
            Ok(text_reply(if n == 0 {
                format!("Nothing changed: {} photo(s) already had that label.", names.len())
            } else {
                format!("{said} {n} of {} photo(s). ONE undoable step in the library history (history_undo, no scope).", names.len())
            }))
        }
        "photo.caption.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to caption (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let caption = args.and_then(|a| a.get("caption")).cloned().ok_or("caption is required: the text, or null to clear it.")?;
            let reply = bus_request(
                crate::commands::caption::TOPIC,
                json!({ "paths": paths, "caption": caption, "actor": Actor::Assistant }),
            )?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            let said = reply
                .get("caption")
                .and_then(Value::as_str)
                .map(|c| format!("Captioned \"{c}\" on"))
                .unwrap_or_else(|| "Cleared the caption on".to_string());
            Ok(text_reply(if n == 0 {
                format!("Nothing changed: {} photo(s) already had that caption.", names.len())
            } else {
                format!("{said} {n} of {} photo(s). ONE undoable step in the library history (history_undo, no scope).", names.len())
            }))
        }
        "photo.tag.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to tag (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "paths": paths, "actor": Actor::Assistant });
            for key in ["add", "remove", "clear"] {
                if let Some(v) = args.and_then(|a| a.get(key)) {
                    payload[key] = v.clone();
                }
            }
            let dry_run = args.and_then(|a| a.get("dry_run")).and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                payload["dry_run"] = json!(true);
            }
            let reply = bus_request(crate::commands::tag::TOPIC, payload)?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            let lines: Vec<String> = reply
                .get("changes")
                .and_then(Value::as_array)
                .map(|cs| {
                    cs.iter()
                        .map(|c| {
                            let file = c.get("path").and_then(Value::as_str).map(|p| pathkey::display(p)).unwrap_or_default();
                            let what = match c.get("edit").and_then(Value::as_str) {
                                Some("add") => "added",
                                Some("remove") => "removed",
                                _ => "back to the analysis's word",
                            };
                            format!("{} | {} | {what}", file, c.get("tag").and_then(Value::as_str).unwrap_or(""))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let head = if dry_run {
                format!("Dry run, nothing written: would change {n} of {} photo(s).", names.len())
            } else if n == 0 {
                format!("Nothing changed: {} photo(s) already had those tags.", names.len())
            } else {
                format!("Changed tags on {n} of {} photo(s). ONE undoable step in the library history (history_undo, no scope).", names.len())
            };
            Ok(text_reply(if lines.is_empty() { head } else { format!("{head}\nphoto | tag | now\n{}", lines.join("\n")) }))
        }
        "collection.add" => {
            let path = text("path").ok_or("path is required: the folder to add.")?;
            let mut payload = json!({ "path": path, "actor": Actor::Assistant });
            if let Some(n) = text("name") {
                payload["name"] = json!(n);
            }
            let reply = bus_request(crate::commands::collection::ADD, payload)?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(if n == 0 {
                format!("Nothing changed: {} is already a collection.", pathkey::display(path))
            } else {
                format!("Added {} as a collection. ONE undoable step in the library history (history_undo, no scope).", pathkey::display(path))
            }))
        }
        "collection.name.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let name = text("name").ok_or("name is required.")?;
            let reply = bus_request(crate::commands::collection::RENAME, json!({ "path": dir, "name": name, "actor": Actor::Assistant }))?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(if n == 0 { "Nothing changed: it already has that name.".to_string() } else { format!("Renamed the collection to {name}. ONE undoable step in the library history (history_undo, no scope).") }))
        }
        "collection.status.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let status = match args.and_then(|a| a.get("status")) {
                None => return Err("status is required: a status's name from collection_list, or null for none.".into()),
                Some(Value::Null) => Value::Null,
                Some(Value::String(s)) => json!(s),
                Some(_) => return Err("status is a status's name, or null.".into()),
            };
            let reply = bus_request(crate::commands::collection_status::TOPIC, json!({ "path": dir, "status": status, "actor": Actor::Assistant }))?;
            let said = match &status {
                Value::String(s) if !s.trim().is_empty() => format!("Set {} to {}", pathkey::display(&dir), s.trim()),
                _ => format!("Cleared the status of {}", pathkey::display(&dir)),
            };
            Ok(text_reply(if reply.get("changed").and_then(Value::as_bool).unwrap_or(false) {
                format!("{said}. ONE undoable step in the library history (history_undo, no scope).")
            } else {
                "Nothing changed: it already has that status.".to_string()
            }))
        }
        "collection.remove" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            bus_request(crate::commands::collection::REMOVE, json!({ "path": dir, "actor": Actor::Assistant }))?;
            Ok(text_reply(format!(
                "Removed {} from the library. Nothing was deleted: its photos, flags and edits are still stored and no file was touched. ONE undoable step in the library history (history_undo brings it back).",
                pathkey::display(&dir)
            )))
        }
        "task.cancel" => {
            let task = args.and_then(|a| a.get("task")).and_then(Value::as_u64).ok_or("task is required: the id a tool replied with.")?;
            let reply = bus_request("task.cancel", json!({ "task": task, "actor": Actor::Assistant }))?;
            let cancelled = reply.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
            Ok(text_reply(if cancelled {
                format!("Asked task {task} to stop. It ends as cancelled at its next stopping point; what it had finished stays.")
            } else {
                format!("Nothing to cancel: task {task} is not running, or it cannot be cancelled.")
            }))
        }
        "hdr.merge.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.len() < 2 {
                return Err("filenames needs at least two frames: the raws of one bracket (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not merged: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let tags = crate::library_cmds::brackets_of(&ctx.catalog, &dir).map_err(|e| e.to_string())?;
            let files: Vec<std::path::PathBuf> = names.iter().filter_map(|n| frame_file(&dir, n)).collect();
            let tagged: Vec<_> = files.iter().map(|f| tags.get(&pathkey::canon(&f.to_string_lossy())).map(|t| (f, t))).collect();
            let Some(first) = tagged.iter().flatten().next().map(|(_, t)| t.id.clone()) else {
                return Err("None of these frames is in an exposure bracket, so there is nothing to merge.".into());
            };
            if let Some(i) = tagged.iter().position(|t| t.is_none_or(|(_, t)| t.id != first)) {
                return Err(format!("{} is not in the same bracket as the others; name the frames of one bracket.", names[i]));
            }
            let base = tagged
                .iter()
                .flatten()
                .find(|(_, t)| t.role == storylight_library::brackets::Role::Base)
                .map(|(f, _)| (*f).clone())
                .ok_or("The Base frame of the bracket is not among these; include the middle exposure.")?;
            let reply = bus_request("hdr.merge.run", json!({ "collection": dir, "bracket": first, "files": files, "base": base, "actor": Actor::Assistant }))?;
            let task = reply.get("task").and_then(Value::as_u64).unwrap_or(0);
            let merge = reply.get("by").and_then(Value::as_str).unwrap_or("");
            Ok(text_reply(format!(
                "Merge id {merge} (the hdr_mosaic_open, hdr_mosaic_get, hdr_region_set and hdr_output_render tools take it). Merging {} frames (Base {}) as task {task} (task_cancel stops it; nothing is written until the merge is done). The DNG appears next to the raws and joins their stack; that is ONE undoable step in the library history (history_undo sends the DNG to the Recycle Bin).",
                files.len(),
                base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            )))
        }
        "photo.export.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let mut names = strings("filenames");
            // #1156: by filter the list is of photos (a bracket is its picture even when one member passes); named, one member is itself
            let mut asked = crate::export_items::Asked::Files;
            if let (true, Some(f)) = (names.is_empty(), filter_arg(args, None)?) {
                names = filtered_names(&ctx.catalog, &dir, &f)?;
                asked = crate::export_items::Asked::Photos;
            }
            if names.is_empty() {
                return Err("filenames (or a filter that matches some frames) is required: the photos to export (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not exported: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let folded = crate::export_items::fold(&ctx.catalog, &paths, asked);
            let count = folded.paths.len();
            let mut payload = json!({ "paths": folded.paths, "actor": Actor::Assistant });
            if let Some(d) = text("out_dir") {
                payload["out_dir"] = json!(d);
            }
            let reply = bus_request(crate::commands::photo_export::TOPIC, payload)?;
            let task = reply.get("task").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(format!(
                "Exporting {count} photo(s) as task {task} (task_cancel stops it). The JPEGs are written as the task goes, to new names only. When the files are written they are ONE undoable step in the library history (history_undo sends them to the Recycle Bin).{}",
                crate::export_items::unmerged_line(folded.unmerged).map(|l| format!(" {l}")).unwrap_or_default()
            )))
        }
        "photo.collection.set" => {
            let from = collection_dir(&ctx.catalog, text("from_collection_id").ok_or("from_collection_id is required (see collection_list).")?)?;
            let to = collection_dir(&ctx.catalog, text("to_collection_id").ok_or("to_collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to move (see frame_list).".into());
            }
            let reply = bus_request(crate::commands::photo_collection::SET, json!({ "from": from, "to": to, "files": names, "actor": Actor::Assistant }))?;
            let left: Vec<String> = reply.get("left_in_source").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let mut t = format!("Moved {} photo(s) from {} to {}. ONE undoable step in the library history (history_undo moves the files back).", names.len(), pathkey::display(&from), pathkey::display(&to));
            if !left.is_empty() {
                t.push_str(&format!("\nThese originals could not be sent to the Recycle Bin (the drive has none, or the file is in use), so they are still in {} as well: {}.", pathkey::display(&from), left.join(", ")));
            }
            Ok(text_reply(t))
        }
        "photo.score.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to score (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "paths": paths, "actor": Actor::Assistant });
            if let Some(v) = args.and_then(|a| a.get("score")) {
                payload["score"] = v.clone();
            }
            let dry_run = args.and_then(|a| a.get("dry_run")).and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                payload["dry_run"] = json!(true);
            }
            let reply = bus_request(crate::commands::score::TOPIC, payload)?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            let score = args.and_then(|a| a.get("score")).and_then(Value::as_f64);
            let said = score.map_or("Cleared the hand score of".to_string(), |s| format!("Scored {s} on"));
            Ok(text_reply(if dry_run {
                format!("Dry run, nothing written: would change the score of {n} of {} photo(s).", names.len())
            } else if n == 0 {
                format!("Nothing changed: {} photo(s) already had that score.", names.len())
            } else {
                format!("{said} {n} of {} photo(s). ONE undoable step in the library history (history_undo, no scope).", names.len())
            }))
        }
        "photo.shortlist.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to shortlist (see frame_list).".into());
            }
            let on = args.and_then(|a| a.get("on")).and_then(Value::as_bool).ok_or("on is required: true puts the photos on the shortlist, false takes them off.")?;
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let reply = bus_request(crate::commands::shortlist::TOPIC, json!({ "paths": paths, "on": on, "actor": Actor::Assistant }))?;
            let n = reply.get("count").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(if n == 0 {
                format!("Nothing changed: {} photo(s) were already {} the shortlist.", names.len(), if on { "on" } else { "off" })
            } else {
                format!("{} {n} of {} photo(s) {} the shortlist. ONE undoable step in the library history (history_undo, no scope).", if on { "Put" } else { "Took" }, names.len(), if on { "on" } else { "off" })
            }))
        }
        "stack.cover.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let file = match args.and_then(|a| a.get("filename")) {
                None => return Err("filename is required: a frame to show, or null to unpin.".into()),
                Some(Value::Null) => None,
                Some(v) => {
                    let name = v.as_str().ok_or("filename must be a string or null.")?;
                    Some(frame_file(&dir, name).ok_or_else(|| format!("Not found in this collection: {name}. Use frame_list."))?)
                }
            };
            bus_request(
                crate::commands::cover::TOPIC,
                json!({
                    "collection": dir,
                    "cover": file.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                    "actor": Actor::Assistant
                }),
            )?;
            Ok(text_reply(match file {
                Some(p) => format!("Pinned {} as the collection's cover. One undoable step.", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                None => "Unpinned the collection's cover: its tile is back to the automatic pick. One undoable step.".to_string(),
            }))
        }
        "stack.reset" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            bus_request(
                crate::commands::stack::RESET,
                json!({ "path": dir, "actor": Actor::Assistant }),
            )?;
            Ok(text_reply(
                "Reset the collection to fresh draft stacks. One undoable step: history_undo brings every kept stack back as itself.".to_string(),
            ))
        }
        "library.sync.run" => {
            // the page's own row, for one listed folder or all (#1137); a path that is not a listed folder is refused by the row, with the list
            let mut payload = json!({ "actor": Actor::Assistant });
            if let Some(p) = text("path") {
                payload["path"] = json!(p);
            }
            let reply = bus_request("library.sync.run", payload)?;
            Ok(text_reply(format!(
                "Started Synchronize (task {}, shown in the Tasks panel, cancellable). It adds the folders and photos found under the listed folders and says what was new when it ends.",
                reply.get("task").and_then(Value::as_u64).unwrap_or(0)
            )))
        }
        id @ ("hdr.mosaic.open" | "hdr.mosaic.get" | "hdr.region.set" | "hdr.output.render") => {
            // the page's own rows (#1075): the arguments are the row's payload
            let mut payload = args.cloned().unwrap_or_else(|| json!({}));
            payload["actor"] = json!(Actor::Assistant);
            let mut reply = bus_request(id, payload)?;
            if id == "hdr.region.set" {
                reply["note"] = json!(crate::commands::history::HDR_BEHIND_NOTE);
            }
            serde_json::to_string_pretty(&reply).map(text_reply).map_err(|e| e.to_string())
        }
        "models.list" => {
            let reply = bus_request(crate::commands::models::LIST, json!({}))?;
            serde_json::to_string_pretty(&reply).map(text_reply).map_err(|e| e.to_string())
        }
        "models.download.run" => {
            let id = text("id").ok_or("id is required: the model to download (see models_list).")?;
            let reply = bus_request(crate::commands::models::DOWNLOAD, json!({ "id": id }))?;
            if reply.get("already").and_then(Value::as_bool).unwrap_or(false) {
                return Ok(text_reply(format!("The {id} model is already installed. Nothing to download.")));
            }
            Ok(text_reply(format!(
                "Started downloading the {id} model ({:.0} MB; task {}, shown in the Tasks panel, cancellable). It is checked against its sha256 before it is kept. models_list says when it is installed.",
                reply.get("bytes").and_then(Value::as_u64).unwrap_or(0) as f64 / 1e6,
                reply.get("task").and_then(Value::as_u64).unwrap_or(0)
            )))
        }
        "develop.hue.get" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let one = strings("filenames");
            let filename = text("filename").or(if one.len() == 1 { Some(one[0].as_str()) } else { None }).ok_or("filename is required (one photo; a filenames list of one is fine).")?;
            let file = frame_file(&dir, filename).ok_or_else(|| format!("Not found in this collection: {filename}. Use frame_list."))?;
            let coord = |k: &str| args.and_then(|a| a.get(k)).and_then(Value::as_f64).ok_or(format!("{k} is required: a long-edge proportion (the photo's long side is 1.0; x across, y down, from the top-left)."));
            // #935: with mask (a mask id of the photo) the answer is the histogram of the colours that mask selects; no spot is needed, and a box narrows it
            if let Some(mask) = text("mask") {
                let boxed = ["x", "y", "x2", "y2"].iter().any(|k| args.and_then(|a| a.get(k)).is_some());
                let rect = if boxed {
                    let (a, b) = agent_spot(&ctx.catalog, &file.to_string_lossy(), coord("x")?, coord("y")?)?;
                    let (c, d) = agent_spot(&ctx.catalog, &file.to_string_lossy(), coord("x2")?, coord("y2")?)?;
                    [a as f32, b as f32, c as f32, d as f32]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                };
                let (bins, used, of) = crate::export::develop_hue_histogram(&ctx.catalog, &file.to_string_lossy(), rect, Some(mask), &call_cancel()).map_err(|f| f.message())?;
                let what = format!("the mask '{mask}' of {filename}{}", if boxed { ", inside the box given" } else { "" });
                return Ok(text_reply(hue_histogram_text(&what, &bins, used, of)));
            }
            let (fx, fy) = agent_spot(&ctx.catalog, &file.to_string_lossy(), coord("x")?, coord("y")?)?;
            let at = place_text(&ctx.catalog, &file.to_string_lossy(), fx, fy);
            // #935: with x2 and y2 the answer is the colours in the box (x, y)-(x2, y2): a hue by saturation histogram
            if args.and_then(|a| a.get("x2")).is_some() || args.and_then(|a| a.get("y2")).is_some() {
                let (fx2, fy2) = agent_spot(&ctx.catalog, &file.to_string_lossy(), coord("x2")?, coord("y2")?)?;
                let at2 = place_text(&ctx.catalog, &file.to_string_lossy(), fx2, fy2);
                let (bins, used, of) = crate::export::develop_hue_histogram(&ctx.catalog, &file.to_string_lossy(), [fx as f32, fy as f32, fx2 as f32, fy2 as f32], None, &call_cancel()).map_err(|f| f.message())?;
                let names = ["red", "orange", "yellow", "yellow-green", "green", "spring green", "cyan", "azure", "blue", "violet", "magenta", "rose"];
                let mut out = format!("Colours in the box {at} to {at2} of {filename}, as a hue range mask reads them (the photo's own White Balance and Exposure on; {used} of {of} pixels counted, blown and black ones left out). Rows are hue bins of 30 degrees centred on 0, 30, 60 ...; columns are saturation 0-25%, 25-50%, 50-75%, 75-100%.
");
                for (i, row) in bins.iter().enumerate() {
                    if row.iter().sum::<u32>() > 0 {
                        out.push_str(&format!("{:>3} deg {:<13} {:>7} {:>7} {:>7} {:>7}
", i * 30, names[i], row[0], row[1], row[2], row[3]));
                    }
                }
                return Ok(text_reply(out));
            }
            let (fx, fy) = to_view(&ctx.catalog, &file.to_string_lossy(), fx, fy, "That spot")?;
            let reply = bus_request("develop.hue.get", json!({ "path": file.to_string_lossy(), "x": fx, "y": fy }))?;
            let num = |k: &str| reply.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            Ok(text_reply(format!(
                "At {at} of {filename} the hue is {:.1} degrees, saturation {:.0}%. A hue range centred on {:.1} (kind hue in develop_set `masks`, with a width of 20 to 40) selects that colour. Nothing was changed.",
                num("hue"),
                num("saturation"),
                num("hue")
            )))
        }
        "develop.mask.add" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let file = text("filename").ok_or("filename is required: the photo to make the mask of (see frame_list).")?;
            let group = text("group").ok_or("group is required: sky, plants, person, water, building, ground or subject, or a face part: lips, teeth, eyes, irises or face_skin.")?;
            let source = frame_file(&dir, file).ok_or_else(|| format!("Not found in this collection: {file}. Use frame_list."))?;
            let reply = bus_request(
                crate::commands::mask::ADD,
                json!({ "path": source.to_string_lossy(), "group": group, "name": text("name"), "face": args.and_then(|a| a.get("face")).cloned(), "actor": Actor::Assistant }),
            )?;
            if let Some(getting) = reply.get("getting").and_then(Value::as_str) {
                return Ok(text_reply(on_its_way(getting)));
            }
            let task = reply.get("task").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(format!(
                "Started making the {group} mask of {file} (task {task}, shown in the Tasks panel; a few seconds). The model runs once and its selection is stored with the edit; when it finishes the mask is added to the photo's masks as ONE undoable step in the library history (history_undo, no scope). Check develop_get for the new mask (it adjusts nothing yet: set its local sliders with develop_set `masks`). If the photo is open in Develop it updates by itself."
            )))
        }
        "develop.mask.sky.set" => {
            // #1074/#1076: the page's row, run for an agent: the same command, its choices by the photo's collection and filename
            let mask = text("mask").ok_or("mask is required: the id of the Sky mask in the photo's edit (see develop_get).")?;
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let file = text("filename").ok_or("filename is required: the photo whose Sky mask to change (see frame_list).")?;
            let source = frame_file(&dir, file).ok_or_else(|| format!("Not found in this collection: {file}. Use frame_list."))?;
            let mut payload = json!({ "path": source.to_string_lossy(), "mask": mask, "actor": Actor::Assistant });
            if let Some(m) = text("mode") {
                payload["mode"] = json!(m);
            }
            if let Some(p) = args.and_then(|a| a.get("precise")).and_then(Value::as_bool) {
                payload["precise"] = json!(p);
            }
            let reply = bus_request(crate::commands::mask::SKY, payload)?;
            if reply.get("unchanged").and_then(Value::as_bool) == Some(true) {
                return Ok(text_reply(format!("Nothing to change: the Sky mask {mask} of {file} already has those choices.")));
            }
            if let Some(getting) = reply.get("getting").and_then(Value::as_str) {
                return Ok(text_reply(on_its_way(getting)));
            }
            let task = reply.get("task").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(format!("Started changing the Sky mask {mask} of {file} (task {task}, shown in the Tasks panel). When it finishes it is ONE undo step of the photo's edit (history_undo).")))
        }
        "develop.remove.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let file = text("filename").ok_or("filename is required: the photo to remove spots from (see frame_list).")?;
            let source = frame_file(&dir, file).ok_or_else(|| format!("Not found in this collection: {file}. Use frame_list."))?;
            // said now, not by a job that fails later: a spot stored with no model to fill it would sit unfilled
            crate::fills_job::availability_for(args.and_then(|a| a.get("spots")), &storylight_library::subjects::model_dirs())?;
            let mut spots = args.and_then(|a| a.get("spots")).cloned().ok_or("spots is required: a list of circles and brush strokes (an empty list with mode set takes them all away).")?;
            if let Value::Array(list) = &mut spots {
                if !list.is_empty() {
                    let frame = photo_frame(&ctx.catalog, &source.to_string_lossy()).ok_or_else(|| format!("The size of {file} is not known yet, so places cannot be set on it (open the collection once)."))?;
                    crate::units::spots_agent_to_stored(list, frame)?;
                }
            }
            let mut payload = json!({ "path": source.to_string_lossy(), "spots": spots, "actor": Actor::Assistant });
            if let Some(m) = text("mode") {
                payload["mode"] = json!(m);
            }
            let reply = bus_request(crate::commands::remove::RUN, payload)?;
            let total = reply.get("spots").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(format!(
                "Stored the spots on {file}: {total} in its list now. The fill is made and drawn when the photo is open in the app (a few seconds, the first time the model starts a little longer); history_undo takes this call off as one step."
            )))
        }
        "develop.backdrop.smooth.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is a list of photos in the collection (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "paths": paths, "actor": Actor::Assistant });
            for key in ["strength", "keep_shadows"] {
                if let Some(v) = args.and_then(|a| a.get(key)) {
                    payload[key] = v.clone();
                }
            }
            let reply = bus_request(crate::commands::backdrop::RUN, payload)?;
            if let Some(getting) = reply.get("getting").and_then(Value::as_str) {
                return Ok(text_reply(on_its_way(getting)));
            }
            let task = reply.get("task").and_then(Value::as_u64).unwrap_or(0);
            let strength = reply.get("strength").and_then(Value::as_f64).unwrap_or(crate::commands::backdrop::DEFAULT_STRENGTH);
            Ok(text_reply(format!(
                "Started \"{}\" on {} photo(s) (task {task}, shown in the Tasks panel, cancellable; a few seconds a photo). Each photo gets an ordinary mask of its wall and floor, less the subject and a margin around it, with Smooth at {strength:.0}; its cast shadows, grain and colour stay. When it ends the task's last line says the share of each frame it smoothed and what the mask is made of by class (a room shot shows a lot of bed and table), and every photo is changed as ONE undoable step in the library history (history_undo, no scope). Nothing is changed until then. The mask stays editable: develop_get lists it, develop_set `masks` changes its Smooth, Amount or Invert, the Masks card shows it. If a photo is open in Develop it updates by itself.",
                crate::commands::backdrop::MASK_NAME,
                names.len()
            )))
        }
        "develop.vibe.remove" => {
            let name = text("name").ok_or("name is required: the vibe to delete (see develop_vibe_list).")?;
            let reply = bus_request(crate::commands::vibe::REMOVE, json!({ "name": name }))?;
            let gone = reply.get("deleted").and_then(Value::as_str).unwrap_or(name);
            Ok(text_reply(format!("Deleted the vibe \"{gone}\". No photo or edit was touched.")))
        }
        "develop.artfilter.list" => {
            let reply = bus_request("develop.artfilter.list", json!({}))?;
            let lines: Vec<String> = reply.get("filters").and_then(Value::as_array).into_iter().flatten().map(|f| format!("{} ({}): {}", f["id"].as_str().unwrap_or(""), f["name"].as_str().unwrap_or(""), f["words"].as_str().unwrap_or(""))).collect();
            Ok(text_reply(lines.join("\n")))
        }
        "develop.artfilter.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is a list of photos in the collection (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let id = args.and_then(|a| a.get("id")).cloned().ok_or("id is required: a filter's id (develop_artfilter_list), or null for no filter.")?;
            let mut payload = json!({ "paths": paths, "id": id, "actor": Actor::Assistant });
            if let Some(strength) = args.and_then(|a| a.get("strength")).and_then(Value::as_f64) {
                payload["strength"] = json!(strength);
            }
            let reply = bus_request("develop.artfilter.run", payload)?;
            let n = reply.get("changed").and_then(Value::as_u64).unwrap_or(paths.len() as u64);
            Ok(text_reply(format!("Done on {n} photo{}. history_undo takes it back.", if n == 1 { "" } else { "s" })))
        }
        "develop.vibe.list" => {
            let reply = bus_request(crate::commands::vibe::LIST, json!({}))?;
            let mut vibes = reply.get("vibes").and_then(Value::as_array).cloned().unwrap_or_default();
            // a vibe is not tied to a photo, so its places (masks, removals, the crop) have no frame to be long-edge proportions of: they are named, not listed (#1093)
            for v in vibes.iter_mut() {
                let mut hidden: Vec<String> = Vec::new();
                if let Some(settings) = v.get_mut("settings").and_then(Value::as_object_mut) {
                    for k in ["masks", "removals", "crop_left", "crop_top", "crop_right", "crop_bottom"] {
                        if settings.remove(k).is_some() {
                            hidden.push(if k.starts_with("crop_") { "crop".to_string() } else { k.to_string() });
                        }
                    }
                }
                hidden.dedup();
                if !hidden.is_empty() {
                    v["places_not_listed"] = json!(format!("{}: places depend on the photo, so they are not listed here; develop_vibe_run puts them on a photo in that photo's own frame", hidden.join(", ")));
                }
            }
            serde_json::to_string_pretty(&vibes).map(text_reply).map_err(|e| e.to_string())
        }
        "develop.vibe.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let name = text("name").ok_or("name is required: what to call the vibe.")?;
            let file = text("filename").ok_or("filename is required: the photo whose settings to save.")?;
            let source = frame_file(&dir, file).ok_or_else(|| format!("Not found in this collection: {file}. Use frame_list."))?;
            let reply = bus_request(
                crate::commands::vibe::SET,
                json!({ "name": name, "from": source.to_string_lossy(), "groups": strings("groups"), "actor": Actor::Assistant }),
            )?;
            let groups: Vec<String> = reply.get("groups").and_then(Value::as_array).map(|a| a.iter().filter_map(|g| g.as_str().map(str::to_string)).collect()).unwrap_or_default();
            Ok(text_reply(format!(
                "Saved the vibe \"{name}\" from {file}: {} settings of {}{}. Apply it with develop_vibe_run.",
                reply.get("settings").and_then(Value::as_u64).unwrap_or(0),
                groups.join(", "),
                if reply.get("replaced").and_then(Value::as_bool).unwrap_or(false) { " (it replaced a vibe of that name)" } else { "" }
            ) + &match (reply.get("matches_look").and_then(Value::as_bool), reply.get("look_error").and_then(Value::as_str)) {
                (Some(true), _) => " It matches the photo's look when applied, not its slider positions.".to_string(),
                (_, Some(why)) => format!(" The photo's look could not be measured ({why}), so it copies the values."),
                _ => String::new(),
            }))
        }
        "develop.auto.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is a list of photos in the collection (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "paths": paths, "actor": Actor::Assistant });
            if args.and_then(|a| a.get("pooled")).and_then(Value::as_bool).unwrap_or(false) {
                payload["pooled"] = json!(true);
            }
            let dry_run = args.and_then(|a| a.get("dry_run")).and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                payload["dry_run"] = json!(true);
            }
            let reply = bus_request(crate::commands::auto::RUN, payload)?;
            let left = left_alone_names(&reply); // #1143
            if reply.get("not_raw").is_some() && reply.get("photos").and_then(Value::as_u64) == Some(0) {
                return Ok(text_reply(format!("Nothing changed: Auto is for raw photos.{left}")));
            }
            if let Some(task) = reply.get("task").and_then(Value::as_u64) {
                return Ok(text_reply(format!(
                    "Started Auto on {} photos (task {task}, shown in the Tasks panel, cancellable). When it finishes it is ONE undoable step in the library history (history_undo, no scope). Nothing is changed until then.{left}",
                    reply.get("photos").and_then(Value::as_u64).unwrap_or(names.len() as u64)
                )));
            }
            let getting = reply.get("getting").and_then(Value::as_str);
            if let (Some(getting), None) = (getting, reply.get("results")) {
                return Ok(text_reply(on_its_way(getting)));
            }
            let body = serde_json::to_string_pretty(reply.get("results").unwrap_or(&Value::Null)).map_err(|e| e.to_string())?;
            let after = getting.map(|g| format!("\nThe sliders are on; Auto Texture is not yet. {}", on_its_way(g))).unwrap_or_default();
            let done = names.len() - reply["not_raw"].as_array().map_or(0, Vec::len);
            let head = if dry_run {
                format!("Dry run of Auto (nothing was written), {} photo(s). Per photo: the reading (mean log2 of luminance over mid-grey) and the settings it would put:", done)
            } else {
                format!("Ran Auto on {} photo(s). ONE undoable step in the library history (history_undo, no scope). If a photo is open in Develop it repaints by itself. Per photo: the reading and the settings put:", done)
            };
            Ok(text_reply(format!("{head}
{body}{after}{left}")))
        }
        "develop.vibe.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let name = text("name").ok_or("name is required: the vibe (see develop_vibe_list).")?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is a list of photos in the collection (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "name": name, "paths": paths, "actor": Actor::Assistant });
            if let Some(strength) = args.and_then(|a| a.get("strength")).and_then(Value::as_f64) {
                payload["strength"] = json!(strength);
            }
            if args.and_then(|a| a.get("pooled")).and_then(Value::as_bool).unwrap_or(false) {
                payload["pooled"] = json!(true);
            }
            let dry_run = args.and_then(|a| a.get("dry_run")).and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                payload["dry_run"] = json!(true);
            }
            let reply = bus_request(crate::commands::vibe::RUN, payload)?;
            let changed = reply.get("changed").and_then(Value::as_u64).unwrap_or(0);
            if let Some(task) = reply.get("task").and_then(Value::as_u64) {
                return Ok(text_reply(format!(
                    "Started applying the vibe \"{name}\" to {} photos, matching its look (task {task}, shown in the Tasks panel, cancellable; about two seconds a photo). When it finishes it is ONE undoable step in the library history (history_undo, no scope) and the task's end says how many could not fully match. Nothing is changed until then.",
                    reply.get("photos").and_then(Value::as_u64).unwrap_or(names.len() as u64)
                )));
            }
            // A vibe that matches a look (#685) answers per photo: the values it solved and how close it got.
            if let Some(results) = reply.get("results").and_then(Value::as_array) {
                let line = reply.get("line").and_then(Value::as_str).unwrap_or("");
                let head = if dry_run {
                    format!("Dry run of the vibe \"{name}\" (it carries a look; nothing was written): {} photo(s): {line}.", results.len())
                } else {
                    format!("Applied the vibe \"{name}\" to {changed} of {} photo(s): {line}. ONE undoable step in the library history (history_undo, no scope).", names.len())
                };
                let body = serde_json::to_string_pretty(results).map_err(|e| e.to_string())?;
                return Ok(text_reply(format!("{head} Per photo: how it was treated (`how`: matched = it was in the source's light, so Light and Colour were solved to what the source's edit changed; copied = other light, so the saved values were put on it, scaled by the strength; skipped = the result would come out flat (its tonal range a good deal narrower than the source's: `tonal_range_vs_source` under 0.85), so nothing was put on it), the cast gap between its neutral look and the source's that decided it (`cast_gap`), the settings put on it, and for a matched one the residual (mean colour difference from the look; under 5 is a match):\n{body}")));
            }
            Ok(text_reply(if changed == 0 {
                format!("Nothing changed: {} photo(s) already had the vibe \"{name}\"'s settings.", names.len())
            } else {
                format!(
                    "Applied the vibe \"{name}\" to {changed} of {} photo(s). ONE undoable step in the library history (history_undo, no scope). If a photo is open in Develop it repaints by itself.",
                    names.len()
                )
            }))
        }
        "develop.look.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let from_name = text("from_filename").ok_or("from_filename is required: the photo to look like (see frame_list).")?;
            let from = frame_file(&dir, from_name).ok_or_else(|| format!("Not applied: {from_name} (the photo to look like) is not in this collection. Use frame_list."))?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is a list of photos in the collection (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "from": from.to_string_lossy(), "paths": paths, "actor": Actor::Assistant });
            if let Some(strength) = args.and_then(|a| a.get("strength")).and_then(Value::as_f64) {
                payload["strength"] = json!(strength);
            }
            let dry_run = args.and_then(|a| a.get("dry_run")).and_then(Value::as_bool).unwrap_or(false);
            if dry_run {
                payload["dry_run"] = json!(true);
            }
            if let Some(only) = args.and_then(|a| a.get("only")) {
                payload["only"] = only.clone();
            }
            let reply = bus_request(crate::commands::look_match::RUN, payload)?;
            if let Some(task) = reply.get("task").and_then(Value::as_u64) {
                return Ok(text_reply(format!(
                    "Started matching {} photos to the look of {from_name} (task {task}, shown in the Tasks panel, cancellable; about two seconds a photo). When it finishes it is ONE undoable step in the library history (history_undo, no scope) and the task's end says how many could not fully match. Nothing is changed until then.",
                    reply.get("photos").and_then(Value::as_u64).unwrap_or(names.len() as u64)
                )));
            }
            let line = reply.get("line").and_then(Value::as_str).unwrap_or("");
            let results = reply.get("results").and_then(Value::as_array).cloned().unwrap_or_default();
            let body = serde_json::to_string_pretty(&results).map_err(|e| e.to_string())?;
            let head = if dry_run {
                format!("Dry run of matching the look of {from_name} (nothing was written), {} photo(s): {line}.", results.len())
            } else {
                format!("Matched the look of {from_name} on {} photo(s): {line}. ONE undoable step in the library history (history_undo, no scope). If a photo is open in Develop it repaints by itself.", results.len())
            };
            Ok(text_reply(format!("{head} Per photo: the Light and Colour settings put on it and the residual (mean colour difference from the look; under 5 is a match):\n{body}")))
        }
        "develop.rotate.run" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let way = text("direction").filter(|d| ["left", "right"].contains(d)).ok_or("direction is required: \"left\" or \"right\".")?;
            let mut names = strings("filenames");
            names.extend(text("filename").map(str::to_string));
            if names.is_empty() {
                return Err("filename or filenames is required: the photos to rotate (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let reply = bus_request(crate::commands::develop::ROTATE, json!({ "paths": paths, "direction": way, "actor": Actor::Assistant }))?;
            let changed = reply.get("changed").and_then(Value::as_u64).unwrap_or(0);
            Ok(text_reply(format!("Rotated {changed} photo(s) {way}. ONE undoable step in the library history (history_undo, no scope).")))
        }
        "develop.set" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            // Copy and paste (#647): the settings of one photo, by group, onto a list of photos, as one change.
            if let Some(from) = text("copy_from") {
                if args.and_then(|a| a.get("settings")).is_some() {
                    return Err("Pass settings (values) or copy_from (a photo to copy from), not both.".into());
                }
                let names = strings("filenames");
                if names.is_empty() {
                    return Err("copy_from needs filenames: the photos to paste the settings onto (see frame_list).".into());
                }
                let source = frame_file(&dir, from).ok_or_else(|| format!("Not applied: {from} (the photo to copy from) is not in this collection. Use frame_list."))?;
                let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
                if !missing.is_empty() {
                    return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
                }
                let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
                let groups = strings("groups");
                let mode = text("mode").unwrap_or("set");
                let reply = bus_request(
                    crate::commands::develop::TOPIC,
                    json!({ "paths": paths, "from": source.to_string_lossy(), "groups": groups, "mode": mode, "actor": Actor::Assistant }),
                )?;
                let changed = reply.get("changed").and_then(Value::as_u64).unwrap_or(0);
                let chosen: Vec<&str> = crate::commands::develop::GROUPS
                    .iter()
                    .filter(|(n, ..)| if groups.is_empty() { crate::commands::develop::DEFAULT_GROUPS.contains(n) } else { groups.iter().any(|g| g.eq_ignore_ascii_case(n)) })
                    .map(|(_, l, _)| *l)
                    .collect();
                return Ok(text_reply(if changed == 0 {
                    format!("Nothing changed: {} photo(s) already had {from}'s {} settings.", names.len(), chosen.join(", "))
                } else {
                    format!(
                        "Pasted {from}'s {} settings on {changed} of {} photo(s). ONE undoable step in the library history (history_undo, no scope). The groups' settings replace each photo's own. If a photo is open in Develop it repaints by itself.",
                        chosen.join(", "),
                        names.len()
                    )
                }));
            }
            // FLATTEN (#934): the one mask's components baked into one stored raster, then written as the photo's masks like any edit
            let flat_owned: Option<serde_json::Map<String, Value>> = match text("flatten") {
                Some(mask_id) => {
                    let filename = text("filename").ok_or("flatten goes with filename (the one photo whose mask it is).")?;
                    let file = frame_file(&dir, filename).ok_or_else(|| format!("Not found in this collection: {filename}. Use frame_list."))?;
                    let path = file.to_string_lossy().into_owned();
                    let masks = crate::commands::mask::masks_of(&ctx.catalog, &path)?;
                    // the same row the Develop screen's Flatten sends (#1048 3c): the draw off the command lane, the raster's write one lane step
                    let flat = match bus_request(crate::commands::mask::FLATTEN, json!({ "path": path, "masks": masks, "id": mask_id }))? {
                        Value::Array(a) => a,
                        other => return Err(format!("Not flattened: unexpected answer {other}")),
                    };
                    let mut m = serde_json::Map::new();
                    m.insert("masks".into(), Value::Array(flat));
                    Some(m)
                }
                None => None,
            };
            let settings = match &flat_owned {
                Some(m) => m,
                None => args
                    .and_then(|a| a.get("settings"))
                    .and_then(Value::as_object)
                    .filter(|m| !m.is_empty())
                    .ok_or("settings is required: an object of Develop settings, e.g. {\"exposure\": 0.5}.")?,
            };
            let mode = text("mode").unwrap_or("set");
            if !matches!(mode, "set" | "add") {
                return Err(format!("mode is \"set\" or \"add\", not \"{mode}\"."));
            }
            // Several photos: one change, one undo step in the library history, all or nothing.
            if args.and_then(|a| a.get("filenames")).is_some() {
                if text("filename").is_some() {
                    return Err("Pass filename (one photo) or filenames (several), not both.".into());
                }
                let names = strings("filenames");
                if names.is_empty() {
                    return Err("filenames is a list of photos in the collection (see frame_list).".into());
                }
                let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
                if !missing.is_empty() {
                    return Err(format!("Not applied: not found in this collection: {}. Use frame_list.", missing.join(", ")));
                }
                let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
                let before: Vec<_> = paths.iter().map(|p| shown_settings(&ctx.catalog, p, settings)).collect();
                // #935: masks arrive in full-size pixels, and each photo has its own size: the converted masks go to each photo by itself
                let mut shared = settings.clone();
                let mut per_photo = serde_json::Map::new();
                if flat_owned.is_none() && (shared.contains_key("masks") || shared.contains_key("crop_box")) {
                    for p in &paths {
                        let mut own = serde_json::Map::new();
                        for k in ["masks", "crop_box"] {
                            if let Some(v) = shared.get(k) {
                                own.insert(k.into(), v.clone());
                            }
                        }
                        masks_from_interface(&ctx.catalog, p, &mut own)?;
                        per_photo.insert(p.clone(), Value::Object(own));
                    }
                    shared.remove("masks");
                }
                let mut payload = json!({ "paths": paths, "settings": shared, "mode": mode, "actor": Actor::Assistant });
                if !per_photo.is_empty() {
                    payload["per_photo"] = Value::Object(per_photo);
                }
                let reply = bus_request(crate::commands::develop::TOPIC, payload)?;
                let changed = reply.get("changed").and_then(Value::as_u64).unwrap_or(0);
                let keys: Vec<&str> = settings.keys().map(String::as_str).collect();
                let lines: String = names
                    .iter()
                    .zip(&paths)
                    .zip(&before)
                    .filter_map(|((n, p), b)| before_after(n, b, &shown_settings(&ctx.catalog, p, settings)))
                    .collect::<Vec<_>>()
                    .join("
");
                // #935: where each shape landed, in both units, for every photo the masks went to
                let echo: String = if settings.contains_key("masks") {
                    names.iter().zip(&paths).map(|(n, p)| format!("\n{n}:{}", shape_echo(&ctx.catalog, p))).collect()
                } else {
                    String::new()
                };
                return Ok(text_reply(if changed == 0 {
                    format!("Nothing changed: {} photo(s) already had those settings.", names.len())
                } else {
                    format!(
                        "{} {} on {changed} of {} photo(s). ONE undoable step in the library history (history_undo, no scope). If a photo is open in Develop it repaints by itself.
Before -> after:
{lines}{echo}",
                        if mode == "add" { "Added to" } else { "Set" },
                        keys.join(", "),
                        names.len()
                    )
                }));
            }
            if mode == "add" {
                return Err("mode \"add\" works on filenames (a list, even of one photo).".into());
            }
            let filename = text("filename").ok_or("filename (one photo) or filenames (several) is required.")?;
            let file = frame_file(&dir, filename).ok_or_else(|| format!("Not found in this collection: {filename}. Use frame_list."))?;
            let path = file.to_string_lossy().into_owned();
            // The photo's edit as the catalog holds it, with the given settings
            // on top. Both go through the same normalisation Develop uses, so a
            // setting that is not one (or has the wrong type) is named and
            // refused instead of being silently ignored (check_settings).
            // #935: places in the masks arrive in full-size pixels; the edit stores them its own way
            let mut converted = settings.clone();
            if flat_owned.is_none() {
                masks_from_interface(&ctx.catalog, &path, &mut converted)?;
            }
            let settings = &converted;
            crate::commands::develop::check_settings(settings)?;
            let stored: Value = ctx
                .catalog
                .develop_get(&path)
                .ok()
                .flatten()
                .and_then(|(j, _)| serde_json::from_str(&j).ok())
                .unwrap_or(Value::Null);
            let before = crate::commands::develop::normalize(&stored);
            let mut merged = match &stored {
                Value::Object(m) => m.clone(),
                _ => serde_json::Map::new(),
            };
            for (k, v) in settings {
                merged.insert(k.clone(), v.clone());
            }
            let after = crate::commands::develop::normalize(&Value::Object(merged));
            if before == after {
                return Ok(text_reply(format!("{filename} already has those settings; nothing changed.")));
            }
            let shown_before = shown_settings(&ctx.catalog, &path, settings);
            let reply = bus_request(
                crate::commands::develop::TOPIC,
                json!({ "path": path, "before": before, "after": after, "actor": Actor::Assistant }),
            )?;
            let changed = reply.get("changed").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            let line = before_after(filename, &shown_before, &shown_settings(&ctx.catalog, &path, settings)).unwrap_or_default();
            Ok(text_reply(format!(
                "Set {changed} on {filename}. One undoable step in that photo's Develop history (history_undo with collection_id + filename). If the photo is open in Develop it repaints by itself.
Before -> after:
{line}{}",
                if settings.contains_key("masks") { shape_echo(&ctx.catalog, &path) } else { String::new() }
            )))
        }
        "history.undo" | "history.redo" => {
            history_scope(&ctx.catalog, text("scope"), text("collection_id"), text("filename"))
                .and_then(|scope| history_step(&scope, spec.id == "history.redo", args.and_then(|a| a.get("step")).and_then(Value::as_i64)))
        }
        "photo.export.estimate.get" => {
            let dir = collection_dir(&ctx.catalog, text("collection_id").ok_or("collection_id is required (see collection_list).")?)?;
            let names = strings("filenames");
            if names.is_empty() {
                return Err("filenames is required: the photos to estimate for (see frame_list).".into());
            }
            let missing: Vec<&str> = names.iter().filter(|n| frame_file(&dir, n).is_none()).map(String::as_str).collect();
            if !missing.is_empty() {
                return Err(format!("Not found in this collection: {}. Use frame_list.", missing.join(", ")));
            }
            let paths: Vec<String> = names.iter().filter_map(|n| frame_file(&dir, n)).map(|p| p.to_string_lossy().into_owned()).collect();
            let mut payload = json!({ "paths": paths, "actor": Actor::Assistant });
            for k in ["long_edge", "high_quality"] {
                if let Some(v) = args.and_then(|a| a.get(k)) {
                    payload[k] = v.clone();
                }
            }
            json_reply(&bus_request(spec.id, payload)?)
        }
        "develop.colormix.shares.get" => json_reply(&bus_request(spec.id, json!({ "actor": Actor::Assistant }))?),
        "problem.report.run" => {
            let mut payload = json!({ "actor": Actor::Assistant });
            if let Some(path) = text("path") {
                payload["path"] = json!(path);
            }
            let reply = bus_request(spec.id, payload)?;
            let lead = match reply.pointer("/saved/path").and_then(Value::as_str) {
                Some(p) => format!("Saved to {p}. Nothing was sent anywhere."),
                None => "A preview: nothing was written. Give path (a new .zip outside the photos) to save it.".to_string(),
            };
            Ok(prepend_text(json_reply(&reply)?, &format!("{lead}\n")))
        }
        "update.notice.get" => {
            let reply = bus_request(spec.id, json!({ "actor": Actor::Assistant }))?;
            Ok(text_reply(match reply["version"].as_str() {
                Some(v) => format!("Storylight {v} is out: {}. update_notice_close with version {v} hides the notice.", reply["url"].as_str().unwrap_or("")),
                None => "No newer version is waiting to be shown.".to_string(),
            }))
        }
        "update.notice.close" => {
            let version = text("version").ok_or("version is required: the version the notice names (see update_notice_get).")?;
            bus_request(spec.id, json!({ "version": version, "actor": Actor::Assistant }))?;
            Ok(text_reply(format!("The notice for version {version} is hidden. A newer version shows it again.")))
        }
        "app.background.set" => {
            let color = args.and_then(|a| a.get("color")).cloned().ok_or("color is required: #RRGGBB, or null for the app's own colors.")?;
            let reply = bus_request(spec.id, json!({ "color": color, "actor": Actor::Assistant }))?;
            Ok(text_reply(match reply["color"].as_str() {
                Some(c) => format!("The background is {c}."),
                None => "The background is the app's own colors again.".to_string(),
            }))
        }
        // nothing is passed through: an arm is where a tool's ids are resolved and its Locked and argument checks made (#1173)
        other => Err(format!("{other} has no agent tool.")),
    }
}

/// `command_run`: send one command's raw request, as from the assistant. Only
/// commands the registry offers to agents.
fn command_run(args: Option<&Value>) -> Result<Value, String> {
    let id = args.and_then(|a| a.get("id")).and_then(Value::as_str).ok_or("id is required (see command_list).")?;
    let Some(spec) = crate::commands::find(id).filter(|c| c.mcp.is_some()) else {
        return Err(format!("{id} is not a command agents can run (see command_list)."));
    };
    let mut payload = args.and_then(|a| a.get("params")).cloned().unwrap_or_else(|| json!({}));
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("actor".into(), json!(Actor::Assistant));
    }
    json_reply(&bus_request(spec.id, payload)?)
}

fn json_reply(v: &Value) -> Result<Value, String> {
    Ok(text_reply(serde_json::to_string_pretty(v).map_err(|e| e.to_string())?))
}

/// Build the reply to one request, or `None` for a notification (which must
/// never be answered — an id-less message gets no response at all).
pub(crate) fn respond(msg: &Value, ctx: &McpCtx) -> Option<Value> {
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
        "tools/list" => ok(json!({ "tools": listed_tools() })),
        "tools/call" => {
            // A per-photo tool given no ids acts on the photo open in the app (#906): the call is made again with them filled in, the reply led by a
            // sentence naming the photo; with nothing open it is refused in one sentence.
            match fill_current_photo(msg, ctx) {
                Some(Err(m)) => return ok(json!({ "content": [{ "type": "text", "text": m }], "isError": true })),
                Some(Ok((filled, note))) => {
                    let mut reply = respond(&filled, ctx)?;
                    if let Some(content) = reply.pointer_mut("/result/content").and_then(Value::as_array_mut) {
                        content.insert(0, json!({ "type": "text", "text": note }));
                    }
                    return Some(reply);
                }
                None => {}
            }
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

            // Tools that decode images run one at a time across all connected
            // sessions: each can hold a full-size frame or two in memory and a
            // core busy, and several sessions at once would crowd JW's machine
            // (principle 2). Catalog-only tools stay concurrent.
            static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _heavy = if name.is_some_and(is_heavy) {
                // Waiting behind another session's heavy call can be cancelled too (#400).
                let cancel = call_cancel();
                loop {
                    match HEAVY.try_lock() {
                        Ok(g) => break Some(g),
                        Err(std::sync::TryLockError::Poisoned(p)) => break Some(p.into_inner()),
                        Err(std::sync::TryLockError::WouldBlock) if cancel.is_set() => {
                            return ok(json!({ "content": [{ "type": "text", "text": CANCELLED }], "isError": true }));
                        }
                        Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(20)),
                    }
                }
            } else {
                None
            };

            // A Locked collection that is not unlocked in Storylight is closed to every tool that names it, read or write (#707 item 8d): the
            // whole call is refused with one sentence, no partial result. collection_list, screen_get and command_list name nothing.
            if !matches!(name, Some("collection_list" | "screen_get" | "command_list")) {
                if let Some(msg) = crate::privacy::mcp_refusal(&ctx.catalog, &ctx.privacy, args, std::time::Instant::now()).or_else(|| history_step_refusal(ctx, name, args)).or_else(|| merge_refusal(ctx, args)) {
                    return ok(json!({ "content": [{ "type": "text", "text": msg }], "isError": true }));
                }
            }
            // #1029 S4: a call on the photo the cover is up on is a step on its card: announced before the call runs and ticked when it returns (the
            // guard fails it if the call leaves any other way). Nothing is read unless a cover is up; no lock is held, and no wait is added to the call.
            let step = name.and_then(|n| covered_step(ctx, n, args));
            let result = match name {
                Some("screen_get") => {
                    let mut said = current_screen(&ctx.screen);
                    said.push_str(&place_lines(ctx));
                    // A damaged-and-rebuilt catalog the user has not dismissed (#87): said here too, so Claude can tell them.
                    if let Some(note) = ctx.catalog.damage_note().ok().flatten() {
                        said.push_str(&format!("\n\nNote for the user (not yet dismissed): {}", note.text()));
                    }
                    Ok(text_reply(said))
                }
                // #939: the "processing" cover over one photo while the agent works on it (the photo in front when no ids are given, #906)
                Some("processing_start") => match (text("collection_id"), text("filename")) {
                    (Some(cid), Some(file)) => collection_dir(&ctx.catalog, cid).and_then(|dir| {
                        let path = frame_file(&dir, file).ok_or_else(|| format!("Not found in this collection: {file}. Use frame_list."))?;
                        Ok(text_reply(crate::processing::tool_start(ctx.catalog.settings().processing_cover, &path.to_string_lossy(), text("label"))))
                    }),
                    _ => Err("collection_id and filename are required (see collection_list and frame_list); leave both out to cover the photo open in the app.".into()),
                },
                Some("processing_end") => Ok(text_reply(crate::processing::tool_end(ctx.catalog.settings().processing_cover))),
                Some("collection_list") => collection_list(
                    &ctx.catalog,
                    &ctx.privacy,
                    text("place").unwrap_or("all"),
                    int("offset").unwrap_or(0).max(0) as usize,
                    int("limit").unwrap_or(200).clamp(1, 1000) as usize,
                    args.and_then(|a| a.get("show_undecodable")).and_then(Value::as_bool).unwrap_or(false),
                ),
                Some("sheet_list") => match text("collection_id") {
                    Some(id) => sheet_list(&ctx.catalog, id),
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("capture_time_list") => match text("collection_id") {
                    Some(id) => capture_time_list(
                        &ctx.catalog,
                        id,
                        int("limit").unwrap_or(20).clamp(1, 500) as usize,
                    ),
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("sheet_get") => {
                    let mut names = strings("filenames");
                    // a filter (the Filter card's value) is all the frames that pass it, in order, paged by count and offset
                    let filtered = match filter_arg(args, None) {
                        Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                        Ok(None) => false,
                        Ok(Some(f)) => match (text("collection_id"), names.is_empty()) {
                            (Some(id), true) => match collection_dir(&ctx.catalog, id).and_then(|d| filtered_names(&ctx.catalog, &d, &f)) {
                                Ok(n) if n.is_empty() => return ok(json!({ "content": [{ "type": "text", "text": "No frames pass that filter." }], "isError": true })),
                                Ok(n) => {
                                    names = n;
                                    true
                                }
                                Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                            },
                            _ => return ok(json!({ "content": [{ "type": "text", "text": "filter goes with collection_id and no filenames." }], "isError": true })),
                        },
                    };
                    let _ = filtered;
                    let source = match (text("stack_id"), text("collection_id")) {
                        (Some(_), Some(_)) => Err(
                            "Pass stack_id OR collection_id, not both.".to_string(),
                        ),
                        (Some(id), None) => Ok(SheetSource::Stack(id.to_string())),
                        (None, Some(id)) if !names.is_empty() => Ok(SheetSource::Frames {
                            collection_id: id.to_string(),
                            filenames: names,
                        }),
                        (None, Some(id)) => Ok(SheetSource::Sample {
                            collection_id: id.to_string(),
                            stride: int("stride").unwrap_or(0).max(0) as usize,
                        }),
                        (None, None) => Err(
                            "Pass a stack_id (from sheet_list), or a collection_id (from collection_list) with optional filenames or stride."
                                .to_string(),
                        ),
                    };
                    source.and_then(|src| {
                        sheet_get(
                            &ctx.catalog,
                            src,
                            int("tile").unwrap_or(storylight_library::sheet::DEFAULT_TILE as i64).clamp(120, 1024) as u32,
                            int("count").unwrap_or(30).max(1) as usize,
                            int("offset").unwrap_or(0).max(0) as usize,
                            args.and_then(|a| a.get("original")).and_then(Value::as_bool).unwrap_or(false),
                        )
                    })
                }
                Some("photo_search") if text("words").is_some() && text("tag").is_none() && text("caption").is_none() && text("text").is_none() => {
                    photo_search_words(&ctx, text("collection_id"), text("words").unwrap_or_default(), int("limit").unwrap_or(50).clamp(1, 500) as usize)
                }
                Some("photo_search") => match (text("tag"), text("caption"), text("text")) {
                    (tag, caption, words) if tag.is_some() || caption.is_some() || words.is_some() => photo_search_unlocked(
                        &ctx,
                        text("collection_id"),
                        tag,
                        caption,
                        words,
                        int("limit").unwrap_or(50).clamp(1, 500) as usize,
                    ),
                    _ => Err("tag, caption or text is required. caption: words a photo's caption has (any order, part of a word is enough). text: words in a photo's filename, caption or tags. ".to_string() + &"tag is required (camera-fact: wide/tall/wide-angle/telephoto/low-light/long-exposure/action/daylight/night; develop-state: underexposed/overexposed/blown-highlights/crushed-blacks/flat/high-contrast/low-key/high-key/muted/vivid/warm-cast/cool-cast; subject: person/people/face/no-people; expression: smiling/eyes-closed; object: animal/bird/cat/dog/horse/sheep/cow/elephant/bear/zebra/giraffe/bicycle/car/motorbike/aeroplane/train/truck/boat/tie/frisbee/skis/snowboard/sports-ball/kite/skateboard/surfboard/wine-glass/book).".to_string()),
                },
                Some("stack_rank_get") => match text("stack_id") {
                    Some(id) => {
                        with_wait_note(|| stack_rank_get(&ctx.catalog, id, int("limit").unwrap_or(100).clamp(1, 1000) as usize))
                    }
                    None => Err("stack_id is required (see sheet_list).".into()),
                },
                Some("frame_metrics_get") => match text("collection_id") {
                    Some(id) => {
                        let names = match photo_names(args) {
                            Ok(n) => n,
                            Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                        };
                        if names.is_empty() {
                            Err("filename (one frame) or filenames (several) is required.".into())
                        } else {
                            with_wait_note(|| frame_metrics_get(&ctx.catalog, id, &names))
                        }
                    }
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("units_convert") => units_convert_tool(&ctx.catalog, args.unwrap_or(&Value::Null)).map(text_reply),
                Some("histogram_get") => match text("collection_id") {
                    Some(id) => Region::parse(args.and_then(|a| a.get("region"))).and_then(|region| {
                        let names = photo_names(args)?;
                        histogram_get(
                            &ctx.catalog,
                            id,
                            &names,
                            args.and_then(|a| a.get("edited")).and_then(Value::as_bool).unwrap_or(true),
                            int("long_edge").unwrap_or(1024).clamp(256, 4096) as u32,
                            &region,
                        )
                    }),
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("develop_get") => match text("collection_id") {
                    Some(id) => {
                        // #935: filename (one photo) or filenames, like develop_set
                        let names = match photo_names(args) {
                            Ok(n) => n,
                            Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                        };
                        develop_get(&ctx.catalog, id, &names)
                    }
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("frame_analysis_get") => match text("collection_id") {
                    Some(id) => {
                        let names = match photo_names(args) {
                            Ok(n) => n,
                            Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                        };
                        if names.is_empty() {
                            Err("filename (one frame) or filenames (several) is required.".into())
                        } else {
                            with_wait_note(|| frame_analysis_get(&ctx.catalog, id, &names))
                        }
                    }
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("frame_list") => match text("collection_id") {
                    Some(id) => {
                        let sort = text("sort").map(|s| s.trim().to_ascii_lowercase());
                        match sort.as_deref() {
                            None | Some("name" | "time") => match filter_arg(args, text("flag")) {
                                Ok(filter) => frame_list(
                                    &ctx.catalog,
                                    id,
                                    filter,
                                    sort.as_deref() == Some("time"),
                                    int("limit").unwrap_or(200).clamp(1, 5000) as usize,
                                    int("offset").unwrap_or(0).max(0) as usize,
                                    args.and_then(|a| a.get("counts_only")).and_then(Value::as_bool).unwrap_or(false),
                                ),
                                Err(e) => Err(e),
                            },
                            Some(other) => Err(format!("sort is 'name' (the default) or 'time', not '{other}'.")),
                        }
                    }
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("crop_get") => match text("collection_id") {
                    None => Err("collection_id is required (see collection_list).".into()),
                    Some(id) => {
                        // #1093: x and y are long-edge proportions (the photo's long side is 1.0); crop_get / crop_get_many convert them with the photo's size
                        let given = |k: &str| -> Option<f64> { args.and_then(|a| a.get(k)).and_then(|v| v.as_f64()) };
                        let original = args.and_then(|a| a.get("original")).and_then(Value::as_bool).unwrap_or(false);
                        if original && text("mask").is_some() {
                            return ok(json!({ "content": [{ "type": "text", "text": "original has no masks: a mask is part of the edit." }], "isError": true }));
                        }
                        let kind = match parse_crop_kind(text("kind")) {
                            Ok(k) => k,
                            Err(e) => return ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
                        };
                        if args.and_then(|a| a.get("filenames")).is_some() {
                            if text("filename").is_some() {
                                Err("Pass filename (one frame) or filenames (several), not both.".into())
                            } else {
                                crop_get_many(
                                    &ctx.catalog,
                                    id,
                                    &strings("filenames"),
                                    (given("x"), given("y")),
                                    int("size").unwrap_or(512).clamp(64, 1024) as u32,
                                    kind,
                                    original,
                                )
                            }
                        } else {
                            match text("filename") {
                                Some(name) => crop_get(
                                    &ctx.catalog,
                                    id,
                                    name,
                                    (given("x"), given("y")),
                                    int("size").unwrap_or(1024).clamp(64, 1600) as u32,
                                    kind,
                                    text("mask").map(|id| (id, text("overlay") == Some("alpha"))),
                                    original,
                                ),
                                None => Err("filename (one frame, e.g. '_T1A7392.CR3') or filenames (up to 8) is required.".into()),
                            }
                        }
                    }
                },
                Some("frame_render") => match text("collection_id") {
                    Some(id) => {
                        let flag = filter_arg(args, text("flag"));
                        // `long_edges` (several sizes from one develop) wins over `long_edge`.
                        let listed: Vec<u32> = args
                            .and_then(|a| a.get("long_edges"))
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_i64).map(|e| e.clamp(64, 8192) as u32).collect())
                            .unwrap_or_default();
                        let settings: Result<Option<serde_json::Map<String, Value>>, String> = match args.and_then(|a| a.get("settings")) {
                            None | Some(Value::Null) => Ok(None),
                            Some(Value::Object(m)) if !m.is_empty() => crate::commands::develop::check_settings(m).map(|()| Some(m.clone())),
                            Some(_) => Err("settings is an object of Develop settings, e.g. {\"exposure\": 0.5} (the keys develop_set takes).".to_string()),
                        };
                        // #935: mask = one photo's mask id, drawn over it (red, or overlay "alpha"), as crop_get does
                        let mask: Result<Option<(String, bool)>, String> = match text("mask") {
                            None => Ok(None),
                            Some(m) => {
                                let named = photo_names(args).map(|n| n.len()).unwrap_or(0);
                                if named != 1 {
                                    Err("mask goes with ONE photo: give filename (or one name in filenames), not a flag or a list.".to_string())
                                } else {
                                    Ok(Some((m.to_string(), text("overlay") == Some("alpha"))))
                                }
                            }
                        };
                        let dry = settings.as_ref().ok().and_then(|s| s.as_ref()).map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "));
                        let several = !listed.is_empty();
                        let mut edges = if several { listed } else { vec![int("long_edge").unwrap_or(2048).clamp(256, 8192) as u32] };
                        edges.sort_unstable_by(|a, b| b.cmp(a));
                        edges.dedup();
                        if edges.len() > 4 {
                            Err("long_edges is 1 to 4 sizes.".to_string())
                        } else {
                            flag.and_then(|flag| {
                                frame_render(
                                    &ctx.catalog,
                                    id,
                                    RenderRequest {
                                        filenames: match photo_names(args) {
                                            Ok(n) => n,
                                            Err(e) => return Err(e),
                                        },
                                        flag,
                                        exclude: strings("exclude"),
                                        edges,
                                        several,
                                        quality: int("quality").unwrap_or(100).clamp(1, 100) as u8,
                                        max_kb: int("max_kb").filter(|k| *k > 0).map(|k| k.min(u32::MAX as i64) as u32),
                                        out_dir: text("out_dir"),
                                        min_score: args
                                            .and_then(|a| a.get("min_score"))
                                            .and_then(|v| v.as_f64())
                                            .map(|v| v.clamp(0.0, 4.0) as f32),
                                        verbose: args.and_then(|a| a.get("verbose")).and_then(Value::as_bool).unwrap_or(false),
                                        settings: settings?,
                                        mask: mask?,
                                        original: args.and_then(|a| a.get("original")).and_then(Value::as_bool).unwrap_or(false),
                                    },
                                )
                            })
                            .map(|v| match &dry {
                                Some(keys) => prepend_text(v, &format!("Dry run: {keys} on top of each photo's stored edit. Nothing was saved: the catalog, the edit and the history are untouched.\n")),
                                None => v,
                            })
                        }
                    }
                    None => Err("collection_id is required (see collection_list).".into()),
                },
                Some("history_list") => {
                    history_scope(&ctx.catalog, text("scope"), text("collection_id"), text("filename")).and_then(
                        |scope| history_list(&ctx.catalog, &ctx.privacy, &scope, int("limit").unwrap_or(20).clamp(1, 500) as usize),
                    )
                }
                Some("command_list") => serde_json::to_string_pretty(&crate::commands::list())
                    .map(text_reply)
                    .map_err(|e| e.to_string()),
                Some("command_run") => command_run(args),
                Some(tool) if crate::commands::for_tool(tool).is_some() => {
                    agent_call(ctx, crate::commands::for_tool(tool).expect("checked"), args)
                }
                #[cfg(test)]
                Some("zz_wait_for_cancel") => {
                    // Stands in for a long tool: waits until the call is cancelled, or fails the test after 5 s.
                    let cancel = call_cancel();
                    call_progress(1, args.and_then(|a| a.get("total")).and_then(Value::as_u64).unwrap_or(4) as usize);
                    let t = std::time::Instant::now();
                    while !cancel.is_set() && t.elapsed() < std::time::Duration::from_secs(5) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    if cancel.is_set() { Ok(text_reply("stopped by cancel".into())) } else { Err("never cancelled".into()) }
                }
                other => {
                    return err(-32602, format!("Unknown tool: {}", other.unwrap_or("<none>")))
                }
            };
            if let Some(g) = step {
                g.finish(result.as_ref().is_ok_and(|v| v.get("isError") != Some(&json!(true))));
            }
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
/// the running app. Many clients at once: every open Claude session runs its own
/// `storylight-mcp` relay, and each relay holds its connection for the session's
/// whole life, so each connection gets its own thread while the loop goes
/// straight back to accepting.
/// A pipe-creation failure is not fatal: the feature goes dark and we back off.
///
/// The pipe is open to this user and SYSTEM only, and the first instance is made as the first of its name (#394): a name
/// another process already holds is refused (and said so in the log, once) instead of joined. The next instance is made
/// before the connected one is handed off, so the name always has a listener and nobody can take it in a gap.
#[cfg(windows)]
pub fn serve_pipe(ctx: McpCtx) {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::ConnectNamedPipe;
    // Must match crates/mcp-proxy. NT object namespace — not %APPDATA%-redirected.
    const PIPE_NAME: &str = r"\\.\pipe\storylight-mcp";

    crate::applog::sys("MCP pipe server starting");
    let (mut first, mut warned) = (true, false);
    let mut listening: Option<HANDLE> = None;
    loop {
        let handle = match listening.take() {
            Some(h) => h,
            None => match crate::mcp_pipe::create_instance(PIPE_NAME, first) {
                Ok(h) => {
                    (first, warned) = (false, false);
                    h
                }
                Err(e) => {
                    if !warned {
                        warned = true;
                        crate::applog::warn(
                            "sys",
                            &format!("MCP is off: the pipe {PIPE_NAME} could not be made ({e}). If another program already holds that name, close it; trying again every 5 s"),
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    continue;
                }
            },
        };
        // Block until the relay connects. ERROR_PIPE_CONNECTED (a client that
        // raced in) is success, so we ignore the result like the UI pipe does.
        let _ = unsafe { ConnectNamedPipe(handle, None) };
        listening = crate::mcp_pipe::create_instance(PIPE_NAME, false).ok();
        // Own the handle as a std File for line-framed JSON-RPC I/O; dropping it
        // when the client disconnects closes this instance.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0 as _) };
        let conn_ctx = ctx.clone();
        let spawned = crate::spawn::spawn_named("mcp-conn", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || serve_conn(file, &conn_ctx));
        if let Err(e) = spawned {
            crate::applog::warn("sys", &format!("MCP connection thread failed: {e}"));
        }
    }
}

/// Serve one connected client: JSON-RPC, one object per line, until EOF, an oversize line, or the connection has been
/// idle for [`crate::mcp_pipe::IDLE_LIMIT`].
#[cfg(windows)]
fn serve_conn(file: std::fs::File, ctx: &McpCtx) {
    serve_conn_idle(file, ctx, crate::mcp_pipe::IDLE_LIMIT);
}

/// [`serve_conn`] with its own idle limit (a test uses a short one).
#[cfg(windows)]
fn serve_conn_idle(file: std::fs::File, ctx: &McpCtx, limit: std::time::Duration) {
    let writer = match file.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let idle = Arc::new(crate::mcp_pipe::Idle::new());
    // The reader never waits inside a read (see PipeReader): a reply written from a call thread is not held up by it.
    let reader = std::io::BufReader::new(crate::mcp_pipe::PipeReader::new(&file, Some((&idle, limit))));
    serve_lines_watched(reader, writer, ctx, &idle);
}

/// One reply, as one line, under the writer's lock (calls running side by side answer in whatever order they
/// finish). False when the client is gone.
fn write_line<W: Write>(writer: &std::sync::Mutex<W>, reply: &Value) -> bool {
    let mut line = reply.to_string();
    line.push('\n');
    let mut w = writer.lock().unwrap_or_else(|p| p.into_inner());
    w.write_all(line.as_bytes()).is_ok() && w.flush().is_ok()
}

/// The line loop of [`serve_conn`], over any reader and writer (a test hands in its own).
///
/// A tool call runs on a thread of its own so this loop keeps reading: a `notifications/cancelled` for it
/// sets the call's [`storylight_pipeline::CancelFlag`], which the long tools check between tiles and frames
/// (#400). Everything else is answered in place, as before. A relay that sends one request and waits for its
/// reply sees no difference, and one that never cancels never sends the line: the cancel is additive on both
/// sides (an older app reads the line after the call and ignores it as an unknown notification). When the
/// client goes, every call still running is cancelled.
fn serve_lines(reader: impl std::io::BufRead, writer: impl Write + Send + 'static, ctx: &McpCtx) {
    serve_lines_watched(reader, writer, ctx, &Arc::new(crate::mcp_pipe::Idle::new()));
}

/// [`serve_lines`] that tells `idle` what the client is doing (a line arrived, a call started or ended). A line longer than
/// [`crate::mcp_pipe::MAX_LINE`] ends the connection (#394).
fn serve_lines_watched(reader: impl std::io::BufRead, writer: impl Write + Send + 'static, ctx: &McpCtx, idle: &Arc<crate::mcp_pipe::Idle>) {
    use std::sync::{Arc, Mutex};
    let writer = Arc::new(Mutex::new(writer));
    let conn = crate::mcp_calls::new_conn(); // #985: this connection's calls are the assistant's outstanding ones, until they end or it closes
    let running: Arc<Mutex<std::collections::HashMap<String, storylight_pipeline::CancelFlag>>> = Default::default();
    let mut warned_no_id = false;
    for line in crate::mcp_pipe::capped_lines(reader, crate::mcp_pipe::MAX_LINE) {
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                match e.kind() {
                    std::io::ErrorKind::InvalidData => crate::applog::warn("sys", &format!("MCP: a client was dropped: {e}")),
                    std::io::ErrorKind::TimedOut => crate::applog::sys(&format!("MCP: closed a connection that was {e}")),
                    _ => {}
                }
                break;
            }
        };
        idle.touch();
        if line.trim().is_empty() {
            continue;
        }
        let msg = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => msg,
            Err(_) => {
                let parse_error = json!({"jsonrpc":"2.0","id":Value::Null,"error":{"code":-32700,"message":"Parse error"}});
                if !write_line(&writer, &parse_error) {
                    break;
                }
                continue;
            }
        };
        if msg.get("method").and_then(Value::as_str) == Some("notifications/cancelled") {
            // The spec requires the id: a line without one is stray or malformed and cancels nothing.
            match msg.pointer("/params/requestId").filter(|i| !i.is_null()).map(Value::to_string) {
                Some(id) => {
                    if let Some(flag) = running.lock().unwrap_or_else(|p| p.into_inner()).get(&id) {
                        flag.set();
                    }
                }
                None if !warned_no_id => {
                    warned_no_id = true;
                    crate::applog::warn("sys", "MCP: a notifications/cancelled without a requestId was ignored");
                }
                None => {}
            }
            continue;
        }
        let is_call = msg.get("method").and_then(Value::as_str) == Some("tools/call");
        let id_key = msg.get("id").filter(|i| !i.is_null()).map(Value::to_string);
        match (is_call, id_key) {
            (true, Some(key)) => {
                let flag = storylight_pipeline::CancelFlag::default();
                running.lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone(), flag.clone());
                // A call that decodes pictures shows in the Tasks panel while it runs, with its progress, and the
                // panel's Cancel stops it like the client's does.
                let tool = msg.pointer("/params/name").and_then(Value::as_str).filter(|n| shows_in_panel(n)).map(str::to_string);
                let task = tool.as_ref().map(|name| {
                    let task = crate::tasks::Active::start(&crate::tasks::Spec {
                        kind: "mcp",
                        label: format!("Claude: {name}"),
                        resource: crate::tasks::Resource::GpuDecode,
                        class: crate::tasks::Class::Action,
                        total: 0,
                        writes_disk: false,
                    });
                    crate::tasks::register_cancel(task.id(), flag.clone());
                    task
                });
                let (writer, running, ctx, idle_call) = (writer.clone(), running.clone(), ctx.clone(), idle.clone());
                // what the call is about, for place 4 (#986 A3-0): in memory, for as long as the call is outstanding
                let subject = crate::mcp_calls::subject_of(msg.pointer("/params/arguments").unwrap_or(&Value::Null), &|id| collection_dir(&ctx.catalog, id).ok());
                let named = subject != crate::mcp_calls::Subject::none();
                let outstanding = crate::mcp_calls::begin_with(conn, subject);
                if named {
                    crate::work::assistant_calls_changed(); // its photos are place 4 now (#986 A3-1; a no-op with the switch off)
                }
                idle.call_started();
                let spawned = crate::spawn::spawn_named("mcp-call", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
                    let reply = respond_cancellable(&msg, &ctx, &flag, task.as_ref().map(|t| t.id()));
                    running.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
                    if let Some(task) = task {
                        let failed = reply.as_ref().is_some_and(|r| r.pointer("/result/isError") == Some(&json!(true)));
                        match (failed, flag.is_set()) {
                            (true, true) => task.fail("cancelled"),
                            (true, false) => task.fail("failed"),
                            _ => task.finish(if flag.is_set() { "cancelled" } else { "done" }),
                        }
                    }
                    if let Some(reply) = reply {
                        let mut line = reply.to_string();
                        line.push('\n');
                        let mut w = writer.lock().unwrap_or_else(|p| p.into_inner());
                        let _ = w.write_all(line.as_bytes()).and_then(|_| w.flush());
                    }
                    idle_call.call_ended();
                    drop(outstanding);
                    if named {
                        crate::work::assistant_calls_changed();
                    }
                });
                if let Err(e) = spawned {
                    idle.call_ended();
                    crate::applog::warn("sys", &format!("MCP call thread failed: {e}"));
                }
            }
            _ => {
                if let Some(reply) = respond(&msg, ctx) {
                    // A broken pipe means the relay (or app) is gone; drop the client and go back to accepting.
                    if !write_line(&writer, &reply) {
                        break;
                    }
                }
            }
        }
    }
    for flag in running.lock().unwrap_or_else(|p| p.into_inner()).values() {
        flag.set(); // the client is gone: nobody wants what is still running
    }
    crate::mcp_calls::end_conn(conn);
}

/// Non-Windows stub: a Unix port swaps the named pipe for a socket here.
#[cfg(not(windows))]
pub fn serve_pipe(_ctx: McpCtx) {}

#[cfg(test)]
mod tests {
    /// #1048 step 6 (Tech Lead 4331 (e)): the card delete is the person's alone: `command_run` refuses it, however it is asked.
    #[test]
    fn command_run_refuses_the_card_delete() {
        let e = command_run(Some(&json!({ "id": "ingest.card.delete.run", "params": { "key": "k", "shots": [] } }))).unwrap_err();
        assert!(e.contains("not a command agents can run"), "{e}");
    }

    use super::*;

    /// #394: a pipe connection that sends nothing is closed after the idle limit, but not while a call of its own is running.
    #[cfg(windows)]
    #[test]
    fn an_idle_pipe_connection_is_closed_but_not_while_a_call_runs() {
        use std::io::BufRead;
        use std::os::windows::io::FromRawHandle;
        use std::time::Duration;
        use windows::Win32::System::Pipes::ConnectNamedPipe;
        let dir = std::env::temp_dir().join(format!("sl-mcp-idle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let name = format!(r"\\.\pipe\storylight-mcp-test-idle-{}", std::process::id());
        let raw = crate::mcp_pipe::create_instance(&name, true).unwrap().0 as isize;
        let server = std::thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(raw as _);
            let _ = unsafe { ConnectNamedPipe(h, None) };
            let file = unsafe { std::fs::File::from_raw_handle(h.0 as _) };
            serve_conn_idle(file, &ctx, Duration::from_millis(400));
        });
        // The whole exchange runs on a thread so a hang fails the test instead of stalling it.
        let stage = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let at = stage.clone();
        let exchange = std::thread::spawn(move || {
            let mut conn = std::io::BufReader::new(std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap());
            let mut say = |conn: &mut std::io::BufReader<std::fs::File>, line: &str| writeln!(conn.get_mut(), "{line}").map_err(|e| format!("could not write: {e}"));
            let mut hear = |conn: &mut std::io::BufReader<std::fs::File>| {
                let mut l = String::new();
                match conn.read_line(&mut l) {
                    Ok(0) | Err(_) => None,
                    Ok(_) => Some(l),
                }
            };
            say(&mut conn, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)?;
            at.store(1, std::sync::atomic::Ordering::SeqCst);
            if !hear(&mut conn).is_some_and(|l| l.contains(r#""id":1"#)) {
                return Err("a ping was not answered".to_string());
            }
            // A call that waits for its cancel, for longer than the idle limit.
            say(&mut conn, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"zz_wait_for_cancel","arguments":{}}}"#)?;
            at.store(2, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(1200));
            at.store(3, std::sync::atomic::Ordering::SeqCst);
            say(&mut conn, r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}"#).map_err(|e| format!("the connection closed while its call was running ({e})"))?;
            at.store(4, std::sync::atomic::Ordering::SeqCst);
            if !hear(&mut conn).is_some_and(|l| l.contains("stopped by cancel")) {
                return Err("the call was not there to cancel".to_string());
            }
            // Now nothing runs and nothing is sent: the app closes the connection.
            at.store(5, std::sync::atomic::Ordering::SeqCst);
            match hear(&mut conn) {
                None => Ok(()),
                Some(l) => Err(format!("expected the connection to close, got {l}")),
            }
        });
        let t = std::time::Instant::now();
        while !exchange.is_finished() {
            assert!(t.elapsed() < Duration::from_secs(20), "the exchange hung at stage {}", stage.load(std::sync::atomic::Ordering::SeqCst));
            std::thread::sleep(Duration::from_millis(20));
        }
        exchange.join().unwrap().unwrap();
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #393: a relative out_dir is refused, not resolved against the app's working
    /// folder; an absolute one is used as given; none gives a temporary folder.
    #[test]
    fn a_relative_out_dir_is_refused() {
        let msg = export_dir(Some("images")).expect_err("relative");
        assert!(msg.contains("absolute"), "{msg}");
        assert!(export_dir(Some(r".\images")).is_err());
        assert!(export_dir(Some(r"..\album")).is_err());
        assert_eq!(export_dir(Some(r"C:\Users\user\albums\june")).unwrap(), std::path::PathBuf::from(r"C:\Users\user\albums\june"));
        let temp = export_dir(None).unwrap();
        assert!(temp.is_absolute(), "{temp:?}");
        assert!(export_dir(Some("  ")).unwrap().is_absolute(), "blank means the temporary folder");
    }

    /// A screen the app ships is a screen screen_get knows: the dev
    /// tab reports "dev", and an agent asking where JW is must not be told it
    /// is unrecognized.
    #[test]
    fn current_screen_knows_every_tab_the_app_has() {
        for screen in ["welcome", "import", "collections", "develop", "analysis", "hdr", "dev"] {
            let shared: uistate::Shared = Default::default();
            *shared.lock().unwrap() = Some(json!({"screen": screen, "detail": null}).to_string());
            assert_eq!(current_screen(&shared), screen, "{screen}");
        }
        let shared: uistate::Shared = Default::default();
        *shared.lock().unwrap() = Some(json!({"screen": "nowhere", "detail": null}).to_string());
        assert!(current_screen(&shared).contains("unrecognized"));
    }

    /// The part of a stack the user is in comes after the screen word and its detail; no part, no suffix (the first word never changes).
    #[test]
    fn current_screen_names_the_part_of_a_stack_after_the_screen_word() {
        let said = |v: Value| {
            let shared: uistate::Shared = Default::default();
            *shared.lock().unwrap() = Some(v.to_string());
            current_screen(&shared)
        };
        for mode in ["drawer", "preview", "full view", "winnow", "shortlist"] {
            assert_eq!(said(json!({"screen": "stack", "detail": "Hike", "mode": mode})), format!("stack (Hike): {mode}"));
        }
        assert_eq!(said(json!({"screen": "stack", "detail": "Hike", "mode": null})), "stack (Hike)", "an older report with no part");
        assert_eq!(said(json!({"screen": "stack", "detail": "Hike"})), "stack (Hike)", "no mode key at all");
        assert_eq!(said(json!({"screen": "develop", "detail": null, "mode": null})), "develop");
        assert_eq!(said(json!({"screen": "stack", "detail": null, "mode": "preview"})), "stack: preview");
    }

    /// #935: every tool that names photos takes `filename` (one) or `filenames` (several), the same way, and refuses both.
    #[test]
    fn photo_names_take_filename_or_filenames_not_both() {
        assert_eq!(photo_names(Some(&json!({"filename": "a.cr3"}))).unwrap(), vec!["a.cr3"]);
        assert_eq!(photo_names(Some(&json!({"filenames": ["a.cr3", "b.cr3"]}))).unwrap(), vec!["a.cr3", "b.cr3"]);
        assert!(photo_names(Some(&json!({}))).unwrap().is_empty());
        assert!(photo_names(None).unwrap().is_empty());
        let both = photo_names(Some(&json!({"filename": "a.cr3", "filenames": ["b.cr3"]}))).unwrap_err();
        assert!(both.contains("filename") && both.contains("filenames") && both.contains("not both"), "{both}");
    }

    /// #935: the tool list says it too: each of these tools lists both arguments, and none makes `filenames` required.
    #[test]
    fn the_photo_naming_tools_list_filename_and_filenames() {
        let all = listed_tools();
        for name in ["histogram_get", "frame_metrics_get", "frame_analysis_get", "frame_render", "develop_get", "crop_get"] {
            let t = all.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("{name} is not listed"));
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            assert!(props.contains_key("filename") && props.contains_key("filenames"), "{name} takes filename and filenames");
            let required = t["inputSchema"]["required"].as_array().cloned().unwrap_or_default();
            assert!(!required.iter().any(|r| r == "filenames"), "{name} does not require filenames");
        }
    }

    /// #935: develop_hue_get with a mask id: the hue-by-saturation histogram of the colours the mask selects (a box narrows it further); a mask the
    /// photo lacks is refused.
    #[test]
    fn develop_hue_get_reads_the_colours_inside_a_mask() {
        let _own = crate::export::engine_test_lock();
        let root = std::env::temp_dir().join(format!("sl-mcp-huemask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        // left half red, right half green
        image::RgbImage::from_fn(640, 480, |x, _| if x < 320 { image::Rgb([200, 40, 40]) } else { image::Rgb([40, 200, 40]) }).save(coll.join("a.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, _, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let p_a = pathkey::canon(&coll.join("a.png").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&p_a, None, None, None, Some(640), Some(480))).unwrap();
        // a circle on the red half only (stored form: percent, both radii of the height)
        cat.develop_set(&p_a, r#"{"masks":[{"id":"left","name":"Left","components":[{"op":"add","kind":"radial","cx":25.0,"cy":50.0,"rx":30.0,"ry":30.0}]}]}"#).unwrap();
        let (all, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "a.png", "x": 0.0, "y": 0.0, "x2": 1.0, "y2": 0.75}));
        assert!(!e && all.contains("red") && all.contains("green"), "the whole photo has both: {all}");
        let (t, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "a.png", "mask": "left"}));
        assert!(!e, "a mask id needs no spot: {t}");
        assert!(t.contains("red") && !t.contains("green") && t.contains("mask"), "only the red half is inside the mask: {t}");
        let (t, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "a.png", "mask": "ghost"}));
        assert!(e && t.contains("no mask 'ghost'"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1190: a raw whose size was stored as the sensor plane's (before the picture rule) is read again when a tool needs its frame,
    /// though its collection has not been opened since.
    #[test]
    fn a_tool_reads_an_old_raws_picture_size_before_it_places_anything() {
        use rawler::dng::{writer::DngWriter, DngCompression, DNG_VERSION_V1_4};
        use rawler::tags::DngTag;
        let root = std::env::temp_dir().join(format!("sl-mcp-oldsize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        {
            let mut dng = DngWriter::new(std::io::BufWriter::new(std::fs::File::create(coll.join("a.dng")).unwrap()), DNG_VERSION_V1_4).unwrap();
            let mut raw = dng.subframe_on_root(0);
            raw.rgb_image_u16(&vec![1000u16; 68 * 44 * 3], 68, 44, DngCompression::Uncompressed, 1).unwrap();
            raw.ifd_mut().add_tag(DngTag::DefaultCropOrigin, &vec![2u32, 2]);
            raw.ifd_mut().add_tag(DngTag::DefaultCropSize, &vec![60u32, 40]);
            raw.finalize().unwrap();
            dng.close().unwrap();
        }
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let p = pathkey::canon(&coll.join("a.dng").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&p, None, Some(r#"{"multi_exposure":false}"#), None, Some(68), Some(44))).unwrap();
        let f = photo_frame(&cat, &p).expect("a size");
        assert_eq!((f.w, f.h), (60.0, 40.0), "the picture's, not the plane's");
        assert_eq!(cat.dims_under(&coll.to_string_lossy()).unwrap().get(&p), Some(&(60, 40)), "and stored");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #935: frame_render draws a mask over the photo like Develop's overlay (red where it selects), for ONE photo; a mask the photo lacks, or
    /// a mask with several photos, is refused before anything is drawn; the plain render is untouched.
    #[test]
    fn frame_render_draws_a_mask_overlay_when_asked() {
        let _own = crate::export::engine_test_lock();
        let root = std::env::temp_dir().join(format!("sl-mcp-maskrender-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for f in ["a.png", "b.png"] {
            image::RgbImage::from_fn(640, 480, |_, _| image::Rgb([110, 120, 130])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, _, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let p_a = pathkey::canon(&coll.join("a.png").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&p_a, None, None, None, Some(640), Some(480))).unwrap();
        // stored form: percent across / down, both radii of the height (a 192 px circle in the middle of 640 x 480)
        cat.develop_set(&p_a, r#"{"masks":[{"id":"m1","name":"Middle","components":[{"op":"add","kind":"radial","cx":50.0,"cy":50.0,"rx":40.0,"ry":40.0}]}]}"#).unwrap();
        let render = |out: &str, extra: Value| {
            let mut args = json!({"collection_id": cid, "filename": "a.png", "long_edge": 480, "out_dir": root.join(out).to_string_lossy()});
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            call(&ctx, "frame_render", args)
        };
        let (t, e) = render("plain", json!({}));
        assert!(!e, "{t}");
        let (t, e) = render("red", json!({"mask": "m1"}));
        assert!(!e, "{t}");
        let px = |out: &str, x: u32, y: u32| image::open(root.join(out).join("a.jpg")).unwrap().to_rgb8().get_pixel(x, y).0;
        let (plain, red) = (px("plain", 240, 180), px("red", 240, 180));
        assert!(red[0] as i32 - plain[0] as i32 > 25 && red[2] as i32 <= plain[2] as i32 + 5, "inside the mask the picture is red-tinted: {plain:?} -> {red:?}");
        assert_eq!(px("plain", 5, 5), px("red", 5, 5), "outside the mask it is untouched");
        let (t, e) = render("alpha", json!({"mask": "m1", "overlay": "alpha"}));
        assert!(!e, "{t}");
        let (inside, outside) = (px("alpha", 240, 180), px("alpha", 5, 5));
        assert!(inside[0] > 200 && outside[0] < 40, "alpha: white where the mask selects, black elsewhere: {inside:?} {outside:?}");
        // the engine is parked after a masked render: the NEXT plain render must not still show the mask
        let (t, e) = render("after", json!({}));
        assert!(!e, "{t}");
        assert_eq!((px("after", 240, 180), px("after", 5, 5)), (plain, px("plain", 5, 5)), "a plain render after an overlay one is the plain render again");
        let (t, e) = render("nope", json!({"mask": "ghost"}));
        assert!(e && t.contains("no mask 'ghost'"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["a.png", "b.png"], "mask": "m1", "out_dir": root.join("two").to_string_lossy()}));
        assert!(e && t.contains("ONE photo"), "a mask goes with ONE photo: {t}");
        assert!(!root.join("nope").join("a.jpg").exists(), "a refused call writes nothing");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every tool in tools.json reaches a `tools/call` arm: called with no
    /// arguments against an empty catalog it may complain (a tool error), but
    /// it must never get the protocol's "Unknown tool".
    #[test]
    fn every_listed_tool_is_dispatched() {
        let dir = std::env::temp_dir().join(format!("sl-mcp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        for t in listed_tools().as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                              "params":{"name":name,"arguments":{}}});
            let reply = respond(&call, &ctx).expect("a call gets a reply");
            assert!(reply.get("error").is_none(), "{name} is listed but not dispatched: {reply}");
        }
        drop(ctx);
        let _ = std::fs::remove_dir_all(&dir);

        // Run here, not as its own #[test]: the bus is process-global, and the
        // no-argument `history_undo` above must not reach receivers registered below.
        assistant_stack_edits_round_trip_through_history();
    }

    #[test]
    fn command_list_names_every_command_and_command_run_refuses_an_unknown_one() {
        let dir = std::env::temp_dir().join(format!("sl-mcp-cmdlist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let (listing, is_err) = call(&ctx, "command_list", json!({}));
        assert!(!is_err, "{listing}");
        for c in crate::commands::COMMANDS {
            assert!(listing.contains(&format!("\"{}\"", c.id)), "command_list leaves out {}", c.id);
        }
        assert!(listing.contains("photo_flag_set"), "the agent tool is named in the listing");
        let (t, is_err) = call(&ctx, "command_run", json!({"id": "no.such.set"}));
        assert!(is_err, "{t}");
        let (t, is_err) = call(&ctx, "photo_flag_set", json!({"collection_id": "x", "filenames": ["a.jpg"]}));
        assert!(is_err && t.contains("flag is required"), "a flag must be said, not defaulted: {t}");
        drop(ctx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tool's filename reaches only files directly in the collection folder.
    #[test]
    fn frame_file_rejects_anything_but_a_bare_name() {
        let root = std::env::temp_dir().join(format!("sl-mcp-frame-file-{}", std::process::id()));
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        std::fs::write(coll.join("a.cr3"), b"x").unwrap();
        std::fs::write(coll.join("a.xmp"), b"x").unwrap();
        std::fs::write(coll.join("notes.txt"), b"x").unwrap();
        std::fs::write(root.join("outside.cr3"), b"x").unwrap();
        let dir = coll.to_string_lossy().into_owned();

        assert!(frame_file(&dir, "a.cr3").is_some());
        assert!(frame_file(&dir, "missing.cr3").is_none());
        assert!(frame_file(&dir, "a.xmp").is_none() && frame_file(&dir, "notes.txt").is_none(), "a sidecar or a stray file is not a frame (MCP-29)");
        for bad in [r"..\outside.cr3", "../outside.cr3", "..", r"sub\a.cr3", "", r"C:\x.cr3"] {
            assert!(frame_file(&dir, bad).is_none(), "{bad:?} must not resolve");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A reader fed line by line from a channel, and a writer into another: a connection to `serve_lines`
    /// without a pipe.
    struct Wire(std::sync::mpsc::Receiver<Vec<u8>>, Vec<u8>);
    impl std::io::Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.1.is_empty() {
                match self.0.recv() {
                    Ok(b) => self.1 = b,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.1.len());
            buf[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }
    struct Replies(std::sync::mpsc::Sender<Vec<u8>>);
    impl Write for Replies {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let _ = self.0.send(b.to_vec());
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn connection() -> (std::sync::mpsc::Sender<Vec<u8>>, std::sync::mpsc::Receiver<Vec<u8>>, std::thread::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("sl-mcp-serve-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let (to_app, app_in) = std::sync::mpsc::channel::<Vec<u8>>();
        let (from_app, replies) = std::sync::mpsc::channel::<Vec<u8>>();
        let serving = std::thread::spawn(move || serve_lines(std::io::BufReader::new(Wire(app_in, Vec::new())), Replies(from_app), &ctx));
        (to_app, replies, serving)
    }

    fn next_reply(replies: &std::sync::mpsc::Receiver<Vec<u8>>, within: std::time::Duration) -> Option<Value> {
        let mut acc = Vec::new();
        let end = std::time::Instant::now() + within;
        loop {
            let left = end.checked_duration_since(std::time::Instant::now())?;
            acc.extend(replies.recv_timeout(left).ok()?);
            if acc.ends_with(b"
") {
                return serde_json::from_slice(&acc).ok();
            }
        }
    }

    /// #400: a `notifications/cancelled` for a call that is running stops it at its next stop point, and the
    /// call answers (the client may ignore the answer). A cancel for another id leaves it running.
    #[test]
    fn a_cancel_stops_the_call_it_names() {
        let (to_app, replies, serving) = connection();
        let call = |id: i64| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"zz_wait_for_cancel","arguments":{}}});
        let cancel = |id: i64| json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}});
        to_app.send(format!("{}
", call(7)).into_bytes()).unwrap();
        to_app.send(format!("{}
", cancel(99)).into_bytes()).unwrap(); // some other request
        assert!(next_reply(&replies, std::time::Duration::from_millis(300)).is_none(), "a cancel for another id does not stop it");
        let t = std::time::Instant::now();
        to_app.send(format!("{}
", cancel(7)).into_bytes()).unwrap();
        let reply = next_reply(&replies, std::time::Duration::from_secs(3)).expect("the cancelled call answers");
        assert_eq!(reply["id"], 7);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("stopped by cancel"), "{reply}");
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "it stopped at once, not at its own 5 s limit");
        // A cancel that names no id (stray, malformed) cancels nothing.
        let call8 = json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"zz_wait_for_cancel","arguments":{}}});
        to_app.send(format!("{call8}
").into_bytes()).unwrap();
        to_app.send(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{}}
".to_vec()).unwrap();
        to_app.send(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\"}
".to_vec()).unwrap();
        assert!(next_reply(&replies, std::time::Duration::from_millis(300)).is_none(), "a cancel with no id does not stop a running call");
        to_app.send(format!("{}
", cancel(8)).into_bytes()).unwrap();
        assert_eq!(next_reply(&replies, std::time::Duration::from_secs(3)).expect("the named cancel stops it")["id"], 8);
        drop(to_app); // the client goes
        serving.join().unwrap();
    }

    /// #400: a heavy call is a task in the panel while it runs, with its progress, and the panel's Cancel stops
    /// it; it ends when the call does.
    #[test]
    fn a_heavy_call_is_a_task_the_panel_can_cancel() {
        let (to_app, replies, serving) = connection();
        // a total of its own, so this test finds its task among the other tests' that run side by side
        let call = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"zz_wait_for_cancel","arguments":{"total":4141}}});
        to_app.send(format!("{call}
").into_bytes()).unwrap();
        let t = std::time::Instant::now();
        let task = loop {
            if let Some(task) = crate::tasks::list().into_iter().find(|t| t.kind == "mcp" && t.total == 4141 && t.state == "running") {
                break task;
            }
            assert!(t.elapsed() < std::time::Duration::from_secs(3), "the call never showed in the Tasks panel");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!((task.done, task.total), (1, 4141), "it says how far it has got");
        assert!(crate::tasks::cancel(task.id), "the panel's Cancel finds it");
        let reply = next_reply(&replies, std::time::Duration::from_secs(3)).expect("the cancelled call answers");
        assert_eq!(reply["id"], 5);
        let t = std::time::Instant::now();
        while crate::tasks::list().iter().any(|x| x.id == task.id && x.state == "running") {
            assert!(t.elapsed() < std::time::Duration::from_secs(2), "the task ended with the call");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(to_app);
        serving.join().unwrap();
    }

    /// #400: when the client goes while a call is running the call is cancelled, not left to run.
    #[test]
    fn a_call_is_cancelled_when_the_client_goes() {
        let (to_app, replies, serving) = connection();
        to_app.send(format!("{}
", json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zz_wait_for_cancel","arguments":{}}})).into_bytes()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let t = std::time::Instant::now();
        drop(to_app);
        serving.join().unwrap();
        // the reply has nobody to go to, but the call ended promptly instead of running its 5 s
        let reply = next_reply(&replies, std::time::Duration::from_secs(2));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "the call ended with the connection");
        drop(reply);
    }

    /// A relay that sends one request and waits for the reply (every relay before #400) is answered as ever,
    /// and a fast call is not delayed by the machinery.
    #[test]
    fn a_lock_step_client_is_answered_in_order() {
        let (to_app, replies, serving) = connection();
        for id in 1..=3 {
            to_app.send(format!("{}
", json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"screen_get","arguments":{}}})).into_bytes()).unwrap();
            // a deadline for a hang, not a speed claim: a run of the whole bin took 132 s on a machine under 8 copies at once (#827), and 3 s expired
            let reply = next_reply(&replies, std::time::Duration::from_secs(60)).expect("answered");
            assert_eq!(reply["id"], id);
        }
        to_app.send(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}
".to_vec()).unwrap();
        assert_eq!(next_reply(&replies, std::time::Duration::from_secs(60)).unwrap()["id"], 9);
        drop(to_app);
        serving.join().unwrap();
    }

    /// #1173 (JW 2026-12-24: "MCP tools need to work"): five tools were listed and every call of them answered "has no agent tool". EVERY listed
    /// tool is called here, against a small catalog of made-up pictures. The ones that change nothing are called with good arguments and must
    /// answer; the others are called about things that are not there, which proves a handler takes them without changing anything.
    #[test]
    fn every_listed_tool_has_a_handler_and_the_read_only_ones_answer() {
        let _engine = crate::export::engine_test_lock();
        let root = std::env::temp_dir().join(format!("sl-mcp-every-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("photos").join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for (i, f) in ["a.jpg", "b.jpg"].iter().enumerate() {
            image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([x as u8, y as u8, 60 * i as u8])).save(coll.join(f)).unwrap();
        }
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        // a library and an Export folder of the test's own: a tool that synchronizes or exports finds nothing of the machine's
        let mut s = cat.settings();
        s.folders = Some(vec![storylight_ingest::MediaResource::at(pathkey::canon_keep_case(&root.join("photos").to_string_lossy()))]);
        s.export_folder = root.join("out").to_string_lossy().into_owned();
        cat.save_settings(&s).unwrap();
        let coll_path = pathkey::canon_keep_case(&coll.to_string_lossy());
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _lanes = crate::commands::init_on(storylight_bus::bus(), cat.clone());
        struct Settled(String);
        impl Drop for Settled {
            fn drop(&mut self) {
                storylight_bus::bus().wait_idle(std::time::Duration::from_secs(10));
                crate::stacking::wait_idle(&self.0);
            }
        }
        let _settled = Settled(coll_path.clone());
        cat.collection_add(&coll_path, "Shoot", "registered").unwrap();
        cat.photo_add(&["a.jpg", "b.jpg"].map(|f| (format!("{coll_path}/{f}"), 1_700_000_000))).unwrap();
        for f in ["a.jpg", "b.jpg"] {
            cat.transaction(|tx| tx.set_exif(&pathkey::canon(&coll.join(f).to_string_lossy()), None, None, None, Some(300), Some(200))).unwrap();
        }
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (made, e) = call(&ctx, "stack_set", json!({"collection_id": cid, "filenames": ["a.jpg", "b.jpg"]}));
        assert!(!e, "{made}");
        let stack = cat.stacks_with_ids(cat.collection_row_for_uuid(&cid).unwrap().unwrap()).unwrap()[0].0.clone();

        let one = json!({"collection_id": cid, "filename": "a.jpg"});
        let whole = json!({"collection_id": cid});
        // (tool, good arguments, what an expected refusal says: "" = it must answer)
        let read: Vec<(&str, Value, &str)> = vec![
            ("screen_get", json!({}), ""),
            ("collection_list", json!({}), ""),
            ("sheet_list", whole.clone(), ""),
            ("capture_time_list", whole.clone(), ""),
            ("sheet_get", whole.clone(), ""),
            ("crop_get", one.clone(), ""),
            ("photo_search", json!({"text": "a"}), ""),
            ("stack_rank_get", json!({"stack_id": stack}), ""),
            ("histogram_get", one.clone(), ""),
            ("frame_metrics_get", one.clone(), ""),
            ("develop_get", one.clone(), ""),
            ("frame_analysis_get", one.clone(), ""),
            ("frame_list", whole.clone(), ""),
            ("frame_render", json!({"collection_id": cid, "filename": "a.jpg", "long_edge": 256}), ""),
            ("history_list", json!({}), ""),
            ("command_list", json!({}), ""),
            ("units_convert", json!({"from": "long_edge", "to": "pixels", "points": [[0.5, 0.5]], "width": 300, "height": 200}), ""),
            ("models_list", json!({}), ""),
            ("photo_export_estimate_get", json!({"collection_id": cid, "filenames": ["a.jpg"], "long_edge": 100}), ""),
            ("develop_colormix_shares_get", json!({}), "the app is not ready"),
            ("update_notice_get", json!({}), ""),
            ("problem_report_run", json!({}), ""),
            ("develop_hue_get", json!({"collection_id": cid, "filename": "a.jpg", "x": 0.5, "y": 0.3}), ""),
            ("develop_artfilter_list", json!({}), ""),
            ("develop_vibe_list", json!({}), ""),
            ("hdr_mosaic_get", json!({"merge": "no-such"}), "no mosaic"),
        ];

        // no tool that changes nothing is left out of the list above (the Cache is not a change)
        use crate::commands::Store;
        let quiet = |writes: &[Store]| writes.iter().all(|w| matches!(w, Store::Cache));
        let named: std::collections::HashSet<&str> = read.iter().map(|r| r.0).collect();
        for t in crate::commands::mcp_tools::TOOLS.iter().filter(|t| quiet(t.effects.writes)) {
            assert!(named.contains(t.name), "{} changes nothing: add good arguments for it here", t.name);
        }
        for c in crate::commands::COMMANDS.iter().filter(|c| c.mcp.is_some() && quiet(c.effects.writes)) {
            let tool = crate::commands::tool_name(c.id);
            assert!(named.contains(tool.as_str()), "{tool} changes nothing: add good arguments for it here");
        }

        let ask = |name: &str, args: &Value| {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
            respond(&msg, &ctx).unwrap()
        };
        let mut wrong = Vec::new();
        for tool in raw_tools().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let good = read.iter().find(|r| r.0 == name);
            let args = good.map(|g| g.1.clone()).unwrap_or_else(|| {
                let schema = &tool["inputSchema"];
                let mut a = serde_json::Map::new();
                for k in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    let v = match schema["properties"][k]["type"].as_str() {
                        Some("array") => json!(["no-such"]),
                        Some("integer" | "number") => json!(0),
                        Some("boolean") => json!(false),
                        Some("object") => json!({}),
                        _ => json!("no-such"),
                    };
                    a.insert(k.to_string(), v);
                }
                Value::Object(a)
            });
            let reply = ask(name, &args);
            let text = reply.to_string();
            if text.contains("has no agent tool") || text.contains("Unknown tool") {
                wrong.push(format!("{name}: no handler"));
            } else if let Some((_, _, refusal)) = good {
                let failed = reply.get("error").is_some() || reply["result"]["isError"] == json!(true);
                if failed != !refusal.is_empty() || !text.contains(refusal) {
                    wrong.push(format!("{name}: {}", text.chars().take(300).collect::<String>()));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // #1164: a turn of a real photo is made, and one with no way or no photo is refused
        let (t, e) = call(&ctx, "develop_rotate_run", json!({"collection_id": cid, "filenames": ["a.jpg", "b.jpg"], "direction": "right"}));
        assert!(!e && t.contains("Rotated 2 photo(s) right"), "{t}");
        for bad in [json!({"collection_id": cid, "filename": "a.jpg"}), json!({"collection_id": cid, "direction": "left"}), json!({"collection_id": cid, "filename": "../a.jpg", "direction": "left"})] {
            let (t, e) = call(&ctx, "develop_rotate_run", bad.clone());
            assert!(e, "{bad}: {t}");
        }
        // the two notice tools answer in words
        let (t, e) = call(&ctx, "update_notice_get", json!({}));
        assert!(!e && t.contains("No newer version"), "{t}");
        let (t, e) = call(&ctx, "update_notice_close", json!({"version": "9.9.9"}));
        assert!(!e && t.contains("9.9.9"), "{t}");
    }

    /// Call a tool the way the relay does; the reply's text, and whether the
    /// tool flagged it as an error.
    fn call(ctx: &McpCtx, name: &str, args: Value) -> (String, bool) {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        let r = respond(&msg, ctx).unwrap();
        let res = &r["result"];
        (res["content"][0]["text"].as_str().unwrap_or("").to_string(), res["isError"] == json!(true))
    }

    /// #1093: what develop_get returns, develop_set's own conversion takes back to the stored edit as it was (within the 9 decimals the unit is
    /// given in): radial, linear and polygon masks, removals and the crop, on a landscape. The old per-edge unit name is refused with the new one named.
    /// Not byte-identical: places are given to 9 decimals, so the numbers agree within 1e-6 percent, and a get -> set -> get cycle is stable after the first.
    #[test]
    fn develop_get_then_develop_set_leaves_the_stored_edit_as_it_was() {
        let root = std::env::temp_dir().join(format!("sl-mcp-roundtrip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        std::fs::write(coll.join("c.png"), b"x").unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let p = pathkey::canon(&coll.join("c.png").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&p, None, None, None, Some(6000), Some(4000))).unwrap();
        // the stored form (percent): the edit as the app writes it
        cat.develop_set(
            &p,
            r#"{"crop_left":0.1,"crop_top":0.075,"crop_right":0.1,"crop_bottom":0.1,"removals":[{"kind":"circle","cx":0.25,"cy":0.5,"r":0.02}],"masks":[{"id":"a","name":"A","components":[{"op":"add","kind":"radial","cx":30.0,"cy":40.0,"rx":12.5,"ry":12.5,"radial_feather":20},{"op":"add","kind":"linear","x0":10.0,"y0":20.0,"x1":60.0,"y1":70.0},{"op":"add","kind":"polygon","points":[[10.0,10.0],[50.0,10.0],[50.0,50.0]],"polygon_feather":5.0}]}]}"#,
        )
        .unwrap();
        let before: Value = serde_json::from_str(&cat.develop_get(&p).unwrap().unwrap().0).unwrap();
        let got = develop_get(&cat, &cid, &["c.png".to_string()]).unwrap();
        let got: Value = serde_json::from_str(got["content"][0]["text"].as_str().unwrap()).unwrap();
        let s = &got["photos"][0]["settings"];
        assert!(s.get("crop_left").is_none() && s["crop_box"].is_array(), "the crop is one box: {s}");
        let c0 = &s["masks"][0]["components"][0];
        assert!((c0["rx"].as_f64().unwrap() - c0["ry"].as_f64().unwrap()).abs() < 1e-9, "a circle is rx = ry in the agent's unit: {c0}");
        // what develop_set does with what it is given
        let mut back = serde_json::Map::new();
        for k in ["masks", "removals", "crop_box"] {
            back.insert(k.into(), s[k].clone());
        }
        masks_from_interface(&cat, &p, &mut back).unwrap();
        fn same(a: &Value, b: &Value, at: &str) {
            match (a, b) {
                (Value::Number(x), Value::Number(y)) => assert!((x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-6, "{at}: {a} vs {b}"),
                (Value::Array(x), Value::Array(y)) => {
                    assert_eq!(x.len(), y.len(), "{at}");
                    x.iter().zip(y).enumerate().for_each(|(i, (a, b))| same(a, b, &format!("{at}[{i}]")));
                }
                (Value::Object(x), Value::Object(y)) => {
                    // the stored edit is what was written; develop_get adds each setting's default, so every key written must come back the same
                    x.iter().for_each(|(k, a)| same(a, y.get(k).unwrap_or_else(|| panic!("{at}.{k} did not come back")), &format!("{at}.{k}")));
                }
                _ => assert_eq!(a, b, "{at}"),
            }
        }
        for k in ["masks", "removals", "crop_left", "crop_top", "crop_right", "crop_bottom"] {
            same(&before[k], &back[k], k);
        }
        let (t, e) = call(&ctx, "units_convert", json!({"collection_id": cid, "filename": "c.png", "from": "fractions", "to": "pixels", "points": [[0.5, 0.5]]}));
        assert!(e && t.contains("places are long-edge proportions") && t.contains("long-edge"), "{t}");
        let (t, e) = call(&ctx, "units_convert", json!({"collection_id": cid, "filename": "c.png", "from": "long-edge", "to": "pixels", "points": [[0.5, 1.0 / 3.0]]}));
        assert!(!e && t.contains("3000") && t.contains("2000"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1093: ONE unit for every place an agent gives or gets. Every tool's input schema is walked: a property that looks like a place (cx cy rx ry
    /// x y x0 y0 x1 y1 x2 y2 w h width height left top right bottom points box rects sizes, crop_*) may only be on a tool that takes it through
    /// units.rs, and says the unit once, in the same words. The list may only GROW with a tool that converts through units.rs; a tool that adds a
    /// place property without being listed fails here, which is the point. No description keeps the old per-edge words.
    #[test]
    fn every_place_an_agent_gives_goes_through_units_rs_and_says_the_unit() {
        // (tool, property): each of these converts through crate::units (agent_spot, units::*) before it reaches the core
        const THROUGH_UNITS: &[(&str, &str)] = &[
            ("crop_get", "x"),
            ("crop_get", "y"),
            ("develop_hue_get", "x"),
            ("develop_hue_get", "y"),
            ("develop_hue_get", "x2"),
            ("develop_hue_get", "y2"),
            ("develop_wb_eyedropper_run", "x"),
            ("develop_wb_eyedropper_run", "y"),
            ("develop_remove_run", "spots"),
            ("develop_wb_match_run", "spots"),
            ("develop_wb_match_run", "x"),
            ("develop_wb_match_run", "y"),
            ("histogram_get", "region.box"),
            ("units_convert", "box"),
            ("units_convert", "crop"),
            ("units_convert", "height"),
            ("units_convert", "points"),
            ("units_convert", "rects"),
            ("units_convert", "sizes"),
            ("units_convert", "width"),
        ];
        fn place_like(k: &str) -> bool {
            matches!(k, "cx" | "cy" | "rx" | "ry" | "x" | "y" | "x0" | "y0" | "x1" | "y1" | "x2" | "y2" | "w" | "h" | "width" | "height" | "left" | "top" | "right" | "bottom" | "points" | "box" | "rects" | "sizes" | "spots")
                || k.starts_with("crop")
                || k.ends_with("_box")
        }
        fn walk(tool: &str, schema: &Value, path: &str, found: &mut Vec<(String, String)>) {
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (k, v) in props {
                    if place_like(k) {
                        found.push((tool.to_string(), format!("{path}{k}")));
                    }
                    walk(tool, v, &format!("{path}{k}."), found);
                }
            }
            if let Some(items) = schema.get("items") {
                walk(tool, items, path, found);
            }
        }
        let listed = listed_tools();
        let mut found: Vec<(String, String)> = Vec::new();
        for t in listed.as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            walk(name, &t["inputSchema"], "", &mut found);
            let d = t["description"].as_str().unwrap_or("").to_lowercase();
            assert!(!d.contains("per-edge") && !d.contains("per edge") && !d.contains("fractions of its width"), "{name} still says the old unit: {d}");
        }
        let allowed: Vec<(String, String)> = THROUGH_UNITS.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let stray: Vec<&(String, String)> = found.iter().filter(|f| !allowed.contains(f)).collect();
        assert!(stray.is_empty(), "these tools take a place that does not go through units.rs (add the conversion, then list it): {stray:?}");
        for (tool, prop) in &allowed {
            let t = listed.as_array().unwrap().iter().find(|t| t["name"] == tool.as_str());
            let Some(t) = t else { continue }; // a tool that is only a command (not listed on its own) is checked by its own tests
            let text = serde_json::to_string(&t["inputSchema"]).unwrap().to_lowercase() + &t["description"].as_str().unwrap_or("").to_lowercase();
            assert!(found.contains(&(tool.clone(), prop.clone())) || text.contains(prop.as_str()), "{tool}.{prop} is listed but not in its schema");
            assert!(text.contains("long-edge") || tool == "units_convert", "{tool} takes places but never says the unit (long-edge proportions)");
        }
    }

    /// An agent names a place on the uncropped photo; the white-balance readers take the view Develop shows.
    #[test]
    fn a_spot_on_a_cropped_photo_is_read_where_the_view_has_it() {
        let dir = std::env::temp_dir().join(format!("sl-mcp-viewspot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0;
        let p = "c:/shoot/viewspot.cr3";
        cat.photo_add(&[(p.into(), 1)]).unwrap();
        cat.transaction(|tx| tx.set_exif(p, None, None, None, Some(3000), Some(2000))).unwrap();
        assert_eq!(view_spot(&cat, p, 0.75, 0.5).unwrap(), (0.75, 0.75));
        cat.develop_set(p, r#"{"crop_left":0.5}"#).unwrap();
        let (x, y) = view_spot(&cat, p, 0.75, 0.5).unwrap();
        assert!((x - 0.5).abs() < 1e-6 && (y - 0.75).abs() < 1e-6, "({x}, {y})");
        assert!(view_spot(&cat, p, 0.25, 0.5).unwrap_err().contains("outside the crop"));
        let back = view_to_long(&cat, p, 0.5, 0.75).unwrap();
        assert!((back[0] - 0.75).abs() < 1e-6 && (back[1] - 0.5).abs() < 1e-6, "{back:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 640x480 picture, grey with a red square centred on pixel (480, 120): long-edge (0.75, 0.1875). `edits` gives each frame's stored edit.
    fn red_square_collection(tag: &str, edits: &[(&str, &str)]) -> (std::path::PathBuf, Arc<Catalog>, String) {
        let root = std::env::temp_dir().join(format!("sl-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        for (name, edit) in edits {
            image::RgbImage::from_fn(640, 480, |x, y| if (440..520).contains(&x) && (80..160).contains(&y) { image::Rgb([200, 30, 30]) } else { image::Rgb([120, 120, 120]) })
                .save(coll.join(name))
                .unwrap();
            let p = pathkey::canon(&coll.join(name).to_string_lossy());
            cat.transaction(|tx| tx.set_exif(&p, None, None, None, Some(640), Some(480))).unwrap();
            cat.develop_set(&p, edit).unwrap();
        }
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        (root, cat, cid)
    }

    /// The middle pixel of a `crop_get` reply's picture, and its text.
    fn crop_middle(reply: &Value) -> ([u8; 3], String) {
        use base64::Engine;
        let jpeg = base64::engine::general_purpose::STANDARD.decode(reply["content"][1]["data"].as_str().unwrap()).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        (img.get_pixel(img.width() / 2, img.height() / 2).0, reply["content"][0]["text"].as_str().unwrap().to_string())
    }

    /// crop_get takes its x/y on the uncropped photo, so a crop or a quarter turn must not move what it shows,
    /// and the box it reports is in the same unit.
    #[test]
    fn crop_get_shows_the_named_spot_on_a_cropped_or_turned_photo() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("crop_get_shows_the_named_spot_on_a_cropped_or_turned_photo") {
            return;
        }
        let edits = [("a.png", r#"{}"#), ("b.png", r#"{"crop_left":0.5}"#), ("c.png", r#"{"rotate_quarters":1}"#)];
        let (root, cat, cid) = red_square_collection("cropspot", &edits);
        for (name, _) in edits {
            let reply = crop_get(&cat, &cid, name, (Some(0.75), Some(0.1875)), 64, crate::rendered::ThumbKind::Generated, None, false).unwrap();
            let (px, text) = crop_middle(&reply);
            assert!(px[0] > 150 && px[1] < 90, "{name}: the red square is at the named spot, got {px:?}: {text}");
            assert!(text.contains("x 0.700000 to 0.800000"), "{name}: the box is named on the uncropped photo: {text}");
        }
        let outside = crop_get(&cat, &cid, "b.png", (Some(0.2), Some(0.2)), 64, crate::rendered::ThumbKind::Generated, None, false).unwrap_err();
        assert!(outside.contains("outside the crop"), "{outside}");
        let names: Vec<String> = edits.iter().map(|(n, _)| n.to_string()).collect();
        let many = crop_get_many(&cat, &cid, &names, (Some(0.75), Some(0.1875)), 64, crate::rendered::ThumbKind::Generated, false).unwrap();
        let text = many["content"][0]["text"].as_str().unwrap();
        assert_eq!(text.matches("x 0.700000 to 0.800000").count(), 3, "each frame is cut at the same place of its picture: {text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1191: crop_box works on a turned photo: what develop_get shows can be sent back, a new box selects the place named (on the upright,
    /// uncropped photo), and the settings list names no setting that is refused.
    #[test]
    fn crop_box_maps_through_the_quarter_turns() {
        let (root, cat, cid) = red_square_collection("boxturn", &[
            ("a.png", r#"{"rotate_quarters":1,"crop_left":0.25,"crop_top":0.125,"crop_right":0.125,"crop_bottom":0.25}"#),
            ("b.png", r#"{"rotate_quarters":2,"crop_left":0.25,"crop_top":0.125,"crop_right":0.125,"crop_bottom":0.25}"#),
            ("c.png", r#"{"rotate_quarters":3,"crop_left":0.25,"crop_top":0.125,"crop_right":0.125,"crop_bottom":0.25}"#),
            ("d.png", r#"{}"#),
        ]);
        // the global bus's receivers for this test only
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _lanes = crate::commands::init_on(storylight_bus::bus(), cat.clone());
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let insets = |name: &str| {
            let p = pathkey::canon(&root.join("Shoot").join(name).to_string_lossy());
            let v: Value = serde_json::from_str(&cat.develop_get(&p).unwrap().unwrap().0).unwrap();
            ["crop_left", "crop_top", "crop_right", "crop_bottom"].map(|k| v.get(k).and_then(Value::as_f64).unwrap_or(0.0))
        };
        let near = |got: [f64; 4], want: [f64; 4], what: &str| assert!(got.iter().zip(&want).all(|(g, w)| (g - w).abs() < 1e-6), "{what}: {got:?} is not {want:?}");
        let set = |name: &str, settings: Value| call(&ctx, "develop_set", json!({"collection_id": cid, "filename": name, "settings": settings}));
        for name in ["a.png", "b.png", "c.png"] {
            let before = insets(name);
            let (t, e) = call(&ctx, "develop_get", json!({"collection_id": cid, "filename": name}));
            assert!(!e, "{t}");
            let shown = serde_json::from_str::<Value>(&t).unwrap()["photos"][0]["settings"]["crop_box"].clone();
            let (t, e) = set(name, json!({"crop_box": shown}));
            assert!(!e, "{name}: what develop_get shows is accepted: {t}");
            near(insets(name), before, &format!("{name} sent back"));
        }
        // long-edge (0.7, 0.15)-(0.8, 0.225): pixels (448, 96)-(512, 144) of the upright 640 x 480 photo
        let named = json!({"crop_box": [0.7, 0.15, 0.8, 0.225]});
        for (name, want) in [("a.png", [0.7, 0.7, 0.2, 0.2]), ("b.png", [0.2, 0.7, 0.7, 0.2]), ("c.png", [0.2, 0.2, 0.7, 0.7])] {
            let (t, e) = set(name, named.clone());
            assert!(!e, "{name}: {t}");
            near(insets(name), want, name);
        }
        // the turn given with the box is the one it is mapped through
        let (t, e) = set("d.png", json!({"rotate_quarters": 1, "crop_box": [0.7, 0.15, 0.8, 0.225]}));
        assert!(!e, "{t}");
        near(insets("d.png"), [0.7, 0.7, 0.2, 0.2], "turned and cropped in one call");
        let tool = listed_tools().as_array().unwrap().iter().find(|t| t["name"] == "develop_set").cloned().unwrap();
        let listed = tool["inputSchema"]["properties"]["settings"]["description"].as_str().unwrap().to_string();
        assert!(listed.contains("crop_box") && ["crop_left", "crop_top", "crop_right", "crop_bottom"].iter().all(|k| !listed.contains(k)), "{listed}");
        storylight_bus::bus().wait_idle(std::time::Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1095: a box the agent names on the uncropped photo lands on the same pixels of the developed picture, through the crop and quarter turns.
    #[test]
    fn a_named_box_is_mapped_through_the_crop_and_turns() {
        let (root, cat, _) = red_square_collection("boxmap", &[("a.png", r#"{"crop_left":0.5}"#), ("b.png", r#"{"rotate_quarters":1}"#), ("c.png", r#"{"straighten":2.0}"#)]);
        let path = |n: &str| pathkey::canon(&root.join("Shoot").join(n).to_string_lossy());
        let near = |got: [f32; 4], want: [f32; 4]| assert!(got.iter().zip(&want).all(|(g, w)| (g - w).abs() < 1e-3), "{got:?} is not {want:?}");
        // long-edge (0.7, 0.15)-(0.8, 0.225) is pixels (448, 96)-(512, 144) of the 640 x 480 photo
        let named = [0.7, 0.15, 0.8, 0.225];
        let (b, clipped) = box_in_view(&cat, &path("a.png"), named, true).unwrap();
        near(b, [0.4, 0.2, 0.6, 0.3]);
        assert!(!clipped);
        near(box_in_view(&cat, &path("a.png"), named, false).unwrap().0, [0.7, 0.2, 0.8, 0.3]);
        near(box_in_view(&cat, &path("b.png"), named, true).unwrap().0, [0.7, 0.7, 0.8, 0.8]);
        let (b, clipped) = box_in_view(&cat, &path("a.png"), [0.4, 0.15, 0.6, 0.225], true).unwrap();
        near(b, [0.0, 0.2, 0.2, 0.3]);
        assert!(clipped, "half of it was cropped away");
        let e = box_in_view(&cat, &path("a.png"), [0.1, 0.1, 0.2, 0.2], true).unwrap_err();
        assert!(e.contains("outside the crop"), "{e}");
        let e = box_in_view(&cat, &path("a.png"), [0.9, 0.1, 1.2, 0.2], true).unwrap_err();
        assert!(e.contains("long-edge proportions"), "off the photo: {e}");
        let e = box_in_view(&cat, &path("c.png"), named, true).unwrap_err();
        assert!(e.contains("straightens or flips"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1095: `region: {box}` measures the pixels inside that box of the developed picture.
    #[test]
    fn histogram_get_measures_a_box_the_agent_names() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("histogram_get_measures_a_box_the_agent_names") {
            return;
        }
        let (root, cat, cid) = red_square_collection("boxread", &[("a.png", r#"{}"#), ("b.png", r#"{"crop_left":0.5}"#), ("c.png", r#"{"rotate_quarters":1}"#)]);
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let get = |region: Value| -> Value {
            let (t, e) = call(&ctx, "histogram_get", json!({"collection_id": cid, "filenames": ["a.png", "b.png", "c.png"], "region": region}));
            assert!(!e, "{t}");
            serde_json::from_str(&t).unwrap()
        };
        let on = get(json!({"box": [0.72, 0.165, 0.78, 0.21]}));
        for i in 0..3 {
            let h = &on["photos"][i]["region"]["histogram"];
            assert!(h["mean_rgb"][0].as_f64().unwrap() > 150.0 && h["mean_rgb"][1].as_f64().unwrap() < 90.0, "photo {i} reads the red square: {on}");
        }
        let off = get(json!({"box": [0.1, 0.1, 0.2, 0.2]}));
        assert!(off["photos"][1]["failed"].as_str().unwrap().contains("outside the crop"), "{off}");
        assert!(off["photos"][0]["region"]["histogram"]["mean_rgb"][0].as_f64().unwrap() < 140.0, "grey there: {off}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1095: a box that is not one is refused before anything is developed.
    #[test]
    fn histogram_get_refuses_a_malformed_box() {
        let (root, cat, cid) = red_square_collection("boxbad", &[("a.png", r#"{}"#)]);
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        for bad in [json!({"box": [0.5, 0.5, 0.4, 0.6]}), json!({"box": [0.1, 0.1, 0.2]}), json!({"nope": 1})] {
            let (t, e) = call(&ctx, "histogram_get", json!({"collection_id": cid, "filename": "a.png", "region": bad}));
            assert!(e && t.contains("[x1, y1, x2, y2]"), "{bad}: {t}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The hue at one spot is read from the view Develop shows: a spot the crop leaves out, or one on a straightened photo, is refused as the
    /// eyedropper refuses it (before anything is asked of the bus).
    #[test]
    fn develop_hue_get_maps_its_spot_through_the_crop() {
        let (root, cat, cid) = red_square_collection("huespot", &[("a.png", r#"{"crop_left":0.5}"#), ("b.png", r#"{"straighten":2.0}"#)]);
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "a.png", "x": 0.2, "y": 0.2}));
        assert!(e && t.contains("outside the crop"), "{t}");
        let (t, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "b.png", "x": 0.75, "y": 0.2}));
        assert!(e && t.contains("straightens or flips"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #625: an out_dir that is a junction into a registered collection is refused, as is a folder
    /// made under it that does not exist yet; a plain folder beside the library is fine.
    #[test]
    fn a_junction_into_the_library_is_refused_as_an_out_dir() {
        let root = std::env::temp_dir().join(format!("sl-mcp-junction-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("lib").join("shoot");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&coll).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let link = root.join("harmless");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&coll).output();
        if !made.map(|o| o.status.success()).unwrap_or(false) {
            eprintln!("skipping: a junction could not be made here");
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let e = refuse_library_dir(&cat, &link).unwrap_err();
        assert!(e.contains("inside the photo library"), "{e}");
        let e = refuse_library_dir(&cat, &link.join("renders").join("june")).unwrap_err();
        assert!(e.contains("inside the photo library"), "a folder not made yet under the junction: {e}");
        assert!(refuse_library_dir(&cat, &elsewhere.join("renders")).is_ok(), "a plain folder outside the library is fine");
        // Remove the junction itself, never what it points at.
        let _ = std::process::Command::new("cmd").args(["/C", "rmdir"]).arg(&link).output();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #529: photo_search finds photos by caption text (catalog only), alone or with a tag; frame_list
    /// shows a caption column once a frame has one.
    /// #790 step 2: `photo_search` with `words` says so and does nothing else where the image-text model's text side is not installed (always, in a
    /// test: the model is off unless a test turns it on), and with it combined with another search it is the ordinary search as before.
    #[test]
    fn photo_search_by_words_says_so_where_the_model_is_not_installed() {
        storylight_library::describe::hide_models_for_tests(true); // whatever this machine's models folder holds (#915: JW's install broke it)
        let dir = std::env::temp_dir().join(format!("sl-mcp-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "photo_search", json!({"words": "butterfly on a flower"}));
        assert!(!e && t.contains("not installed") && t.contains("tag, caption or text"), "{t}");
        let (t, e) = call(&ctx, "photo_search", json!({"words": "a waterfall", "caption": "x"}));
        assert!(!t.contains("not installed"), "with another search the words are not used: {t} {e}");
        assert!(crate::library_cmds::words_hits(&ctx.catalog, &ctx.privacy, "a waterfall", "", 10, &|| false).unwrap().is_empty(), "no model: no hits, no error");
        drop(ctx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn captions_are_searchable_and_listed() {
        let root = std::env::temp_dir().join(format!("sl-mcp-captions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for f in ["a.png", "b.png"] {
            image::RgbImage::from_pixel(32, 32, image::Rgb([90, 90, 90])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let a = pathkey::canon(&coll.join("a.png").to_string_lossy());
        for p in [&a, &pathkey::canon(&coll.join("b.png").to_string_lossy())] {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 0, Actor::User, SeqId::next()).unwrap();
        }
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": cid}));
        assert!(t.contains("frame | flag | captured | tags\n"), "no caption column while nothing has a caption: {t}");
        cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&a).unwrap(), Some("A witch at the cauldron\nmisty morning"))).unwrap();
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid}));
        assert!(!e && t.contains("tags | caption\n") && t.contains("A witch at the cauldron misty morning"), "{t}");
        let (t, e) = call(&ctx, "photo_search", json!({"caption": "CAULDRON"}));
        assert!(!e && t.starts_with("1 photo(s) in the catalog whose caption contains 'CAULDRON'") && t.contains("a.png"), "{t}");
        let (t, _) = call(&ctx, "photo_search", json!({"collection_id": cid, "caption": "nothing like it"}));
        assert!(t.starts_with("0 photo(s)"), "{t}");
        let (t, e) = call(&ctx, "photo_search", json!({}));
        assert!(e && t.contains("tag, caption or text is required"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #90: collection_list is paged, can be limited to the Library or to the Overflow places, and leaves out a folder in which every catalogued
    /// file failed to decode (it says how many), so the Overflow's hundreds of collections can be walked a page at a time. A collection that has
    /// never been opened has no photos, so it is not "only undecodable" and stays.
    #[test]
    fn collection_list_pages_filters_by_place_and_hides_folders_of_undecodable_files() {
        let root = std::env::temp_dir().join(format!("sl-mcp-list90-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        let mut settings = cat.settings();
        settings.folders = Some(vec![storylight_ingest::MediaResource::at(root.join("lib").to_string_lossy())]);
        settings.folders.get_or_insert_with(Vec::new).push(storylight_ingest::MediaResource::read_only_at(root.join("ov").to_string_lossy()));
        cat.save_settings(&settings).unwrap();
        // (folder, name, what is in it): a photo, files that all failed to decode, or nothing the catalog has seen
        for (place, name, kind) in [("lib", "A", "photo"), ("lib", "B", "photo"), ("lib", "Bad", "undecodable"), ("lib", "Empty", "nothing"), ("ov", "C", "photo"), ("ov", "D", "photo"), ("ov", "BadO", "undecodable")] {
            let dir = root.join(place).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            cat.collection_add(&pathkey::canon_keep_case(&dir.to_string_lossy()), name, "registered").unwrap();
            if kind == "nothing" {
                continue;
            }
            std::fs::write(dir.join("a.png"), b"x").unwrap();
            let p = pathkey::canon(&dir.join("a.png").to_string_lossy());
            if kind == "photo" {
                cat.set_flag(&storylight_ingest::location::File::parse(&p).unwrap(), 0, Actor::User, SeqId::next()).unwrap();
            } else {
                cat.set_decode_error(&p, "not an image").unwrap();
            }
        }
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let names = |t: &str| -> Vec<String> {
            let mut v: Vec<String> = t.lines().filter(|l| l.contains(" | ") && !l.starts_with("collection_id")).filter_map(|l| l.split(" | ").nth(1)).map(str::to_string).collect();
            v.sort();
            v
        };
        let list = |args: Value| {
            let (t, e) = call(&ctx, "collection_list", args);
            assert!(!e, "{t}");
            t
        };

        // by default: everything with something to show, and the two folders of undecodable files counted, not listed
        let t = list(json!({}));
        assert_eq!(names(&t), ["A", "B", "C", "D", "Empty"], "{t}");
        assert!(t.contains("showing 1-5 of 5 collections.") && t.contains("2 folder(s) holding only files that could not be decoded are not listed"), "{t}");
        assert!(!t.contains("next page"), "everything fits one page: {t}");
        // the places
        let t = list(json!({"place": "library"}));
        assert_eq!(names(&t), ["A", "B", "Empty"], "{t}");
        assert!(t.contains("of 3 collections in place 'library'") && t.contains("1 folder(s) holding only"), "{t}");
        let t = list(json!({"place": "overflow"}));
        assert_eq!(names(&t), ["C", "D"], "{t}");
        // asking for them lists them too
        let t = list(json!({"show_undecodable": true}));
        assert_eq!(names(&t), ["A", "B", "Bad", "BadO", "C", "D", "Empty"], "{t}");
        assert!(!t.contains("not listed"), "{t}");
        // paging: the window, the total and the next offset; the pages together are the whole list, in order, once each
        let p1 = list(json!({"limit": 2}));
        assert!(p1.contains("showing 1-2 of 5 collections. The next page is offset=2 (limit=2)."), "{p1}");
        let p2 = list(json!({"limit": 2, "offset": 2}));
        assert!(p2.contains("showing 3-4 of 5 collections. The next page is offset=4"), "{p2}");
        let p3 = list(json!({"limit": 2, "offset": 4}));
        assert!(p3.contains("showing 5-5 of 5 collections.") && !p3.contains("next page"), "{p3}");
        let mut all: Vec<String> = [&p1, &p2, &p3].iter().flat_map(|t| names(t)).collect();
        all.sort();
        assert_eq!(all, ["A", "B", "C", "D", "Empty"], "each collection appears on exactly one page");
        let t = list(json!({"offset": 9}));
        assert!(t.contains("offset 9 is past the end") && names(&t).is_empty(), "{t}");
        let (t, e) = call(&ctx, "collection_list", json!({"place": "elsewhere"}));
        assert!(e && t.contains("'all', 'library' or 'overflow'"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #707 item 8 (g): a Locked collection that is not unlocked in Storylight is listed as locked with nothing of what is inside, every tool
    /// that names it (by collection id, stack id, or a path) is refused with the one sentence, a whole-catalog search leaves it out and says how
    /// many it did not search, an unlocked one is open to everything, the window ending closes it again, and no tool takes a password.
    #[test]
    fn a_locked_collection_is_closed_to_claude_until_it_is_unlocked_in_storylight() {
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("sl-mcp-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut ids = Vec::new();
        std::fs::create_dir_all(&root).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        for name in ["Open", "Secret"] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            image::RgbImage::from_pixel(32, 32, image::Rgb([90, 90, 90])).save(dir.join("a.png")).unwrap();
            cat.collection_add(&pathkey::canon_keep_case(&dir.to_string_lossy()), name, "registered").unwrap();
            let p = pathkey::canon(&dir.join("a.png").to_string_lossy());
            cat.set_flag(&storylight_ingest::location::File::parse(&p).unwrap(), 0, Actor::User, SeqId::next()).unwrap();
            cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&p).unwrap(), Some("a cauldron in the mist"))).unwrap();
            cat.set_photo_tags(&[(p, "daylight smiling".to_string())]).unwrap(); // the tags line the tag index searches (#530)
        }
        for (uuid, _, name) in cat.collections_with_ids().unwrap() {
            ids.push((name, uuid));
        }
        let id = |n: &str| ids.iter().find(|(name, _)| name == n).unwrap().1.clone();
        let secret_path = pathkey::canon_keep_case(&root.join("Secret").to_string_lossy());
        // two history steps: a pick in Open, then (newest) a pick in Secret
        let pick = |dir: &str| {
            let p = pathkey::canon(&root.join(dir).join("a.png").to_string_lossy());
            crate::commands::execute(
                crate::commands::find("photo.flag.set").unwrap(),
                &cat,
                storylight_bus::bus(),
                &storylight_bus::Message::backend("photo.flag.set", json!({"paths": [p], "flag": "pick"})),
            )
            .unwrap();
        };
        pick("Open");
        pick("Secret");
        cat.set_collection_lock(&secret_path, Some(&storylight_ingest::password::hash_with("pw", 1000).unwrap())).unwrap();
        cat.set_collection_privacy(&pathkey::canon_keep_case(&root.join("Open").to_string_lossy()), false, true).unwrap(); // Open is Sensitive
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let sentence = "Secret is locked. Unlock it in Storylight to let Claude work in it.";

        // listed as locked, with its name and nothing else; the others say what they are
        let (t, e) = call(&ctx, "collection_list", json!({}));
        assert!(!e);
        let secret_row = t.lines().find(|l| l.contains("| Secret |")).unwrap();
        assert!(secret_row.ends_with("| - | - | - | - | - | locked | -"), "{secret_row}"); // access, then the status column (#922): none shown for a shut collection
        assert!(!secret_row.contains("a.png") && !secret_row.contains("Secret/"), "no count, date or folder: {secret_row}");
        assert!(t.lines().find(|l| l.contains("| Open |")).unwrap().ends_with("| sensitive | -"), "{t}");

        // every tool that names it is refused with the one sentence, by id, by path and by stack id
        for (tool, args) in [
            ("frame_list", json!({"collection_id": id("Secret")})),
            ("sheet_list", json!({"collection_id": id("Secret")})),
            ("sheet_get", json!({"collection_id": id("Secret")})),
            ("capture_time_list", json!({"collection_id": id("Secret")})),
            ("frame_render", json!({"collection_id": id("Secret"), "filenames": ["a.png"]})),
            ("photo_search", json!({"collection_id": id("Secret"), "caption": "cauldron"})),
            ("photo_flag_set", json!({"paths": [format!("{}/a.png", root.join("Secret").to_string_lossy().replace('\\', "/"))], "flag": "pick"})),
            ("command_run", json!({"id": "photo.flag.set", "params": {"paths": [format!("{}/a.png", root.join("Secret").to_string_lossy().replace('\\', "/"))], "flag": "pick"}})),
            ("command_run", json!({"id": "photo.flag.set", "params": format!("{{\"paths\":[\"{}/a.png\"],\"flag\":\"pick\"}}", root.join("Secret").to_string_lossy().replace('\\', "/"))})),
        ] {
            let (t, e) = call(&ctx, tool, args);
            assert!(e && t == sentence, "{tool}: {t}");
        }
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": id("Open")}));
        assert!(t.contains("a.png"), "an unlocked collection is untouched: {t}");

        // a whole-catalog search leaves it out and counts it
        let (t, e) = call(&ctx, "photo_search", json!({"caption": "cauldron"}));
        assert!(!e && t.starts_with("1 photo(s) in the catalog") && t.contains("\\open\\") && !t.to_ascii_lowercase().contains("secret") && t.trim_end().ends_with("1 locked collection not searched."), "{t}");

        // ...and so does a search by tag, which reads the tag index (#530): the shut collection's rows never come back
        let (t, e) = call(&ctx, "photo_search", json!({"tag": "smiling"}));
        assert!(!e && t.starts_with("1 photo(s) in the catalog tagged 'smiling'") && !t.to_ascii_lowercase().contains("secret") && t.trim_end().ends_with("1 locked collection not searched."), "{t}");
        let (t, e) = call(&ctx, "photo_search", json!({"collection_id": id("Secret"), "tag": "smiling"}));
        assert!(e && t == sentence, "a tag search naming the shut collection is refused: {t}");

        // unlocked in Storylight: open to everything, and listed with its window
        ctx.privacy.unlock(&secret_path, 10, Instant::now());
        let (t, _) = call(&ctx, "photo_search", json!({"tag": "smiling"}));
        assert!(t.starts_with("2 photo(s) in the catalog tagged 'smiling'") && !t.contains("not searched"), "unlocked: both rows: {t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": id("Secret")}));
        assert!(!e && t.contains("a.png"), "{t}");
        let (t, _) = call(&ctx, "collection_list", json!({}));
        assert!(t.lines().find(|l| l.contains("| Secret |")).unwrap().contains("unlocked in Storylight for 10 more minutes"), "{t}");
        let (t, _) = call(&ctx, "photo_search", json!({"caption": "cauldron"}));
        assert!(t.starts_with("2 photo(s) in the catalog") && !t.contains("not searched"), "both found, nothing skipped: {t}");

        // the window ends (or Storylight locks it again): refused again
        ctx.privacy.relock(&secret_path);
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": id("Secret")}));
        assert!(e && t == sentence, "{t}");

        // Claude's undo and redo follow the same rule, by the paths in the history row (JW's rule 8d, Tech Lead 1906)
        let (t, e) = call(&ctx, "history_undo", json!({}));
        assert!(e && t == sentence, "undo of a step in the shut collection is refused: {t}");
        let (t, e) = call(&ctx, "command_run", json!({"id": "history.undo", "params": {}}));
        assert!(e && t == sentence, "...also through command_run: {t}");
        let (t, _) = call(&ctx, "history_list", json!({}));
        assert!(t.contains("A change in a locked collection") && !t.to_ascii_lowercase().contains("secret") && !t.contains("a.png"), "the row hides its details while shut: {t}");
        assert!(t.contains("| Claude") || t.contains("flag") || t.contains("Pick") || t.lines().count() > 3, "...and the step elsewhere is listed as usual: {t}");
        assert_eq!(cat.history_list("library", 10).unwrap().iter().filter(|h| !h.undone).count(), 2, "the refused undo changed nothing");
        ctx.privacy.unlock(&secret_path, 10, Instant::now());
        // Asked of the rule itself, not sent on the bus (#813): the bus is process-global, and this context has no receivers, so an undo sent
        // here would be served by whichever other test's catalog has its receivers up, and undo THAT test's step.
        assert_eq!(history_step_refusal(&ctx, Some("history_undo"), None), None, "unlocked: the lock no longer refuses the undo");
        ctx.privacy.relock(&secret_path);
        assert_ne!(history_step_refusal(&ctx, Some("history_undo"), None).as_deref(), None, "locked again: refused again");
        assert_eq!(history_step_refusal(&ctx, Some("history_redo"), None), None, "a redo with nothing undone is not a lock matter");

        // no tool takes a password, and none sets or removes the lock
        let tools = listed_tools();
        let text = serde_json::to_string(&tools).unwrap().to_ascii_lowercase();
        assert!(!text.contains("\"password\""), "no tool has a password argument");
        assert!(!text.contains("collection_lock") && !text.contains("collection_unlock") && !text.contains("collection.privacy"), "nothing sets or removes Locked, Archived or Sensitive");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1074 (Dev-2's skeptic read): `step: false` is the Develop screen's own save. Through `command_run` the actor is forced to the assistant whatever the params say
    /// (`actor: "user"` here is the test trying to pass as the page), so it is refused and nothing is stored.
    #[test]
    fn command_run_refuses_a_develop_set_without_a_step_even_when_it_says_it_is_the_user() {
        let dir = std::env::temp_dir().join(format!("sl-mcp-nostep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = Arc::new(Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0);
        cat.photo_add(&[("c:/shoot/nostep1074.cr3".into(), 1)]).unwrap();
        cat.develop_set("c:/shoot/nostep1074.cr3", r#"{"exposure":0.0}"#).unwrap();
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _lanes = crate::commands::init_on(storylight_bus::bus(), cat.clone());
        let e = command_run(Some(&json!({"id": "develop.set", "params": {"path": "c:/shoot/nostep1074.cr3", "after": {"exposure": 0.9}, "step": false, "actor": "user"}}))).unwrap_err();
        assert!(e.contains("step: false"), "{e}");
        let stored: Value = serde_json::from_str(&cat.develop_get("c:/shoot/nostep1074.cr3").unwrap().unwrap().0).unwrap();
        assert_eq!(stored["exposure"].as_f64(), Some(0.0), "nothing was stored: {stored}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1074 (#1076, JW 327): the sky mask's choices are the person's row `develop.mask.sky.set` AND an agent tool, one command: the tool is listed with the mask it changes, and a call
    /// without the mask is refused by the tool's own words before anything runs.
    #[test]
    fn the_sky_masks_choices_are_an_agent_tool_that_is_the_pages_row() {
        let tools = listed_tools();
        let t = tools.as_array().unwrap().iter().find(|t| t["name"] == "develop_mask_sky_set").expect("develop_mask_sky_set is offered");
        for k in ["collection_id", "filename", "mask", "mode", "precise"] {
            assert!(t["inputSchema"]["properties"].get(k).is_some(), "{k} is a parameter");
        }
        let dir = std::env::temp_dir().join(format!("sl-mcp-sky-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let (text, is_err) = call(&ctx, "develop_mask_sky_set", json!({"collection_id": "x", "filename": "a.cr3", "mode": "whole"}));
        assert!(is_err && text.contains("mask is required"), "{text}");
        drop(ctx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1075: the four HDR tools are refused for a merge in a shut Locked collection, directly and through command_run, and for a merge whose
    /// collection cannot be told while one is shut; with nothing locked the gate lets them through to their rows.
    #[test]
    fn an_hdr_merge_in_a_locked_collection_is_refused_to_every_hdr_tool() {
        let dir = std::env::temp_dir().join(format!("sl-mcp-hdr-lock-{}", std::process::id()));
        // A leftover of an earlier run with this process id would be opened as it is (Windows reuses ids).
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shut")).unwrap();
        // the recipes live under the local data folder, which other tests redirect while this one runs: hold our own
        let _data = storylight_ingest::localdata::redirect_local_data(&dir);
        let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
        let shut = storylight_ingest::pathkey::canon_keep_case(&dir.join("shut").to_string_lossy());
        cat.collection_add(&shut, "Shut one", "import").unwrap();
        let ctx = McpCtx { catalog: Arc::new(cat), screen: Default::default(), privacy: Default::default() };
        let (known, unknown) = (format!("hdr-lock-{}", std::process::id()), format!("hdr-none-{}", std::process::id()));
        let recipes = crate::commands::hdr::recipe_dir();
        std::fs::create_dir_all(&recipes).unwrap();
        let recipe = recipes.join(format!("{}.json", crate::commands::hdr::safe_name(&known)));
        std::fs::write(&recipe, json!({ "collection": shut }).to_string()).unwrap();
        let free = json!({ "merge": known });
        assert_eq!(merge_refusal(&ctx, Some(&free)), None, "nothing is locked");
        ctx.catalog.set_collection_lock(&shut, Some(&storylight_ingest::password::hash_with("pw", 1000).unwrap())).unwrap();
        for tool in ["hdr_mosaic_open", "hdr_mosaic_get", "hdr_region_set", "hdr_output_render"] {
            let (text, is_err) = call(&ctx, tool, json!({ "merge": known }));
            assert!(is_err && text.contains("Shut one is locked"), "{tool}: {text}");
            let (text, is_err) = call(&ctx, tool, json!({ "merge": unknown }));
            assert!(is_err && text.contains("cannot tell which collection"), "{tool}: {text}");
            let id = tool.replace('_', ".");
            if tool.starts_with("hdr_mosaic") {
                // by path (a file of the locked collection) it is the path check that refuses
                let (text, is_err) = call(&ctx, tool, json!({ "path": format!("{shut}/a-SL-HDR.dng") }));
                assert!(is_err && text.contains("Shut one is locked"), "{tool} by path: {text}");
            }
            for params in [json!({ "merge": known }), json!(json!({ "merge": known }).to_string())] {
                let (text, is_err) = call(&ctx, "command_run", json!({ "id": id, "params": params }));
                assert!(is_err && text.contains("Shut one is locked"), "command_run {id}: {text}");
            }
        }
        let _ = std::fs::remove_file(&recipe);
        drop(ctx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1078 (JW 331), #1137: an agent reads one listed folder with the tool that is Synchronize; there is no second tool, and the keys older builds
    /// kept the folders in are refused by name, with what to use instead.
    #[test]
    fn synchronize_takes_one_folder_and_the_old_folder_keys_are_refused() {
        let tools = listed_tools();
        let tools = tools.as_array().unwrap();
        assert!(tools.iter().all(|t| t["name"] != "library_overflow_run"), "one command reads folders");
        let t = tools.iter().find(|t| t["name"] == "library_sync_run").expect("library_sync_run is offered");
        assert!(t["inputSchema"]["properties"].get("path").is_some(), "path is a parameter");
        assert!(t["inputSchema"]["required"].as_array().map_or(true, |r| r.is_empty()), "no folder named reads every listed one");
    }

    /// #861 (the LOW clause): develop_set's description tells Claude that a mask's group, precise, sky_mode and rasters fields are read-only for it: it keeps
    /// them as develop_get shows them and never invents or changes them (develop_mask_add makes them).
    #[test]
    fn develop_sets_description_says_a_masks_group_precise_and_rasters_are_read_only_for_claude() {
        let tools = listed_tools();
        let d = tools.as_array().unwrap().iter().find(|t| t["name"] == "develop_set").expect("develop_set is offered")["description"].as_str().unwrap().to_string();
        for field in ["`group`", "`precise`", "`sky_mode`", "`rasters`"] {
            assert!(d.contains(field), "{field} is named in develop_set's description");
        }
        assert!(d.contains("READ-ONLY for you") && d.contains("develop_mask_add"), "and said to be read-only, made by develop_mask_add");
    }

    /// What frame_render may write, and where: never into a collection or the
    /// library root, never over a file that is already there, and one frame per
    /// output name even when two frames share a stem.
    #[test]
    fn render_frames_never_overwrites_and_stays_out_of_the_library() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        let root = std::env::temp_dir().join(format!("sl-mcp-render-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("lib").join("shoot");
        let out = root.join("elsewhere");
        std::fs::create_dir_all(&coll).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let pic = |v: u8| image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([v, (x * 3) as u8, (y * 4) as u8]));
        pic(10).save(coll.join("a.jpg")).unwrap(); // a JPEG original
        pic(20).save(coll.join("a.png")).unwrap(); // same stem
        pic(30).save(coll.join("x.png")).unwrap();
        std::fs::write(out.join("x.jpg"), b"keep me").unwrap(); // a file already in the output folder
        let original = std::fs::read(coll.join("a.jpg")).unwrap();

        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let mut settings = cat.settings();
        settings.folders = Some(vec![storylight_ingest::MediaResource::at(root.join("lib").to_string_lossy())]);
        cat.save_settings(&settings).unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let render = |files: Value, dir: &std::path::Path| {
            call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": files, "out_dir": dir.to_string_lossy()}))
        };

        // Into the collection itself, or anywhere in the library: refused, nothing touched.
        let (t, e) = render(json!(["x.png"]), &coll);
        assert!(e && t.contains("library"), "an output folder inside a collection is refused: {t}");
        let (t, e) = render(json!(["x.png"]), &root.join("lib").join("new-folder"));
        assert!(e && t.contains("library"), "...and so is one anywhere under the library root: {t}");
        assert_eq!(std::fs::read(coll.join("a.jpg")).unwrap(), original, "the original JPEG is untouched");
        assert!(!root.join("lib").join("new-folder").exists(), "no folder was made in the library");
        if !crate::export::gpu_or_skip("the rendering half of render_frames_never_overwrites") {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }

        // Outside the library: a file already there is kept, and the new one gets a suffix.
        let (t, e) = render(json!(["x.png"]), &out);
        assert!(!e, "{t}");
        assert_eq!(std::fs::read(out.join("x.jpg")).unwrap(), b"keep me", "an existing file is not overwritten");
        assert!(out.join("x-2.jpg").exists(), "the render got the next free name: {t}");

        // Two frames with one stem: two files, both listed.
        let (t, e) = render(json!(["a.jpg", "a.png"]), &out);
        assert!(!e, "{t}");
        assert!(out.join("a.jpg").exists() && out.join("a-2.jpg").exists(), "same-stem frames do not replace each other: {t}");
        let listed: Vec<&str> = t.lines().filter(|l| l.ends_with(" KB")).collect();
        assert_eq!(
            listed.iter().filter(|l| l.contains("a.jpg") || l.contains("a-2.jpg")).count(),
            2,
            "the reply lists two different files: {t}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A source smaller than long_edge is written at its own size, not
    /// enlarged, and the reply names that frame with the size it was written
    /// at; when every source is big enough the reply says nothing about it.
    #[test]
    fn render_frames_does_not_enlarge_a_small_source_and_names_it() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("render_frames_does_not_enlarge") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-mcp-render-small-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let pic = |w: u32, h: u32| image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90]));
        pic(120, 80).save(coll.join("small.png")).unwrap();
        pic(512, 200).save(coll.join("big.png")).unwrap();
        pic(256, 100).save(coll.join("exact.png")).unwrap();

        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let render = |files: Value, out: &str| {
            let dir = root.join(out);
            call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": files, "long_edge": 256, "out_dir": dir.to_string_lossy()}))
        };
        let written = |out: &str, name: &str| image::image_dimensions(root.join(out).join(name)).unwrap();

        let (t, e) = render(json!(["small.png", "big.png", "exact.png"]), "both");
        assert!(!e, "{t}");
        assert_eq!(written("both", "small.jpg"), (120, 80), "the small source keeps its own size: {t}");
        assert_eq!(written("both", "big.jpg"), (256, 100), "the big source shrinks to long_edge: {t}");
        assert_eq!(written("both", "exact.jpg"), (256, 100), "a source exactly long_edge wide keeps its size: {t}");
        assert!(t.contains("Not enlarged"), "the reply says a frame was not enlarged: {t}");
        assert!(t.contains("small.png | written at 120x80"), "...names it with the size it was written at: {t}");
        assert!(!t.contains("big.png"), "...and does not name the frame that was big enough: {t}");
        assert!(!t.contains("exact.png"), "a source exactly long_edge wide is not called smaller: {t}");

        let (t, e) = render(json!(["big.png"]), "alone");
        assert!(!e, "{t}");
        assert_eq!(written("alone", "big.jpg"), (256, 100));
        assert!(!t.contains("Not enlarged"), "nothing was small, so the reply is silent about it: {t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// frame_render develops each frame: a stored crop changes the written picture, a frame with
    /// no edit is written whole, and the reply no longer says anything about edits not applied.
    #[test]
    fn render_frames_applies_the_develop_edits() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("render_frames_applies_the_develop_edits") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-mcp-render-edited-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let pic = |v: u8| image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([v, (x * 3) as u8, (y * 4) as u8]));
        for (i, f) in ["plain.png", "cropped.png", "bright.png"].iter().enumerate() {
            pic(40 * i as u8).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        // Stored the way Develop does, under whatever spelling of the path.
        let save = |file: &str, edit: Value| {
            let spelled = coll.join(file).to_string_lossy().replace('\\', "/").to_ascii_uppercase();
            cat.develop_set(&spelled, &edit.to_string()).unwrap();
        };
        save("cropped.png", json!({"crop_left": 0.5}));
        save("bright.png", json!({"exposure": 2.0}));
        let out = root.join("out");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["plain.png", "cropped.png", "bright.png"], "out_dir": out.to_string_lossy()}));
        assert!(!e, "{t}");
        assert!(!t.contains("not applied") && !t.contains("Develop edits"), "the reply says nothing about unapplied edits: {t}");
        let size = |f: &str| image::image_dimensions(out.join(f)).unwrap();
        assert_eq!(size("plain.jpg"), (64, 48), "an unedited frame is written whole");
        assert_eq!(size("cropped.jpg"), (32, 48), "the stored crop is applied: half the width");
        let mean = |f: &str| {
            let img = image::open(out.join(f)).unwrap().to_rgb8();
            img.pixels().map(|p| p.0[0] as f64).sum::<f64>() / img.pixels().count() as f64
        };
        assert!(mean("bright.jpg") > 120.0, "exposure +2 is applied: the red channel of an 80 frame reads {}", mean("bright.jpg"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: `max_kb` picks the highest quality that fits, never goes below 60 (and says when it
    /// still misses), and without a budget the asked quality is used as it is.
    #[test]
    fn encode_within_fits_the_budget_and_never_goes_below_sixty() {
        // A stand-in encoder whose file grows with the quality: q KB-ish, q * 1000 bytes.
        let enc = |q: u8| -> Result<Vec<u8>, ()> { Ok(vec![0u8; q as usize * 1000]) };
        let (b, q, over) = encode_within(100, None, enc).unwrap();
        assert_eq!((b.len(), q, over), (100_000, 100, false), "no budget: the asked quality");
        let (_, q, over) = encode_within(85, None, enc).unwrap();
        assert_eq!((q, over), (85, false), "no budget: quality as given");
        let (_, q, over) = encode_within(100, Some(200), enc).unwrap();
        assert_eq!((q, over), (100, false), "already under budget: the top quality stays");
        let (b, q, over) = encode_within(100, Some(80), enc).unwrap(); // 80 KB = 81920 bytes: q81 fits, q82 does not
        assert_eq!((q, over), (81, false), "the highest quality that fits");
        assert!(b.len() <= 80 * 1024);
        let (_, q, over) = encode_within(100, Some(10), enc).unwrap();
        assert_eq!((q, over), (60, true), "never below 60, and it says the budget was missed");
        let (_, q, _) = encode_within(70, Some(65), enc).unwrap(); // 65 KB = 66560 bytes: q66 fits
        assert_eq!(q, 66, "the highest that fits");
        let (_, q, _) = encode_within(64, Some(65), enc).unwrap();
        assert_eq!(q, 64, "...but never above the asked quality");
        let tight = |q: u8| -> Result<Vec<u8>, ()> { Ok(vec![0u8; q as usize * 1000]) };
        let (_, q, _) = encode_within(50, Some(10), tight).unwrap();
        assert_eq!(q, 50, "a quality already below 60 is not raised");
    }

    /// A folder, three frames and two flags: the fixture of the selection tests.
    fn flagged_shoot(tag: &str) -> (std::path::PathBuf, Arc<Catalog>, String, String) {
        let root = std::env::temp_dir().join(format!("sl-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for f in ["_T1A9999.png", "_T1A0001.png", "_T1A0002.png"] {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8, y as u8, 7])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, dir, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        (root, cat, cid, dir)
    }

    /// #1113: the tools count a bracket as one photo, with its strongest flag; a flag through them lands on its three raws and not the camera's JPG.
    #[test]
    fn the_tools_count_a_bracket_as_one_photo() {
        let root = std::env::temp_dir().join(format!("sl-mcp-bracket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, dir, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let rows: Vec<storylight_catalog::ExifRow> = [("a.cr3", "1/125", 1000), ("b.cr3", "1/500", 1000), ("c.cr3", "1/30", 1001), ("d.jpg", "1/125", 1001)]
            .iter()
            .map(|(file, shutter, at)| {
                std::fs::write(coll.join(file), b"x").unwrap();
                let facts = storylight_ingest::capture::ExifFacts { shutter: Some((*shutter).into()), aperture: Some(8.0), iso: Some(100), captured_at: Some(*at), ..Default::default() };
                storylight_catalog::ExifRow { path: pathkey::canon(&format!("{dir}/{file}")), model: None, exif_json: Some(serde_json::to_string(&facts).unwrap()), captured_at: Some(*at), width: None, height: None }
            })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&rows[1].path).unwrap(), 1, Actor::User, SeqId::or_new(None)).unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "counts_only": true}));
        assert!(!e && t.contains("1 picks, 0 kept, 1 undecided, 0 rejects"), "the bracket picked, the JPG not: {t}");
        let (t, e) = call(&ctx, "collection_list", json!({}));
        assert!(!e && t.lines().any(|l| l.starts_with(&cid) && l.contains("| Shoot | 2 |")), "two photos: {t}");
        cat.transaction(|tx| tx.set_shortlisted(&storylight_ingest::location::File::parse(&rows[2].path).unwrap(), true)).unwrap();
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "counts_only": true}));
        assert!(!e && t.contains("1 shortlisted"), "a wing on the shortlist lists the bracket: {t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1091: `frame_list` takes the Filter card's filter (the page's string, or {flags, shortlisted}), opens with the card's counts, pages by `offset` with the
    /// next offset named, and `counts_only` gives the counts alone.
    #[test]
    fn frame_list_takes_the_filter_cards_value_and_pages() {
        let (root, cat, cid, dir) = flagged_shoot("list-filter");
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A9999.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A0001.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A0002.png")).unwrap(), -1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.transaction(|tx| tx.set_shortlisted(&storylight_ingest::location::File::parse(&path("_T1A0001.png")).unwrap(), true)).unwrap();
        cat.transaction(|tx| tx.set_shortlisted(&storylight_ingest::location::File::parse(&path("_T1A0002.png")).unwrap(), true)).unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let names = |t: &str| -> Vec<String> { t.lines().filter(|l| l.starts_with("_T1A")).map(|l| l.split(" | ").next().unwrap().to_string()).collect() };
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid}));
        assert!(!e && t.contains("2 picks, 0 kept, 0 undecided, 1 rejects, 2 shortlisted"), "the listing opens with the card's counts: {t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "ps"}));
        assert!(!e && names(&t) == ["_T1A0001.png"], "picks that are shortlisted: {t}");
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": {"flags": "p", "shortlisted": true}}));
        assert!(names(&t) == ["_T1A0001.png"], "the object is the same filter: {t}");
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "purs"}));
        assert!(names(&t) == ["_T1A0001.png", "_T1A0002.png"], "{t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "picks", "counts_only": true}));
        assert!(!e && names(&t).is_empty() && t.contains("2 match") && t.contains("2 picks"), "{t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "pick"}));
        assert!(e && t.contains("filter"), "a mistyped filter is refused: {t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "p", "flag": "pick"}));
        assert!(e && t.contains("not both"), "{t}");
        // paging: nothing lost across pages
        let (p1, _) = call(&ctx, "frame_list", json!({"collection_id": cid, "limit": 2}));
        assert!(names(&p1).len() == 2 && p1.contains("next offset 2"), "{p1}");
        let (p2, _) = call(&ctx, "frame_list", json!({"collection_id": cid, "limit": 2, "offset": 2}));
        let mut all = names(&p1);
        all.extend(names(&p2));
        assert_eq!(all, ["_T1A0001.png", "_T1A0002.png", "_T1A9999.png"], "{p1} {p2}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1157: with a file gone from the folder, Claude's tools count what the tiles show.
    #[test]
    fn with_a_file_gone_the_agents_counts_are_the_tiles() {
        let root = std::env::temp_dir().join(format!("sl-mcp-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * (i as u32 + 1)) as u8, (y * 3) as u8, 40 * i as u8])).save(coll.join(n)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        let path = pathkey::canon_keep_case(&coll.to_string_lossy());
        cat.collection_add(&path, "Shoot", "registered").unwrap();
        crate::library_cmds::scan_now(&cat, &path, None).unwrap();
        let all: Vec<String> = ["a.jpg", "b.jpg", "c.jpg"].map(String::from).to_vec();
        crate::commands::stack::update_named(&cat, "m1", &path, None, Some(&all), Actor::User, None).unwrap();
        std::fs::rename(coll.join("b.jpg"), root.join("b.jpg")).unwrap();
        // the collection is opened, as the page does it
        crate::library_cmds::completed_stacking(&cat, &path).expect("nothing new to group");
        let tiles: usize = crate::library_cmds::open_stacks(&cat, &path).unwrap().iter().map(|g| g.frames.len()).sum();
        assert_eq!(tiles, 2);
        let (cid, _, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "counts_only": true}));
        assert!(!e && t.contains("2 media files") && t.contains("2 match") && t.contains("2 undecided"), "{t}");
        let (t, e) = call(&ctx, "sheet_list", json!({"collection_id": cid}));
        assert!(!e && t.contains("| 2 | a.jpg - c.jpg") && !t.contains("b.jpg"), "{t}");
        let (t, e) = call(&ctx, "collection_list", json!({}));
        assert!(!e && t.contains(&format!("{cid} | Shoot | 2 |")), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1091: a filter over 600 frames pages to the end with no frame lost or doubled, and the opening counts are the Filter card's.
    #[test]
    fn a_600_frame_filter_pages_to_the_end_with_none_lost_or_doubled() {
        let root = std::env::temp_dir().join(format!("sl-mcp-page600-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let mut one = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([9, 9, 9]))).write_to(&mut std::io::Cursor::new(&mut one), image::ImageFormat::Png).unwrap();
        let name = |i: usize| format!("F{i:04}.png");
        for i in 0..600 {
            std::fs::write(coll.join(name(i)), &one).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, dir, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let path = |i: usize| pathkey::canon(&format!("{}/{}", dir.trim_end_matches(['/', '\\']), name(i)));
        // every 3rd a pick, every 7th a reject (when not a pick), every 5th shortlisted
        let flag_of = |i: usize| if i % 3 == 0 { 1i8 } else if i % 7 == 0 { -1 } else { 0 };
        for i in 0..600 {
            if flag_of(i) != 0 {
                cat.set_flag(&storylight_ingest::location::File::parse(&path(i)).unwrap(), flag_of(i), Actor::Assistant, SeqId::or_new(None)).unwrap();
            }
        }
        cat.transaction(|tx| (0..600).filter(|i| i % 5 == 0).try_for_each(|i| tx.set_shortlisted(&storylight_ingest::location::File::parse(&path(i)).unwrap(), true))).unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let names = |t: &str| -> Vec<String> { t.lines().filter(|l| l.starts_with('F') && l.contains(" | ")).map(|l| l.split(" | ").next().unwrap().to_string()).collect() };
        let want: Vec<String> = (0..600).filter(|i| matches!(flag_of(*i), 1 | 0) && i % 5 == 0).map(name).collect(); // "pus": pick or unflagged, shortlisted
        let mut got = Vec::new();
        let mut offset = 0;
        loop {
            let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "filter": "pus", "limit": 17, "offset": offset}));
            assert!(!e, "{t}");
            if offset == 0 {
                let picks = (0..600).filter(|i| flag_of(*i) == 1).count();
                let unflagged = (0..600).filter(|i| flag_of(*i) == 0).count();
                let rejects = (0..600).filter(|i| flag_of(*i) == -1).count();
                assert!(t.contains(&format!("{picks} picks, 0 kept, {unflagged} undecided, {rejects} rejects, 120 shortlisted")), "the Filter card's counts: {t}");
            }
            got.extend(names(&t));
            match t.split("next offset ").nth(1) {
                Some(n) => offset = n.split(')').next().unwrap().trim().parse().unwrap(),
                None => break,
            }
        }
        assert_eq!(got, want, "every matching frame once, in order");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1091: the tools that act on "the frames the app's filter shows" (frame_render, photo_export_run, sheet_get) read the same filter as frame_list: the same
    /// frames, in collection order, none lost.
    #[test]
    fn a_filter_names_the_same_frames_for_every_tool() {
        let (root, cat, _cid, dir) = flagged_shoot("filter-names");
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A9999.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A0001.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.transaction(|tx| tx.set_shortlisted(&storylight_ingest::location::File::parse(&path("_T1A9999.png")).unwrap(), true)).unwrap();
        let f = |s: &str| storylight_library::filter::Filter::parse(s).unwrap();
        assert_eq!(filtered_names(&cat, &dir, &f("ps")).unwrap(), ["_T1A9999.png"]);
        assert_eq!(filtered_names(&cat, &dir, &f("picks")).unwrap(), ["_T1A0001.png", "_T1A9999.png"]);
        assert_eq!(filtered_names(&cat, &dir, &f("u")).unwrap(), ["_T1A0002.png"]);
        assert_eq!(select_render_frames(&cat, &dir, &[], Some(f("picks")), &[]).unwrap(), ["_T1A0001.png", "_T1A9999.png"], "frame_render takes the same frames");
        assert!(select_render_frames(&cat, &dir, &["_T1A0001.png".to_string()], Some(f("picks")), &[]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1101: the shape filter reads the stored sizes and the edits' crops: a tall photo is portrait, a quarter turn makes it landscape, and a photo
    /// with no size yet passes under either.
    #[test]
    fn a_shape_filter_follows_the_stored_size_and_the_edit() {
        let (root, cat, _cid, dir) = flagged_shoot("filter-shape");
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        let sized = |f: &str, w: u32, h: u32| storylight_catalog::ExifRow { path: path(f), model: None, exif_json: None, captured_at: None, width: Some(w), height: Some(h) };
        cat.set_exif_rows(&[sized("_T1A9999.png", 3024, 4032), sized("_T1A0001.png", 3024, 4032)]).unwrap();
        cat.develop_set(&path("_T1A0001.png"), r#"{"rotate_quarters":1}"#).unwrap();
        let f = |s: &str| storylight_library::filter::Filter::parse(s).unwrap();
        assert_eq!(filtered_names(&cat, &dir, &f("all|p")).unwrap(), ["_T1A0002.png", "_T1A9999.png"]);
        assert_eq!(filtered_names(&cat, &dir, &f("all|l")).unwrap(), ["_T1A0001.png", "_T1A0002.png"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: `flag` renders exactly the frames with that flag, `exclude` takes some away, and
    /// the two ways of naming frames are not mixed.
    #[test]
    fn render_selects_by_flag_minus_exclude() {
        let (root, cat, _cid, dir) = flagged_shoot("render-select");
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A9999.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A0001.png")).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&path("_T1A0002.png")).unwrap(), -1, Actor::Assistant, SeqId::or_new(None)).unwrap();

        let names = |v: Result<Vec<String>, String>| v.unwrap();
        let flagf = |w: i8| Some(storylight_library::filter::Filter { picks: w == 1, kept: w == 2, unflagged: w == 0, rejects: w == -1, shortlisted: false, orientation: None });
        assert_eq!(names(select_render_frames(&cat, &dir, &[], flagf(1), &[])), ["_T1A0001.png", "_T1A9999.png"]);
        assert_eq!(
            names(select_render_frames(&cat, &dir, &[], flagf(1), &["_t1a0001.PNG".to_string()])),
            ["_T1A9999.png"],
            "exclude matches without regard to case"
        );
        assert_eq!(names(select_render_frames(&cat, &dir, &[], flagf(-1), &[])), ["_T1A0002.png"]);
        let named = ["_T1A0002.png".to_string(), "_T1A9999.png".to_string()];
        assert_eq!(names(select_render_frames(&cat, &dir, &named, None, &["_T1A0002.png".to_string()])), ["_T1A9999.png"]);
        assert!(select_render_frames(&cat, &dir, &named, flagf(1), &[]).unwrap_err().contains("not both"));
        assert!(select_render_frames(&cat, &dir, &[], None, &[]).unwrap_err().contains("flag"));
        assert!(select_render_frames(&cat, &dir, &[], flagf(0), &[]).is_err(), "nothing unflagged: an error, not an empty render");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: frame_list shows every frame's capture time and `sort: time` follows it, not the
    /// name, across the camera's counter wrapping from _T1A9999 to _T1A0001.
    #[test]
    fn frame_list_sorts_by_capture_time_across_a_counter_wrap() {
        let (root, cat, cid, dir) = flagged_shoot("list-time");
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        let at = |f: &str, t: i64| storylight_catalog::LoadedImage { path: path(f), captured_at: Some(t) };
        // Shot in this order: 9999, then the counter wraps to 0001, 0002.
        cat.load_images(&[at("_T1A9999.png", 1_700_000_000), at("_T1A0001.png", 1_700_000_060), at("_T1A0002.png", 1_700_000_120)]).unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let order = |t: &str| -> Vec<String> {
            t.lines().filter(|l| l.starts_with("_T1A")).map(|l| l.split(" | ").next().unwrap().to_string()).collect()
        };
        let (by_name, e) = call(&ctx, "frame_list", json!({"collection_id": cid}));
        assert!(!e, "{by_name}");
        assert_eq!(order(&by_name), ["_T1A0001.png", "_T1A0002.png", "_T1A9999.png"], "the default stays filename order");
        let (by_time, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "sort": "time"}));
        assert!(!e, "{by_time}");
        assert_eq!(order(&by_time), ["_T1A9999.png", "_T1A0001.png", "_T1A0002.png"], "shoot order: the wrap does not reorder it");
        assert!(by_time.contains("captured"), "the listing has a capture-time column: {by_time}");
        let first = by_time.lines().find(|l| l.starts_with("_T1A9999")).unwrap();
        assert!(first.contains("20"), "the row carries the time: {first}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "sort": "sideways"}));
        assert!(e && t.contains("sort"), "an unknown sort is refused: {t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: an out_dir that would make a path past 240 characters is refused with the reason,
    /// and a normal one is not.
    #[test]
    fn render_refuses_a_too_long_out_dir() {
        let short = std::path::Path::new(r"C:\albums\june");
        assert!(check_render_path(short, 20, true).is_ok());
        let long = std::path::PathBuf::from(format!(r"C:\{}", "deeply-nested-folder\\".repeat(11)));
        let msg = check_render_path(&long, 20, true).unwrap_err();
        assert!(msg.contains("too long") && msg.contains("240"), "{msg}");
        // The file name counts: a path that is fine for a short name is too long for a long one.
        let edge = std::path::PathBuf::from(format!(r"C:\{}x", "d\\".repeat(110)));
        assert!(check_render_path(&edge, 4, false).is_ok());
        assert!(check_render_path(&edge, 40, false).is_err());
        // The default folder is short and carries the collection's name, safe for a path.
        let d = default_render_dir("Forest: Photo/Shoot?");
        assert!(d.ends_with("Forest- Photo-Shoot-"), "{}", d.display());
        assert!(d.to_string_lossy().chars().count() < 200);
    }

    /// #639: above 20 frames the reply is a summary and manifest.json lists every file with its
    /// size; at or below 20 (or with verbose) each file is listed with its size; a second render
    /// into the folder adds to the manifest.
    #[test]
    fn render_reply_summarizes_above_twenty_and_the_manifest_lists_every_file() {
        let root = std::env::temp_dir().join(format!("sl-mcp-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let out = root.to_string_lossy().into_owned();
        let files = |n: usize, edge: u32| -> Vec<RenderedFile> {
            (0..n)
                .map(|i| RenderedFile {
                    path: root.join(format!("f{i:03}-{edge}.jpg")).to_string_lossy().into_owned(),
                    source: format!("f{i:03}.CR3"),
                    w: edge,
                    h: edge * 2 / 3,
                    bytes: 300 * 1024,
                    quality: Some(82),
                })
                .collect()
        };
        let report = |files: Vec<RenderedFile>, frames: usize, summary: bool| RenderReport {
            out: out.clone(),
            edges: vec![1600],
            frames,
            files,
            not_enlarged: vec![],
            over_budget: vec![],
            failed: vec![("bad.CR3".into(), "no device".into())],
            held_back: vec![],
            scores: vec![],
            min_score: None,
            max_kb: Some(300),
            quality: 100,
            manifest: Some(root.join("manifest.json").to_string_lossy().into_owned()),
            manifest_error: None,
            summary,
        };

        let many = files(25, 1600);
        write_manifest(&root, &many).unwrap();
        let m: Value = serde_json::from_str(&std::fs::read_to_string(root.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m["files"].as_object().unwrap().len(), 25, "every file is in the manifest");
        assert_eq!(m["files"]["f007-1600.jpg"], json!({"w": 1600, "h": 1066, "kb": 300, "source": "f007.CR3", "quality": 82}));
        let summary = render_reply(&report(many, 26, true));
        assert!(summary.lines().count() < 8, "a summary is a few lines, not one per file: {summary}");
        assert!(summary.contains("25 file(s)") && summary.contains("7.3 MB") && summary.contains("1600"), "{summary}");
        assert!(summary.contains("quality used 82-82") && summary.contains("manifest.json"), "{summary}");
        assert!(summary.contains("bad.CR3 | no device"), "failures are named: {summary}");
        assert!(!summary.contains("f007"), "files are not listed: {summary}");

        let listed = render_reply(&report(files(3, 1600), 4, false));
        assert!(listed.contains("f002-1600.jpg | 1600x1066 | q82 | 300 KB"), "each file has its pixel size: {listed}");

        // A second render into the same folder adds to the manifest.
        write_manifest(&root, &files(2, 480)).unwrap();
        let m: Value = serde_json::from_str(&std::fs::read_to_string(root.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m["files"].as_object().unwrap().len(), 27, "the earlier files are kept");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: through the tool, on the GPU: `long_edges` writes every size from ONE develop of
    /// each frame, `max_kb` and `quality` make smaller files and report the quality used, and
    /// `flag` renders exactly the picks minus `exclude`.
    #[test]
    fn render_frames_sizes_quality_and_flag_through_the_tool() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("render_frames_sizes_quality_and_flag_through_the_tool") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-mcp-render-639-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        // Noisy enough that the JPEG size moves with the quality.
        for f in ["a.png", "b.png", "c.png"] {
            image::RgbImage::from_fn(640, 480, |x, y| {
                let n = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) as u8;
                image::Rgb([n, n.wrapping_add(x as u8), n.wrapping_mul(3).wrapping_add(y as u8)])
            })
            .save(coll.join(f))
            .unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, dir, _) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let size = |out: &str, f: &str| image::image_dimensions(root.join(out).join(f)).unwrap();
        let bytes = |out: &str, f: &str| std::fs::metadata(root.join(out).join(f)).unwrap().len();
        let run = |out: &str, extra: Value| {
            let mut args = json!({"collection_id": cid, "out_dir": root.join(out).to_string_lossy()});
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            call(&ctx, "frame_render", args)
        };

        // Two sizes, one develop per frame.
        let before = RENDER_DEVELOPS.load(std::sync::atomic::Ordering::SeqCst);
        let (t, e) = run("sizes", json!({"filenames": ["a.png", "b.png"], "long_edges": [480, 320]}));
        assert!(!e, "{t}");
        assert_eq!(RENDER_DEVELOPS.load(std::sync::atomic::Ordering::SeqCst) - before, 2, "one develop per frame, not per size: {t}");
        assert_eq!(size("sizes", "a-480.jpg"), (480, 360), "{t}");
        assert_eq!(size("sizes", "a-320.jpg"), (320, 240), "{t}");
        assert_eq!(size("sizes", "b-480.jpg"), (480, 360));
        assert!(t.contains("a-320.jpg | 320x240"), "the reply gives each file's pixel size: {t}");

        // Quality and a size budget.
        let (t, e) = run("q100", json!({"filenames": ["a.png"], "long_edge": 512}));
        assert!(!e, "{t}");
        let (t, e) = run("q60", json!({"filenames": ["a.png"], "long_edge": 512, "quality": 60}));
        assert!(!e, "{t}");
        assert!(bytes("q60", "a.jpg") < bytes("q100", "a.jpg"), "a lower quality is a smaller file");
        let budget_kb = bytes("q100", "a.jpg") / 1024 / 2;
        let (t, e) = run("kb", json!({"filenames": ["a.png"], "long_edge": 512, "max_kb": budget_kb}));
        assert!(!e, "{t}");
        let q = t.split(" | q").nth(1).and_then(|s| s.split(' ').next()).and_then(|s| s.parse::<u8>().ok());
        assert!(q.is_some_and(|q| (60..100).contains(&q)), "the reply gives the quality used: {t}");
        assert!(bytes("kb", "a.jpg") <= (budget_kb + 1) * 1024 || t.contains("Over max_kb"), "the file fits, or the reply says it could not: {t}");
        let (t, e) = run("impossible", json!({"filenames": ["a.png"], "long_edge": 512, "max_kb": 1}));
        assert!(!e && t.contains("Over max_kb 1") && t.contains("| q60 |"), "a budget it cannot meet is written at 60 and said: {t}");

        // By flag, minus exclude.
        let path = |f: &str| pathkey::canon(&format!("{}/{f}", dir.trim_end_matches(['/', '\\'])));
        for f in ["a.png", "b.png"] {
            cat.set_flag(&storylight_ingest::location::File::parse(&path(f)).unwrap(), 1, Actor::Assistant, SeqId::or_new(None)).unwrap();
        }
        let (t, e) = run("picks", json!({"flag": "pick", "exclude": ["b.png"], "long_edge": 256}));
        assert!(!e, "{t}");
        assert!(root.join("picks").join("a.jpg").exists() && !root.join("picks").join("b.jpg").exists() && !root.join("picks").join("c.jpg").exists(), "{t}");
        assert!(root.join("picks").join("manifest.json").exists());

        // A dry run (#646): `settings` on top of the stored edit, and nothing written to the catalog.
        let mean = |out: &str, f: &str| -> f64 {
            let img = image::open(root.join(out).join(f)).unwrap().to_rgb8();
            img.pixels().map(|p| p.0.iter().map(|c| *c as f64).sum::<f64>() / 3.0).sum::<f64>() / (img.width() * img.height()) as f64
        };
        let library = || cat.history_list(crate::commands::history::LIBRARY, 500).unwrap().len();
        let steps = library();
        let (t, e) = run("dry-plain", json!({"filenames": ["a.png"], "long_edge": 256}));
        assert!(!e, "{t}");
        let (t, e) = run("dry-bright", json!({"filenames": ["a.png"], "long_edge": 256, "settings": {"exposure": 1.5}}));
        assert!(!e, "{t}");
        assert!(mean("dry-bright", "a.jpg") > mean("dry-plain", "a.jpg") + 10.0, "the settings are in the picture: {} against {}", mean("dry-bright", "a.jpg"), mean("dry-plain", "a.jpg"));
        assert!(t.contains("Dry run") && t.contains("Nothing was saved"), "the reply says it saved nothing: {t}");
        assert!(cat.develop_get(&path("a.png")).unwrap().is_none(), "no edit was stored");
        assert_eq!(library(), steps, "no history step was made");
        // on top of a stored edit: the stored values stay unless the settings name them
        cat.develop_set(&path("a.png"), &json!({"contrast": 40}).to_string()).unwrap();
        let (t, e) = run("dry-keeps", json!({"filenames": ["a.png"], "long_edge": 256, "settings": {"exposure": 1.5}}));
        assert!(!e, "{t}");
        assert!(mean("dry-keeps", "a.jpg") > mean("dry-plain", "a.jpg") + 5.0, "{t}");
        assert_eq!(cat.develop_get(&path("a.png")).unwrap().map(|(j, _)| serde_json::from_str::<Value>(&j).unwrap()["exposure"].as_f64().unwrap_or(0.0)), Some(0.0), "the stored edit is as it was");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #639: with no out_dir and a filenames/flag mix-up, the tool says what is wrong.
    #[test]
    fn render_frames_arguments_are_checked() {
        let (root, cat, cid, _dir) = flagged_shoot("render-flag-args");
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid}));
        assert!(e && t.contains("flag"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["_T1A0001.png"], "flag": "pick"}));
        assert!(e && t.contains("not both"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "flag": "sparkly"}));
        assert!(e && t.contains("pick"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["_T1A0001.png"], "long_edges": [100, 200, 300, 400, 500]}));
        assert!(e && t.contains("1 to 4"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["_T1A0001.png"], "settings": {"wibble": 1}}));
        assert!(e && t.contains("wibble"), "an unknown setting is named and nothing is rendered (#646): {t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["_T1A0001.png"], "settings": {}}));
        assert!(e && t.contains("settings"), "an empty settings object is refused: {t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #623: histogram_get measures the picture as developed. A grey ramp comes back as a ramp, an
    /// exposure push moves it up and clips more of the top, and `edited: false` measures the
    /// photo without its edit. (The measuring itself is tested in `storylight_library::histogram`.)
    #[test]
    fn histogram_get_measures_the_picture_as_developed() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("histogram_get_measures_the_picture_as_developed") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-mcp-histogram-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for f in ["ramp.png", "pushed.png"] {
            image::RgbImage::from_fn(256, 16, |x, _| image::Rgb([x as u8; 3])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let spelled = coll.join("pushed.png").to_string_lossy().replace('\\', "/");
        cat.develop_set(&spelled, &json!({"exposure": 1.0}).to_string()).unwrap();

        let get = |names: Value, extra: Value| -> Value {
            let mut args = json!({"collection_id": cid, "filenames": names, "long_edge": 256});
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let (t, e) = call(&ctx, "histogram_get", args);
            assert!(!e, "{t}");
            serde_json::from_str(&t).unwrap()
        };
        let both = get(json!(["ramp.png", "pushed.png"]), json!({}));
        let (ramp, pushed) = (&both["photos"][0]["histogram"], &both["photos"][1]["histogram"]);
        assert_eq!(both["photos"][0]["filename"], "ramp.png", "in the order asked");
        let p50 = |h: &Value| h["p50"].as_f64().unwrap();
        assert!((p50(ramp) - 127.0).abs() < 14.0, "a ramp's middle is the middle: {ramp}");
        assert!(p50(pushed) > p50(ramp) + 25.0, "+1 EV raises the middle: {} vs {}", p50(pushed), p50(ramp));
        assert!(
            pushed["clipped_high"][0].as_f64().unwrap() > ramp["clipped_high"][0].as_f64().unwrap() + 0.1,
            "and clips more of the top: {} vs {}",
            pushed["clipped_high"],
            ramp["clipped_high"]
        );
        let bare = get(json!(["pushed.png"]), json!({"edited": false}));
        assert!((p50(&bare["photos"][0]["histogram"]) - p50(ramp)).abs() < 3.0, "edited:false ignores the edit: {bare}");
        assert_eq!(bare["photos"][0]["edited"], false);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #646: a face or person box is in fractions of the upright frame; on the developed picture it is in
    /// fractions of the crop. A box the crop removes is gone.
    #[test]
    fn a_box_follows_the_crop_and_a_cropped_away_box_is_gone() {
        let same = |a: [f32; 4], b: [f32; 4]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(same(box_on_picture([0.3, 0.3, 0.7, 0.7], [0.0; 4]).unwrap(), [0.3, 0.3, 0.7, 0.7]), "no crop: the box as it is");
        // 20% off the left and top: (0.3 - 0.2) / 0.8 = 0.125 and (0.7 - 0.2) / 0.8 = 0.625
        assert!(same(box_on_picture([0.3, 0.3, 0.7, 0.7], [0.2, 0.2, 0.0, 0.0]).unwrap(), [0.125, 0.125, 0.625, 0.625]));
        // half the box cut off by the right inset is clipped to the picture
        assert!(same(box_on_picture([0.5, 0.1, 0.9, 0.3], [0.0, 0.0, 0.3, 0.0]).unwrap(), [0.5 / 0.7, 0.1, 1.0, 0.3]));
        assert!(box_on_picture([0.0, 0.0, 0.1, 0.1], [0.2, 0.2, 0.0, 0.0]).is_none(), "cropped away");
        assert!(box_on_picture([0.3, 0.3, 0.7, 0.7], [0.6, 0.0, 0.5, 0.0]).is_none(), "a crop with no area has no box");
    }

    /// #935, #1093: a region's `box` is in the unit every tool takes (long-edge proportions of the full-size photo), so an agent that copies it into
    /// another tool gets the right place; the developed picture's box is `box_in_crop`, and the old `box_photo` is gone.
    #[test]
    fn a_region_box_is_the_unit_every_tool_takes() {
        let root = std::env::temp_dir().join(format!("sl-mcp-regionbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        image::RgbImage::new(8, 8).save(coll.join("a.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let p = coll.join("a.png").to_string_lossy().into_owned();
        cat.transaction(|tx| tx.set_exif(&p, None, None, None, Some(6000), Some(4000))).unwrap();
        let frame = photo_frame(&cat, &p);
        // a face at x 0.2..0.4, y 0.25..0.5 of the photo; the crop keeps x 0.1..0.9, so on the developed picture it is x 0.125..0.375
        let whole = [0.2f32, 0.25, 0.4, 0.5];
        let on = box_on_picture(whole, [0.1, 0.0, 0.1, 0.0]).unwrap();
        let fields = box_fields(whole, on, frame);
        assert!(fields.get("box_photo").is_none(), "no old name is kept: {fields}");
        let b: Vec<f64> = fields["box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert_eq!(b, vec![0.2, 0.166667, 0.4, 0.333333], "box is long-edge proportions of the full-size photo (6000 px is 1.0), 6 decimals: {fields}");
        let in_crop: Vec<f64> = fields["box_in_crop"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert!((in_crop[0] - 0.125).abs() < 1e-5 && (in_crop[2] - 0.375).abs() < 1e-5, "box_in_crop is of the developed picture: {fields}");
        assert_eq!(fields["box_pixels"], json!([1200.0, 1000.0, 2400.0, 2000.0]), "{fields}");
        // and `box` goes straight into a tool that takes a box, landing on the same face
        let mut settings = serde_json::Map::new();
        settings.insert("crop_box".into(), fields["box"].clone());
        assert!(masks_from_interface(&cat, &p, &mut settings).is_ok(), "box is accepted as a crop_box as it is: {settings:?}");
        let inset = |k: &str| settings[k].as_f64().unwrap();
        assert!(
            (inset("crop_left") - 0.2).abs() < 1e-3 && (inset("crop_top") - 0.25).abs() < 1e-3 && (inset("crop_right") - 0.6).abs() < 1e-3 && (inset("crop_bottom") - 0.5).abs() < 1e-3,
            "the crop lands on the face (insets from each edge): {settings:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #646: a region is measured inside its box only.
    #[test]
    fn a_region_is_measured_inside_its_box() {
        // 100 x 100: black, with a 40 x 40 square of 200 at (30, 30)
        let rgb: Vec<u8> = (0..100 * 100).flat_map(|i| if (30..70).contains(&(i % 100)) && (30..70).contains(&(i / 100)) { [200u8; 3] } else { [0u8; 3] }).collect();
        let inside = measure_box(100, 100, &rgb, [0.3, 0.3, 0.7, 0.7]).unwrap();
        assert!((inside.mean_rgb[0] - 200.0).abs() < 1.0 && (inside.p50 as f64 - 200.0).abs() < 1.0, "{inside:?}");
        let outside = measure_box(100, 100, &rgb, [0.0, 0.0, 0.2, 0.2]).unwrap();
        assert!(outside.mean_rgb[0] < 1.0, "{outside:?}");
        assert!(measure_box(100, 100, &rgb, [0.5, 0.5, 0.5, 0.5]).is_none(), "an empty box measures nothing");
    }

    /// The argument checks need no graphics device.
    #[test]
    fn histogram_get_checks_its_arguments_before_it_needs_a_gpu() {
        let root = std::env::temp_dir().join(format!("sl-mcp-histogram-args-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        image::RgbImage::new(8, 8).save(coll.join("a.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "histogram_get", json!({"collection_id": cid, "filenames": []}));
        assert!(e && t.contains("1 to 16"), "{t}");
        let many: Vec<String> = (0..17).map(|_| "a.png".to_string()).collect();
        assert!(call(&ctx, "histogram_get", json!({"collection_id": cid, "filenames": many})).1, "too many");
        let (t, e) = call(&ctx, "histogram_get", json!({"collection_id": cid, "filenames": ["a.png", "nope.png"]}));
        assert!(e && t.contains("nope.png"), "a missing photo is named: {t}");
        assert!(call(&ctx, "histogram_get", json!({"filenames": ["a.png"]})).1, "collection_id is required");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The argument checks need no graphics device.
    #[test]
    fn render_frames_checks_its_arguments_before_it_needs_a_gpu() {
        let root = std::env::temp_dir().join(format!("sl-mcp-render-args-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Shoot")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&root.join("Shoot").to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "frame_render", json!({"filenames": ["a.png"]}));
        assert!(e && t.contains("collection_id is required"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid}));
        assert!(e && t.contains("filenames") && t.contains("flag") && t.contains("required"), "{t}");
        let (t, e) = call(&ctx, "frame_render", json!({"collection_id": cid, "filenames": ["a.png"], "out_dir": "relative/folder"}));
        assert!(e && t.contains("absolute"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Flags are found whatever the spelling of the frame's path: separators,
    /// case, a sheet that mixes folders.
    #[test]
    fn flags_show_in_the_listing_the_metrics_and_the_sheet_whatever_the_path_spelling() {
        let root = std::env::temp_dir().join(format!("sl-mcp-flags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for (f, v) in [("A.png", 90u8), ("b.png", 140), ("c.png", 200)] {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([v, (x * 3) as u8, (y * 4) as u8])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        // Flagged the way the app does it: by the canonical key.
        cat.set_flag(&storylight_ingest::location::File::parse(&pathkey::canon(&coll.join("A.png").to_string_lossy())).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&pathkey::canon(&coll.join("b.png").to_string_lossy())).unwrap(), -1, Actor::User, SeqId::next()).unwrap();

        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "pick"}));
        assert!(!e, "{t}");
        assert!(t.contains("A.png | pick"), "the pick is listed as a pick: {t}");
        assert!(!t.contains("b.png"), "a filter on picks leaves the reject out: {t}");
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": cid}));
        assert!(t.contains("A.png | pick") && t.contains("b.png | reject"), "both flags show without a filter: {t}");
        // #1073: a Keep lists as a keep, filters as 'keep', and is not a pick.
        cat.set_flag(&storylight_ingest::location::File::parse(&pathkey::canon(&coll.join("c.png").to_string_lossy())).unwrap(), 2, Actor::User, SeqId::next()).unwrap();
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "keep"}));
        assert!(!e && t.contains("c.png | keep") && !t.contains("A.png") && !t.contains("b.png"), "{t}");
        let (t, _) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "pick"}));
        assert!(!t.contains("c.png"), "a Keep is not a pick: {t}");
        // MCP-27: a filter that is not a flag is refused, not read as "any"; "any" and "unflagged" are what they say.
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "sparkly"}));
        assert!(e && t.contains("sparkly") && t.contains("undecided"), "{t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "any"}));
        assert!(!e && t.contains("A.png") && t.contains("b.png"), "{t}");
        let (t, e) = call(&ctx, "frame_list", json!({"collection_id": cid, "flag": "unflagged"}));
        assert!(!e && !t.contains("A.png | pick") && !t.contains("b.png | reject"), "{t}");

        let (t, e) = call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["A.png", "b.png"]}));
        assert!(!e, "{t}");
        assert!(t.contains("flag: pick") && t.contains("flag: reject"), "the metrics carry the flags: {t}");

        // The sheet's tiles are drawn with their marks (sheet_get in sample mode).
        let dir = coll.to_string_lossy().into_owned();
        let paths: Vec<String> = ["A.png", "b.png"].iter().map(|f| format!("{dir}/{f}")).collect();
        assert_eq!(sheet_flags(&cat, &paths), vec![1, -1], "the sheet reads each frame's flag");
        cache.assert_cached_only_here();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1091: every `sheet_get` tile is the photo as it is NOW: a render that exists is used, a missing one is drawn for the call (and the reply says how many),
    /// and a photo that can't be drawn is named with the reason and is a placeholder, never the camera's JPEG.
    #[test]
    fn sheet_get_draws_what_is_missing_and_names_what_it_cannot_draw() {
        use base64::Engine;
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("sheet_get_draws_what_is_missing") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-mcp-sheetkind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for f in ["a.png", "b.png"] {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([200, (x * 3) as u8, (y * 4) as u8])).save(coll.join(f)).unwrap();
        }
        std::fs::write(coll.join("bad.png"), b"not a picture").unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let ask = |names: Value| {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"sheet_get","arguments":{"collection_id": cid, "filenames": names, "tile": 120}}});
            respond(&msg, &ctx).unwrap()["result"].clone()
        };
        // a.png has a render (solid green): its tile is that picture and is not drawn again; b.png has none: it is drawn now.
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let green = storylight_ingest::export_file::encode_jpeg(&[0u8, 255, 0].repeat(64 * 48), 64, 48, 90, &Default::default()).unwrap();
        crate::rendered::put_current_for_test(&cat, &a, &green);
        let r = ask(json!(["a.png", "b.png"]));
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("2 as the photos are now") && text.contains("1 drawn fresh") && !text.contains("thumb-embedded") && !text.contains("camera's own JPEG"), "{text}");
        let jpeg = base64::engine::general_purpose::STANDARD.decode(r["content"][1]["data"].as_str().unwrap()).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        let p = img.get_pixel(14 + 30, 44 + 14 + 20);
        assert!(p[1] > 200 && p[0] < 80, "the first tile is the render: {p:?}");
        // original: true is the raw with no edits, drawn fresh, and says so
        let a_edit = coll.join("b.png").to_string_lossy().replace('\\', "/");
        cat.develop_set(&a_edit, &json!({"exposure": 2.0}).to_string()).unwrap();
        let ask_original = |names: Value| {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"sheet_get","arguments":{"collection_id": cid, "filenames": names, "tile": 120, "original": true}}});
            respond(&msg, &ctx).unwrap()["result"].clone()
        };
        let r = ask_original(json!(["b.png"]));
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("1 ORIGINALS"), "{text}");
        // a photo that can't be drawn is named with its reason
        let r = ask(json!(["a.png", "bad.png"]));
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Not drawn") && text.contains("bad.png:") && text.contains("1 as the photos are now"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #623: `crop_get` with `filenames` returns ONE image whose panels are the same region of each
    /// frame, whatever the frames' sizes. The frames are a test pattern whose red is the position
    /// across and green the position down, so each panel's middle says what part it was cut from.
    #[test]
    fn crop_get_across_frames_returns_one_image_of_the_same_region_of_each() {
        use base64::Engine;
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609, #888)
        let root = std::env::temp_dir().join(format!("sl-mcp-crops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        for (f, w, h) in [("a.png", 320u32, 240u32), ("b.png", 640, 480), ("c.png", 400, 400)] {
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, 40])).save(coll.join(f)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };

        // #935: x and y are long-edge proportions; the photo sizes let the reply say the box in pixels too
        for (f, w, h) in [("a.png", 320u32, 240u32), ("b.png", 640, 480), ("c.png", 400, 400)] {
            let p = coll.join(f).to_string_lossy().into_owned();
            cat.transaction(|tx| tx.set_exif(&p, None, None, None, Some(w), Some(h))).unwrap();
        }
        let ask = |args: Value| {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":args}});
            respond(&msg, &ctx).unwrap()["result"].clone()
        };
        let r = ask(json!({"collection_id": cid, "filenames": ["a.png", "b.png", "c.png"], "x": 0.25, "y": 0.5625, "size": 64}));
        assert_ne!(r["isError"], json!(true), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("1. a.png") && text.contains("2. b.png") && text.contains("3. c.png"), "numbered like a sheet: {text}");
        assert_eq!(r["content"].as_array().unwrap().len(), 2, "one text and ONE image");
        let jpeg = base64::engine::general_purpose::STANDARD.decode(r["content"][1]["data"].as_str().unwrap()).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        // 3 panels of 64 px in 3 columns (default_cols(3) = 2: two rows).
        let (pad, header, label) = (14u32, 44u32, 30u32);
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            let (col, row) = (i as u32 % 2, i as u32 / 2);
            let p = img.get_pixel(pad + col * (64 + pad) + 40, header + pad + row * (64 + label + pad) + 40);
            // 40 px into a 64 px panel is a little right of and below the spot asked for; the
            // pattern changes by 255/w per pixel, so allow the width of that offset plus JPEG.
            let w = [320.0, 640.0, 400.0][i];
            let h = [240.0, 480.0, 400.0][i];
            let (want_r, want_g) = (255.0 * 0.25 + 8.0 * 255.0 / w, 255.0 * 0.75 + 8.0 * 255.0 / h);
            assert!((p[0] as f32 - want_r).abs() < 14.0 && (p[1] as f32 - want_g).abs() < 14.0, "panel {name}: {p:?} want about ({want_r:.0}, {want_g:.0})");
        }
        // A missing frame, too many frames and both forms are refused, naming the problem.
        let bad = ask(json!({"collection_id": cid, "filenames": ["a.png", "nope.png"]}));
        assert!(bad["isError"] == json!(true) && bad["content"][0]["text"].as_str().unwrap().contains("nope.png"), "{bad}");
        let many: Vec<String> = (0..9).map(|_| "a.png".to_string()).collect();
        assert_eq!(ask(json!({"collection_id": cid, "filenames": many}))["isError"], json!(true), "more than 8 frames");
        assert_eq!(ask(json!({"collection_id": cid, "filename": "a.png", "filenames": ["b.png"]}))["isError"], json!(true), "filename and filenames");
        // One frame by `filename` is the loupe it always was: one image, no panel number.
        let one = ask(json!({"collection_id": cid, "filename": "a.png"}));
        assert!(one["content"][0]["text"].as_str().unwrap().starts_with("a.png - a "), "{one}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #646: `crop_get` cuts from the developed photo (edits shown) and says `thumb-generated`; with
    /// `kind: thumb-embedded` is gone (#1091); a crop never leaves a window engine kept.
    #[test]
    fn crop_get_shows_the_developed_photo_and_names_its_kind() {
        use base64::Engine;
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("crop_get_shows_the_developed_photo_and_names_its_kind") {
            return;
        }
        crate::export::release_window_engine();
        let root = std::env::temp_dir().join(format!("sl-mcp-cropkind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        image::RgbImage::from_pixel(256, 192, image::Rgb([60, 60, 60])).save(coll.join("dark.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let spelled = coll.join("dark.png").to_string_lossy().replace('\\', "/");
        cat.develop_set(&spelled, &json!({"exposure": 2.0}).to_string()).unwrap();
        let middle = |kind: Option<&str>| -> (String, u8) {
            let mut args = json!({"collection_id": cid, "filename": "dark.png", "size": 64});
            if let Some(k) = kind {
                args["kind"] = json!(k);
            }
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":args}});
            let r = respond(&msg, &ctx).unwrap()["result"].clone();
            assert_ne!(r["isError"], json!(true), "{r}");
            let jpeg = base64::engine::general_purpose::STANDARD.decode(r["content"][1]["data"].as_str().unwrap()).unwrap();
            let img = image::load_from_memory(&jpeg).unwrap().to_rgb8();
            (r["content"][0]["text"].as_str().unwrap().to_string(), img.get_pixel(32, 32)[0])
        };
        let (text, developed) = middle(None);
        assert!(text.contains("thumb-generated") && text.contains("64x64"), "{text}");
        assert!(!crate::export::window_engine_kept(), "a crop does not keep full-view's engine");
        assert!(developed > 60 + 40, "+2 EV shows in the crop (the plain photo is 60): {developed}");
        // original: true is the raw with no edits: the +2 EV is not in it, and the reply says so
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":{"collection_id": cid, "filename": "dark.png", "size": 64, "original": true}}});
        let r = respond(&msg, &ctx).unwrap()["result"].clone();
        assert_ne!(r["isError"], json!(true), "{r}");
        assert!(r["content"][0]["text"].as_str().unwrap().contains("ORIGINAL"), "{r}");
        let jpeg = base64::engine::general_purpose::STANDARD.decode(r["content"][1]["data"].as_str().unwrap()).unwrap();
        let orig = image::load_from_memory(&jpeg).unwrap().to_rgb8().get_pixel(32, 32)[0];
        assert!(developed > orig + 40, "the original shows no edit: edited {developed}, original {orig}");
        let gone = respond(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":{"collection_id": cid, "filename": "dark.png", "kind": "thumb-embedded"}}}), &ctx).unwrap()["result"].clone();
        assert_eq!(gone["isError"], json!(true), "the camera's JPEG is not a kind any more (#1091): {gone}");
        assert!(gone["content"][0]["text"].as_str().unwrap().contains("gone"), "{gone}");
        let bad = respond(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":{"collection_id": cid, "filename": "dark.png", "kind": "thumb-raw"}}}), &ctx).unwrap()["result"].clone();
        assert_eq!(bad["isError"], json!(true), "thumb-raw is internal, not a kind to ask for: {bad}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #162: with no x/y the loupe is centred on the camera's AF point (a CR3's maker notes), else the largest face, else the
    /// middle; and the reply says which one it used.
    #[test]
    fn the_loupe_with_no_xy_centres_on_the_af_point_else_the_largest_face_else_the_middle() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("the_loupe_with_no_xy") {
            return;
        }
        use storylight_ingest::afpoint::fixture::{af_info, cr3};
        let root = std::env::temp_dir().join(format!("sl-mcp-loupe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // The AF point: point 0 of a 9 x 9 grid is up and left of the middle; the frame is shot upright, then on its side.
        let upright = root.join("with_af.CR3");
        std::fs::write(&upright, cr3(1, Some(af_info(9, 9, &[0], &[])))).unwrap();
        let ((x, y), how) = default_loupe_centre(&upright);
        assert!((x - (0.5 - 816.0 / 8192.0)).abs() < 0.01 && (y - (0.5 - 800.0 / 5464.0)).abs() < 0.01, "{x} {y}");
        assert!(how.contains("AF point"), "{how}");
        let on_its_side = root.join("with_af_turned.CR3");
        std::fs::write(&on_its_side, cr3(6, Some(af_info(9, 9, &[0], &[])))).unwrap();
        let ((tx, ty), _) = default_loupe_centre(&on_its_side);
        assert!((tx - (1.0 - y)).abs() < 0.01 && (ty - x).abs() < 0.01, "a frame turned a quarter turns its AF point: {tx} {ty}");
        // No AF record in the file: the file has no point, so the faces decide; without any, the middle.
        let bare = root.join("no_af.CR3");
        std::fs::write(&bare, cr3(1, None)).unwrap();
        assert_eq!(default_loupe_centre(&bare), ((0.5, 0.5), loupe_centre_from(None, &[]).1), "no AF point, nothing stored for it: the middle");
        let faces = [[0.2, 0.1, 0.4, 0.3], [0.6, 0.6, 0.7, 0.7]];
        let ((fx, fy), how) = loupe_centre_from(None, &faces);
        assert!((fx - 0.3).abs() < 1e-6 && (fy - 0.2).abs() < 1e-6 && how.contains("largest face"), "the first (largest) face: {fx} {fy} {how}");
        let ((ax, ay), how) = loupe_centre_from(Some((0.8, 0.4)), &faces);
        assert!((ax, ay) == (0.8, 0.4) && how.contains("AF point"), "the AF point wins over a face: {how}");
        let (_, how) = loupe_centre_from(None, &[]);
        assert!(how.contains("middle of the frame"), "{how}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #162: the reply of `crop_get` says what the crop is centred on; x/y given means "where you asked".
    #[test]
    fn crop_get_says_what_it_centred_on() {
        let _own = crate::export::engine_test_lock();
        let root = std::env::temp_dir().join(format!("sl-mcp-loupe-reply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        image::RgbImage::from_pixel(256, 192, image::Rgb([60, 60, 60])).save(coll.join("plain.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let plain = coll.join("plain.png").to_string_lossy().into_owned();
        cat.transaction(|tx| tx.set_exif(&plain, None, None, None, Some(256), Some(192))).unwrap();
        let ask = |extra: Value| -> String {
            let mut args = json!({"collection_id": cid, "filename": "plain.png", "size": 64});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"crop_get","arguments":args}});
            let r = respond(&msg, &ctx).unwrap()["result"].clone();
            assert_ne!(r["isError"], json!(true), "{r}");
            r["content"][0]["text"].as_str().unwrap().to_string()
        };
        let none = ask(json!({}));
        assert!(none.contains("Centred on the middle of the frame"), "a PNG has no AF point and nothing found: {none}");
        let asked = ask(json!({"x": 0.25, "y": 0.5}));
        assert!(asked.contains("Centred where you asked"), "{asked}");
        let one = ask(json!({"x": 0.9}));
        assert!(one.contains("Centred where you asked"), "one of x/y given is still the caller's choice: {one}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #648: the tool refuses what it cannot place before it asks the bus for anything.
    #[test]
    fn develop_wb_eyedropper_run_checks_its_arguments() {
        let root = std::env::temp_dir().join(format!("sl-mcp-wbargs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        image::RgbImage::from_pixel(32, 32, image::Rgb([120, 120, 120])).save(coll.join("a.png")).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let a_png = coll.join("a.png").to_string_lossy().into_owned();
        cat.transaction(|tx| tx.set_exif(&a_png, None, None, None, Some(32), Some(32))).unwrap();
        let (t, e) = call(&ctx, "develop_wb_eyedropper_run", json!({"collection_id": cid, "filename": "nope.png", "x": 0.5, "y": 0.5}));
        assert!(e && t.contains("nope.png"), "{t}");
        let (t, e) = call(&ctx, "develop_wb_eyedropper_run", json!({"collection_id": cid, "filename": "a.png", "x": 0.5}));
        assert!(e && t.contains("y is required"), "{t}");
        // #935: a spot is a long-edge proportion: pixels (or anything off the photo) are refused with the bounds named, before the bus
        let (t, e) = call(&ctx, "develop_wb_eyedropper_run", json!({"collection_id": cid, "filename": "a.png", "x": 16, "y": 16}));
        assert!(e && t.contains("long-edge proportions") && t.contains("units_convert"), "{t}");
        let (t, e) = call(&ctx, "develop_hue_get", json!({"collection_id": cid, "filename": "a.png", "x": 0.5, "y": -0.1}));
        assert!(e && t.contains("long-edge proportions"), "{t}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `frame_analysis_get` returns the grouped report for a real frame: the
    /// blown-area rows measure the patch in it, the catalog's flag shows, and a
    /// missing file is named rather than failing the call.
    /// #667: a client that cancels while frame_metrics_get or frame_analysis_get is measuring stops it before the next frame, with the
    /// cancelled answer, and a call afterwards is not poisoned by it.
    #[test]
    fn a_cancelled_measuring_tool_answers_cancelled_between_frames_and_the_next_call_works() {
        let root = std::env::temp_dir().join(format!("sl-mcp-cancel-meas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for n in ["a.png", "b.png"] {
            image::RgbImage::from_fn(200, 150, |x, _| image::Rgb([(x % 250) as u8, 90, 90])).save(coll.join(n)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        for tool in ["frame_metrics_get", "frame_analysis_get"] {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":{"collection_id": cid, "filenames": ["a.png", "b.png"]}}});
            let flag = storylight_pipeline::CancelFlag::default();
            flag.set(); // the client cancelled before the first frame was begun
            let r = respond_cancellable(&msg, &ctx, &flag, None).unwrap();
            let res = &r["result"];
            assert_eq!(res["isError"], json!(true), "{tool}: {r}");
            assert_eq!(res["content"][0]["text"].as_str(), Some(CANCELLED), "{tool}");
            // not poisoned: the same call, not cancelled, measures
            let (t, e) = call(&ctx, tool, json!({"collection_id": cid, "filenames": ["a.png", "b.png"]}));
            assert!(!e && t.contains("a.png") && t.contains("b.png"), "{tool} after a cancel: {t}");
        }
        cache.assert_cached_only_here();
        drop(ctx);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #87: screen_get tells Claude about a damaged-and-rebuilt catalog until the user dismisses it, with the same words the banner shows
    /// and the path of the damaged copy; a sound catalog adds nothing.
    #[test]
    fn screen_get_mentions_a_damaged_catalog_until_it_is_dismissed() {
        let root = std::env::temp_dir().join(format!("sl-mcp-damage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let db = root.join("t.slcat");
        std::fs::write(&db, b"this is not a database, it is a long enough run of bytes for sqlite to call it a file that is not a database at all").unwrap();
        let cat = Arc::new(Catalog::open_at(&db, None).unwrap().0);
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let (t, e) = call(&ctx, "screen_get", json!({}));
        assert!(!e, "{t}");
        let note = cat.damage_note().unwrap().expect("the rebuilt catalog left a note");
        assert!(t.contains("Storylight's catalog was damaged") && t.contains(&note.aside), "screen_get says it, with the path of the damaged copy: {t}");
        cat.dismiss_damage_note().unwrap();
        let (t, _) = call(&ctx, "screen_get", json!({}));
        assert!(!t.contains("was damaged"), "dismissed: said no more: {t}");
        drop(ctx);
        drop(cat);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #939: the "processing" cover. The agent's two tools raise and lower it over one photo (the photo in front when no ids are given), the
    /// person's close is told to the agent's next call, the setting off makes both a no-op that says so, and each change is one
    /// `processing.changed` fact for the page.
    #[test]
    fn the_processing_cover_tools_raise_lower_and_tell_the_agent_when_the_person_closed_it() {
        let _l = crate::processing::test_lock();
        let root = std::env::temp_dir().join(format!("sl-mcp-processing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for n in ["a.png", "b.png"] {
            image::RgbImage::from_fn(60, 40, |x, _| image::Rgb([(x % 250) as u8, 90, 90])).save(coll.join(n)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let facts = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let facts_in = facts.clone();
        let _watch = storylight_bus::bus().subscribe(storylight_bus::Filter::exact(crate::processing::TOPIC), move |m| facts_in.lock().unwrap().push(m.payload.clone()));
        // The bus delivers on its own thread (and other tests share it): wait for the next fact, not for an idle bus.
        let seen = std::cell::Cell::new(0usize);
        let settle = || {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while facts.lock().unwrap().len() <= seen.get() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            seen.set(facts.lock().unwrap().len());
        };
        let a = pathkey::canon_keep_case(&coll.join("a.png").to_string_lossy());
        let b = pathkey::canon_keep_case(&coll.join("b.png").to_string_lossy());

        // raised on a named photo, with the agent's label
        let (t, e) = call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "a.png", "label": "Cleaning the sky"}));
        assert!(!e && t.contains("cover is up"), "{t}");
        settle();
        {
            let f = facts.lock().unwrap();
            assert_eq!(f.len(), 1, "one fact: {f:?}");
            assert_eq!((pathkey::canon(f[0]["path"].as_str().unwrap()), f[0]["label"].as_str()), (pathkey::canon(&a), Some("Cleaning the sky")));
        }
        assert!(crate::processing::is_up());
        // lowered
        let (t, e) = call(&ctx, "processing_end", json!({}));
        assert!(!e && t.contains("cover is down"), "{t}");
        settle();
        assert!(facts.lock().unwrap().last().unwrap()["path"].is_null() && !crate::processing::is_up());

        // no ids: the photo in front (#906)
        *ctx.screen.lock().unwrap() = Some(json!({"screen": "develop", "detail": null, "mode": null, "place": {"collection": null, "stack": null, "photo": b, "selection": [], "selected": 0}}).to_string());
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"processing_start","arguments":{}}});
        let r = respond(&msg, &ctx).unwrap();
        let t: String = r["result"]["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
        assert!(r["result"]["isError"] != json!(true) && t.contains("b.png") && t.contains("cover is up"), "the note names the photo it used, then the reply: {t}");
        settle();
        assert_eq!(pathkey::canon(facts.lock().unwrap().last().unwrap()["path"].as_str().unwrap()), pathkey::canon(&b));

        // #1029 S4: the agent's calls on the covered photo are steps on its card, announced before the call and ticked when it returns
        {
            let steps = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
            let steps_in = steps.clone();
            let _w = storylight_bus::bus().subscribe(storylight_bus::Filter::exact(crate::processing::STEP_TOPIC), move |m| steps_in.lock().unwrap().push(m.payload.clone()));
            let wait_for = |n: usize| {
                let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while steps.lock().unwrap().len() < n && std::time::Instant::now() < end {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            };
            call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "b.png"}));
            // the photo in front (b) is the covered one: a call with no ids acts on it and counts
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"frame_metrics_get","arguments":{}}});
            respond(&msg, &ctx).unwrap();
            // a call on the other photo is not a step
            call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["a.png"]}));
            // a call naming it with its ids is
            call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["a.png", "b.png"]}));
            wait_for(4);
            let f = steps.lock().unwrap().clone();
            let seq: Vec<(&str, &str)> = f.iter().map(|x| (x["tool"].as_str().unwrap(), x["state"].as_str().unwrap())).collect();
            assert_eq!(seq, [("frame_metrics_get", "running"), ("frame_metrics_get", "done"), ("frame_metrics_get", "running"), ("frame_metrics_get", "done")], "two steps, each running then done, none for the other photo: {f:?}");
            assert_eq!(f[0]["id"], f[1]["id"]);
            assert_ne!(f[1]["id"], f[2]["id"]);
            assert_eq!(pathkey::canon(f[0]["path"].as_str().unwrap()), pathkey::canon(&b));
            // a call that fails ticks as failed
            let n = f.len();
            let (_, e) = call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["b.png", "missing.png"]}));
            wait_for(n + 2);
            let f = steps.lock().unwrap().clone();
            let last = f.last().unwrap();
            assert!(e && last["state"] == "failed" || !e && last["state"] == "done", "a failing call is failed, never done: error={e} {last:?}");
            // the cover's own tools are never steps
            call(&ctx, "processing_end", json!({}));
            call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "b.png"}));
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(steps.lock().unwrap().len(), f.len(), "processing_start / processing_end add no step");
            call(&ctx, "processing_end", json!({}));
            let (_, _) = call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["b.png"]}));
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(steps.lock().unwrap().len(), f.len(), "no cover up: no step");
            call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "b.png"}));
        }

        // a file that is not in the collection is refused, and nothing is raised for it
        let (t, e) = call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "../x.png"}));
        assert!(e && t.contains("Not found"), "{t}");

        // the person closes it: the agent's next call is told, and raises nothing; the call after is an ordinary start
        assert!(crate::processing::close(std::time::Instant::now()).is_some());
        let (t, e) = call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "b.png"}));
        assert!(!e && t.contains("closed by the user"), "{t}");
        assert!(!crate::processing::is_up(), "and it was not raised again");
        let (t, _) = call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "b.png"}));
        assert!(t.contains("cover is up"), "{t}");

        // the setting off: both tools say so and show nothing
        let mut off = cat.settings();
        off.processing_cover = false;
        cat.save_settings(&off).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300)); // the last start's fact is still on its way
        let n = facts.lock().unwrap().len();
        let (t, e) = call(&ctx, "processing_start", json!({"collection_id": cid, "filename": "a.png"}));
        assert!(!e && t.contains("turned off in Settings"), "{t}");
        let (t, e) = call(&ctx, "processing_end", json!({}));
        assert!(!e && t.contains("turned off in Settings"), "{t}");
        storylight_bus::bus().wait_idle(std::time::Duration::from_secs(5));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(facts.lock().unwrap().len(), n, "no fact while it is off");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #906: screen_get names where the user is (the collection with its id, the stack, the photo in front, the selection), a per-photo tool given
    /// no ids acts on the photo in front and says which, with nothing open it refuses in one sentence, and its ids are not required by its schema.
    #[test]
    fn the_current_photo_is_named_by_screen_get_and_used_by_the_per_photo_tools() {
        let root = std::env::temp_dir().join(format!("sl-mcp-current-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for n in ["a.png", "b.png"] {
            image::RgbImage::from_fn(200, 150, |x, _| image::Rgb([(x % 250) as u8, 90, 90])).save(coll.join(n)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let report = |v: Value| *ctx.screen.lock().unwrap() = Some(v.to_string());

        // Nothing reported, or no photo open: the tool refuses in the one sentence, and screen_get names no photo.
        let (t, e) = call(&ctx, "develop_get", json!({}));
        assert!(e && t == "No photo is open; give collection_id and filenames.", "{t}");
        report(json!({"screen": "collection", "detail": "Shoot", "mode": null, "place": {"collection": cid, "stack": null, "photo": null, "selection": [], "selected": 0}}));
        let (t, _) = call(&ctx, "screen_get", json!({}));
        assert!(t.contains("Open collection: Shoot") && t.contains(&cid) && !t.contains("Photo in front"), "{t}");
        let (t, e) = call(&ctx, "frame_metrics_get", json!({}));
        assert!(e && t == "No photo is open; give collection_id and filenames.", "{t}");

        // A photo in Develop: its own folder says the collection, and screen_get names the photo.
        let a = pathkey::canon_keep_case(&coll.join("a.png").to_string_lossy());
        let b = pathkey::canon_keep_case(&coll.join("b.png").to_string_lossy());
        report(json!({"screen": "develop", "detail": null, "mode": null, "place": {"collection": null, "stack": null, "photo": a, "selection": [], "selected": 0}}));
        let (t, _) = call(&ctx, "screen_get", json!({}));
        assert!(t.starts_with("develop") && t.contains("Open collection: Shoot") && t.contains(&cid) && t.contains("Photo in front: a.png"), "{t}");
        let (t, e) = call(&ctx, "frame_metrics_get", json!({}));
        assert!(!e && t.contains("a.png") && t.contains("Shoot") && t.contains(&cid), "the note names the photo it used: {t}");
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"frame_metrics_get","arguments":{}}});
        let r = respond(&msg, &ctx).unwrap();
        let all: String = r["result"]["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("a.png") && !all.contains("b.png"), "only the photo in front was measured: {all}");

        // Ids given are used as given: the open photo is not mixed in.
        let (t, e) = call(&ctx, "frame_metrics_get", json!({"collection_id": cid, "filenames": ["b.png"]}));
        assert!(!e && t.contains("b.png") && !t.contains("No ids given"), "{t}");

        // A stack's selection, in the library: screen_get lists it (with a count past the cap), and a tool that takes a list uses it when no photo is in front.
        report(json!({"screen": "stack", "detail": "Shoot", "mode": "drawer", "place": {"collection": cid, "stack": "Morning", "photo": null, "selection": [a, b], "selected": 3}}));
        let (t, _) = call(&ctx, "screen_get", json!({}));
        assert!(t.contains("Open stack: Morning") && t.contains("Selected: 3 photo(s): a.png, b.png and 1 more"), "{t}");
        let (t, e) = call(&ctx, "frame_metrics_get", json!({}));
        assert!(!e && t.contains("2 selected photos") && t.contains("a.png") && t.contains("b.png"), "{t}");

        // The schemas: the ids are not required of a per-photo tool, which says what leaving them out means; the history tools, where leaving them
        // out means the library, are untouched.
        let listed = listed_tools();
        let tool = |n: &str| listed.as_array().unwrap().iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n} is not listed")).clone();
        for n in ["develop_get", "histogram_get", "frame_metrics_get", "frame_render", "photo_flag_set"] {
            let t = tool(n);
            let req = t["inputSchema"]["required"].as_array().cloned().unwrap_or_default();
            assert!(!req.iter().any(|r| r == "collection_id" || r == "filenames" || r == "filename"), "{n}: {req:?}");
            assert!(t["description"].as_str().unwrap().contains("Omit collection_id and filename(s) to act on the photo open in the app"), "{n}");
        }
        assert!(!tool("history_list")["description"].as_str().unwrap().contains("Omit collection_id"));
        assert!(!tool("stack_set")["description"].as_str().unwrap().contains("Omit collection_id"));
        assert!(tool("screen_get")["description"].as_str().unwrap().contains("the CURRENT photo"));
        drop(ctx);
        cache.assert_cached_only_here();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn get_frame_analysis_reports_the_blown_patch_and_the_flag() {
        let root = std::env::temp_dir().join(format!("sl-mcp-analysis-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        // The analysis cache goes to a throwaway folder, never the app's.
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        // A white block over a quarter of the frame, on mid grey.
        image::RgbImage::from_fn(800, 600, |x, y| if x < 400 && y < 300 { image::Rgb([255, 255, 255]) } else { image::Rgb([90, 90, 90]) })
            .save(coll.join("a.png"))
            .unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };

        let (t, e) = call(&ctx, "frame_analysis_get", json!({"collection_id": cid, "filenames": ["a.png", "gone.png"]}));
        assert!(!e, "{t}");
        let largest: f64 = t
            .lines()
            .find_map(|l| l.trim().strip_prefix("Largest blown region (preview): "))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no largest-blown row: {t}"));
        assert!((largest - 25.0).abs() < 1.0, "a quarter of the frame is white, got {largest}: {t}");
        assert!(t.contains("Judged on: camera preview"), "a PNG has no raw: judged on its preview, and says so: {t}");
        for section in ["Light", "Detail", "Colour", "Shot", "In your library", "Quality summary"] {
            assert!(t.contains(section), "missing {section}: {t}");
        }
        assert!(t.contains("gone.png: not found"), "{t}");
        assert!(t.contains("Flag: undecided"), "{t}");
        let (_, e) = call(&ctx, "frame_analysis_get", json!({"collection_id": cid, "filenames": []}));
        assert!(e, "no filenames is a tool error");

        analysis_and_search_agree_on_a_frames_tags(&ctx, &coll, &cid);

        cache.assert_cached_only_here();
        drop(ctx);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A frame with people and develop tags: the Analysis report's Tags section
    /// lists exactly the tags search gives it, kind by kind, and search finds
    /// the frame by each of them and by no tag the report doesn't show.
    fn analysis_and_search_agree_on_a_frames_tags(ctx: &McpCtx, coll: &std::path::Path, cid: &str) {
        use storylight_library::presenter::Value as Shown;
        use storylight_library::subjects::{Person, Rect, Subjects};
        let cat = &ctx.catalog;
        let ps = coll.join("a.png").to_string_lossy().into_owned();
        // Dark and flat: underexposed + flat.
        let stats = storylight_library::ImageStats { luma_mean: 40.0, luma_std: 30.0, chroma_mean: 0.2, ..Default::default() };
        cat.set_stats_rows(&[storylight_catalog::StatsRow { path: ps.clone(), stats_json: serde_json::to_string(&stats).unwrap() }])
            .unwrap();
        let person = |x: f32| Person { rect: Rect { x1: x, y1: 0.1, x2: x + 0.2, y2: 0.9 }, score: 0.9, blown: None };
        let two = Subjects { models: "test".into(), provider: "cpu".into(), preview_px: (800, 600), persons: vec![person(0.1), person(0.5)], faces: vec![], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert!(storylight_library::put_subjects_probe(&ps, two), "stored the people");

        let report = storylight_library::presenter::photo_report(&ps, crate::library_cmds::stored_facts(cat, &ps));
        let section = report.sections.iter().find(|s| s.id == "tags").expect("a Tags section");
        let shown: Vec<String> = match section.rows.first().map(|r| &r.value) {
            Some(Some(Shown::Chips(c))) => c.iter().map(|c| c.tag.clone()).collect(),
            Some(None) => vec![],
            other => panic!("tags: {other:?}"),
        };
        // "sky" is the region model's (#789): the test picture is mostly one smooth tone, which it calls sky (it measures when the model is there).
        // Under a test the user's own models folder is not searched (#1053 part 2), so the region model is found only where the repo's own `models` folder is (a worktree has none).
        let mut want = vec!["underexposed", "person", "people", "flat"];
        if storylight_library::subjects::models_dir_for("efficientvit_seg_b1_ade20k_512x768.onnx").is_ok() {
            want.push("sky");
        }
        assert_eq!(shown, want, "problems, people, look; no EXIF stored, so no camera chips");

        let (p, exif, stats) = cat.analysis_under(&coll.to_string_lossy()).unwrap().into_iter().next().expect("the frame's row");
        let edits = cat.tag_edits_under(&coll.to_string_lossy()).unwrap();
        assert_eq!(shown, tags_for(&p, exif.as_deref(), stats.as_deref(), &edits), "the report and search's tags_for agree");
        // search reads the index's tags line (#697), which the passes and a correction keep; here the test does it
        crate::tag_index::refresh_under(cat, &coll.to_string_lossy());
        for tag in &shown {
            let (t, e) = call(ctx, "photo_search", json!({"collection_id": cid, "tag": tag}));
            assert!(!e && t.starts_with("1 photo(s)") && t.contains("a.png"), "search by {tag}: {t}");
        }
        for tag in ["face", "no-people", "overexposed", "wide"] {
            let (t, _) = call(ctx, "photo_search", json!({"collection_id": cid, "tag": tag}));
            assert!(t.starts_with("0 photo(s)"), "{tag} isn't in the report, so search mustn't find it: {t}");
        }
        let (t, _) = call(ctx, "frame_analysis_get", json!({"collection_id": cid, "filenames": ["a.png"]}));
        assert!(t.contains("Detected: person 90% \u{d7}2, people 90% \u{d7}2") && t.contains("Problems: underexposed") && t.contains("Look: flat"), "{t}");
    }

    /// TODO #55b: create -> merge + rename -> dissolve through the MCP tools,
    /// each an assistant-attributed library-history step, and `undo` walks it
    /// back — against a temp catalog with the real mutation receivers.
    fn assistant_stack_edits_round_trip_through_history() {
        let root = std::env::temp_dir().join(format!("sl-mcp-stacks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("shoot");
        std::fs::create_dir_all(&coll).unwrap();
        // #887: these stack edits make the process-wide stacking receiver (registered below, kept for the life of the process) scan this
        // collection in the background, and each scan job writes its signature records into whatever local_data_dir() names when IT writes. With
        // no redirect that was the real folder, or another test's redirected one (the records of these four one-byte files share one content key,
        // so that test then found the name in both). So this holds a redirect of its own, and `_settled` (declared after it, so dropped before it)
        // waits for those scans to end before it lets go.
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for f in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
            std::fs::write(coll.join(f), b"x").unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        let coll_path = pathkey::canon_keep_case(&coll.to_string_lossy());
        // the global bus's receivers for this test only (declared before `_settled`, so dropped after it)
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _lanes = crate::commands::init_on(storylight_bus::bus(), cat.clone());
        struct Settled(String);
        impl Drop for Settled {
            fn drop(&mut self) {
                storylight_bus::bus().wait_idle(std::time::Duration::from_secs(10)); // every request this test sent has been handled
                crate::stacking::wait_idle(&self.0); // and the grouping it started has ended
            }
        }
        let _settled = Settled(coll_path.clone());
        cat.collection_add(&coll_path, "Shoot", "registered").unwrap();
        let (cid, ..) = cat.collections_with_ids().unwrap().into_iter().next().unwrap();
        let ctx = McpCtx { catalog: cat.clone(), screen: Default::default(), privacy: Default::default() };
        let stacks = || cat.stacks_with_ids(cat.collection_row_for_uuid(&cid).unwrap().unwrap()).unwrap();

        let (t, e) = call(&ctx, "stack_set", json!({"collection_id": cid, "filenames": ["a.jpg", "b.jpg"]}));
        assert!(!e, "stack_set (make) failed: {t}");
        let (t, e) = call(&ctx, "stack_set", json!({"collection_id": cid, "filenames": ["c.jpg"]}));
        assert!(!e, "{t}");
        assert_eq!(stacks().len(), 2);
        let ab = stacks().into_iter().find(|p| p.2.len() == 2).unwrap().0;
        let c = stacks().into_iter().find(|p| p.2.len() == 1).unwrap().0;

        // Merge c in and add d, in one call -> one stack of four.
        let (t, e) = call(&ctx, "stack_set", json!({"stack_id": ab, "merge_stacks": [c], "add_filenames": ["d.jpg"]}));
        assert!(!e, "stack_set (change) failed: {t}");
        assert_eq!(stacks().len(), 1);
        assert_eq!(stacks()[0].2.len(), 4);

        let (_, e) = call(&ctx, "stack_set", json!({"stack_id": ab, "remove_filenames": ["a.jpg","b.jpg","c.jpg","d.jpg"]}));
        assert!(e, "emptying a stack must be refused (dissolve it instead)");

        let (t, e) = call(&ctx, "stack_set", json!({"stack_id": ab, "name": "Sunset"}));
        assert!(!e, "rename failed: {t}");
        assert_eq!(stacks()[0].1.as_deref(), Some("Sunset"));
        call(&ctx, "history_undo", json!({}));
        assert_eq!(stacks()[0].1, None, "undo clears the name again");

        let (t, e) = call(&ctx, "stack_set", json!({"stack_id": ab, "dissolve": true}));
        assert!(!e, "{t}");
        assert!(stacks().is_empty());

        // The history names the assistant, and undo walks it back step by step.
        let (t, _) = call(&ctx, "history_list", json!({}));
        assert!(t.contains("assistant"), "history should attribute the edits: {t}");
        // MCP-44: the time is a date and a time of day, not raw unix seconds.
        assert!(t.contains("id | when | who"), "{t}");
        assert!(t.lines().any(|l| l.split(" | ").nth(1).is_some_and(|w| w.len() == 19 && w.as_bytes()[4] == b'-' && w.as_bytes()[13] == b':')), "a row has a formatted time: {t}");
        call(&ctx, "history_undo", json!({}));
        assert_eq!(stacks().len(), 1, "undo restores the dissolved stack");
        assert_eq!(stacks()[0].2.len(), 4);
        call(&ctx, "history_undo", json!({}));
        let (hist, _) = call(&ctx, "history_list", json!({}));
        assert_eq!(stacks().len(), 2, "undo splits the merge back out; stacks now {:?}; {hist}", stacks());

        // A dissolved stack's frames stay visible: sheet_list lists them as
        // unstacked, and one undo brings the stack back (#563).
        let c = stacks().into_iter().find(|p| p.2.len() == 1).unwrap().0;
        let (t, e) = call(&ctx, "stack_set", json!({"stack_id": c, "dissolve": true}));
        assert!(!e, "{t}");
        let (t, _) = call(&ctx, "sheet_list", json!({"collection_id": cid}));
        assert!(t.contains("2 unstacked frame(s)") && t.contains("c.jpg, d.jpg"), "dissolved frame is listed beside d: {t}");
        call(&ctx, "history_undo", json!({}));
        assert_eq!(stacks().len(), 2, "undo restores the dissolved stack");
        let (t, _) = call(&ctx, "sheet_list", json!({"collection_id": cid}));
        assert!(!t.contains("c.jpg, d.jpg"), "c is back in its stack, not loose: {t}");

        // Every stack dissolved: the frames are still listed, with the stack_set hint,
        // not the "no stacks yet" answer of a collection that was never grouped (#571).
        let ab = stacks().into_iter().find(|p| p.2.len() == 2).unwrap().0;
        let c = stacks().into_iter().find(|p| p.2.len() == 1).unwrap().0;
        for id in [&ab, &c] {
            let (t, e) = call(&ctx, "stack_set", json!({"stack_id": id, "dissolve": true}));
            assert!(!e, "{t}");
        }
        assert!(stacks().is_empty());
        let (t, _) = call(&ctx, "sheet_list", json!({"collection_id": cid}));
        assert!(
            t.contains("4 unstacked frame(s)") && t.contains("a.jpg, b.jpg, c.jpg, d.jpg") && t.contains("stack_set"),
            "all four dissolved frames are listed: {t}"
        );
        assert!(!t.contains("No stacks in this collection yet"), "{t}");
        call(&ctx, "history_undo", json!({}));
        call(&ctx, "history_undo", json!({}));
        assert_eq!(stacks().len(), 2, "two undos bring both stacks back");

        // --- the other five commands, as an assistant uses them ---
        let ab = stacks().into_iter().find(|p| p.2.len() == 2).unwrap().0;
        let c = stacks().into_iter().find(|p| p.2.len() == 1).unwrap().0;
        let name_of = |u: &str| stacks().into_iter().find(|p| p.0 == u).unwrap().1;

        // stack_name_set
        let (t, e) = call(&ctx, "stack_name_set", json!({"stack_id": ab, "name": "Dawn"}));
        assert!(!e, "stack_name_set failed: {t}");
        assert_eq!(name_of(&ab).as_deref(), Some("Dawn"));
        let (t, e) = call(&ctx, "stack_name_set", json!({"stack_id": ab, "name": ""}));
        assert!(!e && name_of(&ab).is_none(), "an empty name clears it: {t}");
        assert!(call(&ctx, "stack_name_set", json!({"stack_id": "no-such-stack", "name": "x"})).1, "unknown stack refused");

        // stack_order_set: c, then ab, then a loose photo
        let (t, e) = call(
            &ctx,
            "stack_order_set",
            json!({"collection_id": cid, "order": [{"stack_id": c}, {"stack_id": ab}]}),
        );
        assert!(!e, "stack_order_set failed: {t}");
        let pos = cat.positions_of(&coll_path).unwrap();
        let at = |u: &str| pos.iter().find(|(el, _)| *el == storylight_catalog::Element::Stack(u.into())).and_then(|(_, p)| *p);
        assert!(at(&c).unwrap() < at(&ab).unwrap(), "c is placed before ab: {pos:?}");
        assert!(call(&ctx, "stack_order_set", json!({"collection_id": cid, "order": [{"nonsense": 1}]})).1, "an entry must name a stack or a file");
        assert!(call(&ctx, "stack_order_set", json!({"collection_id": cid, "order": [{"stack_id": "no-such-stack"}]})).1);

        // stack_cover_set: pin b.jpg, unpin, and a file that is not there
        let (t, e) = call(&ctx, "stack_cover_set", json!({"collection_id": cid, "filename": "b.jpg"}));
        assert!(!e, "stack_cover_set failed: {t}");
        let cover = || cat.transaction(|tx| tx.cover_of(&coll_path)).unwrap();
        assert!(cover().is_some_and(|p| p.ends_with("b.jpg")), "{:?}", cover());
        let (t, e) = call(&ctx, "stack_cover_set", json!({"collection_id": cid, "filename": null}));
        assert!(!e && cover().is_none(), "null unpins: {t}");
        assert!(call(&ctx, "stack_cover_set", json!({"collection_id": cid, "filename": "nope.jpg"})).1);
        assert!(call(&ctx, "stack_cover_set", json!({"collection_id": cid})).1, "filename must be said, even if null");

        // develop_set: merge the settings given into the photo's edit, one undoable step
        let a_path = coll.join("a.jpg").to_string_lossy().into_owned();
        let exposure = || {
            let j = cat.develop_get(&a_path).unwrap().map(|(j, _)| j).unwrap_or_default();
            serde_json::from_str::<Value>(&j).ok().and_then(|v| v.get("exposure").cloned())
        };
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"exposure": 0.5}}));
        assert!(!e, "develop_set failed: {t}");
        assert_eq!(exposure(), Some(json!(0.5)));
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"wibble": 1}}));
        assert!(e && t.contains("wibble"), "an unknown setting is named, not ignored: {t}");
        // A wrongly typed setting is refused by name and changes nothing: the
        // photo keeps every setting it had (it used to reset them all).
        let contrast = || {
            let j = cat.develop_get(&a_path).unwrap().map(|(j, _)| j).unwrap_or_default();
            serde_json::from_str::<Value>(&j).ok().and_then(|v| v.get("contrast").cloned())
        };
        let (_, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"contrast": 10}}));
        assert!(!e);
        let before = cat.develop_get(&a_path).unwrap();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"exposure": "high", "wibble": 1, "contrast": 20}}));
        assert!(e && t.contains("exposure") && t.contains("wibble"), "every bad setting is named: {t}");
        assert_eq!(cat.develop_get(&a_path).unwrap(), before, "a refused call changes nothing");
        assert_eq!(exposure(), Some(json!(0.5)));
        assert_eq!(contrast(), Some(json!(10.0)));
        let (t, e) = call(&ctx, "history_undo", json!({"collection_id": cid, "filename": "a.jpg"}));
        assert!(!e, "{t}");
        assert_eq!(contrast(), Some(json!(0.0)), "undo takes the last accepted call back");
        let (_, e) = call(&ctx, "history_undo", json!({"collection_id": cid, "filename": "a.jpg"}));
        assert!(!e);
        assert_ne!(exposure(), Some(json!(0.5)), "undo puts the exposure back");
        // The tool lists the real setting names, from DevelopEdit's own fields.
        let tools = listed_tools();
        let schema = tools.as_array().unwrap().iter().find(|t| t["name"] == "develop_set").unwrap().to_string();
        assert!(schema.contains("temp") && schema.contains("dehaze") && !schema.contains("temperature"), "{schema}");

        // develop_get: the settings a photo has, defaults filled in, and the ones that differ (#623)
        let got = |names: Value| -> (Value, bool) {
            let (t, e) = call(&ctx, "develop_get", json!({"collection_id": cid, "filenames": names}));
            (serde_json::from_str(&t).unwrap_or(Value::String(t)), e)
        };
        let (g, e) = got(json!(["c.jpg"]));
        assert!(!e, "develop_get failed: {g}");
        let c = &g["photos"][0];
        assert_eq!(c["filename"], "c.jpg");
        assert_eq!(c["edited"], false, "an unedited photo: {c}");
        assert_eq!(c["settings"]["exposure"], 0.0, "defaults are filled in: {c}");
        assert_eq!(c["changed"], json!({}), "nothing differs from the defaults: {c}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "d.jpg", "settings": {"exposure": 0.5, "contrast": 10}}));
        assert!(!e);
        assert!(t.contains("d.jpg:") && t.contains("exposure 0 -> 0.5") && t.contains("contrast 0 -> 10"), "the reply gives each changed key's value before and after (#646): {t}");
        let (g, _) = got(json!(["d.jpg", "c.jpg"]));
        assert_eq!(g["photos"][0]["filename"], "d.jpg", "in the order asked: {g}");
        assert_eq!(g["photos"][0]["edited"], true);
        assert_eq!(g["photos"][0]["settings"]["exposure"], 0.5);
        assert_eq!(g["photos"][0]["changed"], json!({"exposure": 0.5, "contrast": 10.0}), "only what differs: {g}");
        assert_eq!(g["photos"][1]["edited"], false);
        let (t, e) = call(&ctx, "develop_get", json!({"collection_id": cid, "filenames": ["c.jpg", "nope.jpg"]}));
        assert!(e && t.contains("nope.jpg"), "a missing photo is named and nothing is returned: {t}");
        assert!(call(&ctx, "develop_get", json!({"collection_id": cid, "filenames": []})).1, "filenames is required");

        // develop_set on many photos: one library history step, all or nothing, and an add mode (#623)
        let value = |name: &str, key: &str| -> f64 {
            let p = coll.join(name).to_string_lossy().into_owned();
            let j = cat.develop_get(&p).unwrap().map(|(j, _)| j).unwrap_or_default();
            serde_json::from_str::<Value>(&j).ok().and_then(|v| v.get(key).and_then(Value::as_f64)).unwrap_or(0.0)
        };
        let library = || cat.history_list(crate::commands::history::LIBRARY, 500).unwrap().len();
        let steps_before = library();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg", "c.jpg"], "settings": {"exposure": 0.3, "temp": 5}}));
        assert!(!e, "develop_set on two photos failed: {t}");
        assert!(t.contains("b.jpg: exposure 0 -> 0.3") && t.contains("c.jpg: exposure 0 -> 0.3") && t.contains("temp 0 -> 5"), "before and after for every photo and key: {t}");
        assert!((value("b.jpg", "exposure") - 0.3).abs() < 1e-6 && (value("c.jpg", "exposure") - 0.3).abs() < 1e-6 && value("c.jpg", "temp") == 5.0, "both written");
        assert_eq!(library(), steps_before + 1, "one step in the library history for the batch");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg", "nope.jpg"], "settings": {"exposure": 2}}));
        assert!(e && t.contains("nope.jpg"), "a missing photo refuses the call: {t}");
        assert!((value("b.jpg", "exposure") - 0.3).abs() < 1e-6, "and changes nothing");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg", "c.jpg"], "settings": {"exposure": 2, "wibble": 1}}));
        assert!(e && t.contains("wibble"), "an unknown setting refuses the call: {t}");
        assert!((value("c.jpg", "exposure") - 0.3).abs() < 1e-6 && library() == steps_before + 1, "and changes nothing");
        let (t, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e, "{t}");
        assert!(value("b.jpg", "exposure") == 0.0 && value("c.jpg", "exposure") == 0.0 && value("c.jpg", "temp") == 0.0, "one undo takes the whole batch back");
        // add: relative to each photo's own value, clamped to the slider's range
        call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "b.jpg", "settings": {"exposure": 4.9}}));
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg", "c.jpg"], "settings": {"exposure": 0.3}, "mode": "add"}));
        assert!(!e, "add failed: {t}");
        assert!(t.contains("b.jpg: exposure 4.9 -> 5") && t.contains("c.jpg: exposure 0 -> 0.3"), "add shows what each photo ended at: {t}");
        assert_eq!(value("b.jpg", "exposure"), 5.0, "4.9 + 0.3 stops at the slider's end");
        assert!((value("c.jpg", "exposure") - 0.3).abs() < 1e-6, "an unedited photo adds to the default");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg"], "settings": {"crop_left": 0.1}, "mode": "add"}));
        assert!(e && t.contains("crop_left"), "add is for sliders: {t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["b.jpg"], "filename": "c.jpg", "settings": {"exposure": 1}}));
        assert!(e, "filename or filenames, not both: {t}");

        // copy and paste (#647): a source photo's settings, by group, on a list of photos, as one step
        let p_b = coll.join("b.jpg").to_string_lossy().into_owned();
        cat.transaction(|tx| tx.set_exif(&p_b, None, None, None, Some(6000), Some(4000))).unwrap();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "b.jpg", "settings": {"exposure": 1.0, "contrast": 20, "temp": 15, "crop_box": [0.1, 0.0, 1.0, 4000.0 / 6000.0], "sharpen_amount": 60}}));
        assert!(!e, "{t}");
        assert!((value("b.jpg", "crop_left") - 0.1).abs() < 1e-6, "the crop box is stored as insets inside");
        call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "d.jpg", "settings": {"exposure": 0.2, "highlights": -30}}));
        let steps_before = library();
        let own = || (value("c.jpg", "exposure"), value("c.jpg", "temp"), value("d.jpg", "contrast"), value("d.jpg", "sharpen_amount"));
        let own_before = own();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "filenames": ["c.jpg", "d.jpg"]}));
        assert!(!e, "a paste failed: {t}");
        assert!(t.contains("Light") && t.contains("Color") && t.contains("Detail") && t.contains("Effects") && !t.contains("Geometry"), "the reply names the groups, the default ones: {t}");
        for f in ["c.jpg", "d.jpg"] {
            assert!((value(f, "exposure") - 1.0).abs() < 1e-6 && value(f, "contrast") == 20.0 && value(f, "temp") == 15.0 && value(f, "sharpen_amount") == 60.0, "{f} has the source's Light, Colour and Detail");
            assert_eq!(value(f, "crop_left"), 0.0, "Geometry is off unless asked for ({f})");
        }
        assert_eq!(value("d.jpg", "highlights"), 0.0, "the source's highlights (none) replace the photo's own: a paste sets the groups, it does not merge them");
        assert_eq!(value("a.jpg", "exposure"), 0.0, "a photo that was not named is untouched");
        assert_eq!(library(), steps_before + 1, "one paste, one step in the history");
        let (t, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e, "{t}");
        assert_eq!(own(), own_before, "c and d are as they were");
        assert!((value("d.jpg", "exposure") - 0.2).abs() < 1e-6, "d's own exposure is back: {}", value("d.jpg", "exposure"));
        assert_eq!(value("d.jpg", "highlights"), -30.0, "d's own highlights are back: {}", value("d.jpg", "highlights"));
        assert_ne!(own_before, (1.0, 15.0, 20.0, 60.0), "(the paste had something to take back)");
        // only the chosen groups' settings: Geometry on request, Light left alone
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "groups": ["geometry"], "filenames": ["c.jpg"]}));
        assert!(!e, "{t}");
        assert!((value("c.jpg", "crop_left") - 0.1).abs() < 1e-6 && value("c.jpg", "exposure") == own_before.0, "only Geometry came across");
        // refusals name what is wrong and change nothing
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "groups": ["sparkle"], "filenames": ["c.jpg"]}));
        assert!(e && t.contains("sparkle") && t.contains("light"), "an unknown group is named, with the known ones: {t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "settings": {"exposure": 1}, "filenames": ["c.jpg"]}));
        assert!(e && t.contains("not both"), "{t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "nope.jpg", "filenames": ["c.jpg"]}));
        assert!(e && t.contains("nope.jpg"), "{t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "filenames": ["c.jpg", "nope.jpg"]}));
        assert!(e && t.contains("nope.jpg"), "a missing target refuses the whole paste: {t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg"}));
        assert!(e && t.contains("filenames"), "a paste needs somewhere to go: {t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "b.jpg", "filenames": ["c.jpg"], "mode": "add"}));
        assert!(e && t.contains("set"), "add makes no sense for a paste: {t}");

        // vibes (#649): a photo's look saved by group, applied to photos as one change
        let (t, e) = call(&ctx, "develop_vibe_list", json!({}));
        assert!(!e && !t.contains("\"name\""), "none of the user's yet: {t}");
        let (t, e) = call(&ctx, "develop_vibe_run", json!({"collection_id": cid, "filenames": ["c.jpg"], "name": "Warm"}));
        assert!(e && t.contains("Warm") && t.contains("No vibe is saved"), "applying a vibe that is not there says so: {t}");
        let (t, e) = call(&ctx, "develop_vibe_set", json!({"collection_id": cid, "filename": "b.jpg", "name": "Warm", "groups": ["colour"]}));
        assert!(!e && t.contains("Warm") && t.contains("colour"), "save failed: {t}");
        let (t, e) = call(&ctx, "develop_vibe_set", json!({"collection_id": cid, "filename": "nope.jpg", "name": "X"}));
        assert!(e && t.contains("nope.jpg"), "a photo that is not there is named: {t}");
        let (t, e) = call(&ctx, "develop_vibe_set", json!({"collection_id": cid, "filename": "b.jpg", "name": "Y", "groups": ["sparkle"]}));
        assert!(e && t.contains("sparkle"), "an unknown group is named: {t}");
        let (t, e) = call(&ctx, "develop_vibe_list", json!({}));
        assert!(!e && t.contains("Warm") && t.contains("\"temp\": 15"), "the list has the look and its values: {t}");
        let before: Vec<(f64, f64)> = ["a.jpg", "c.jpg", "d.jpg"].iter().map(|f| (value(f, "exposure"), value(f, "temp"))).collect();
        let steps_before = library();
        let (t, e) = call(&ctx, "develop_vibe_run", json!({"collection_id": cid, "filenames": ["a.jpg", "c.jpg", "d.jpg"], "name": "warm"}));
        assert!(!e, "apply failed: {t}");
        for (i, f) in ["a.jpg", "c.jpg", "d.jpg"].iter().enumerate() {
            assert_eq!(value(f, "temp"), 15.0, "{f} has the vibe's temp");
            assert_eq!(value(f, "exposure"), before[i].0, "{f}'s Light is not in the vibe, so it is untouched");
        }
        assert_eq!(library(), steps_before + 1, "three photos, one step in the history");
        let (_, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e);
        for (i, f) in ["a.jpg", "c.jpg", "d.jpg"].iter().enumerate() {
            assert_eq!(value(f, "temp"), before[i].1, "one undo takes {f} back");
        }
        let (t, e) = call(&ctx, "develop_vibe_set", json!({"collection_id": cid, "filename": "b.jpg", "name": "WARM", "groups": ["light"]}));
        assert!(!e && t.contains("replaced"), "the same name, whatever its case, replaces: {t}");
        let (t, _) = call(&ctx, "develop_vibe_list", json!({}));
        assert_eq!(t.matches("\"name\": \"WARM\"").count() + t.matches("\"name\": \"Warm\"").count(), 1, "still one of the user's vibes: {t}");
        let (t, e) = call(&ctx, "develop_vibe_run", json!({"collection_id": cid, "filenames": ["c.jpg", "nope.jpg"], "name": "Warm"}));
        assert!(e && t.contains("nope.jpg"), "a missing photo refuses the whole apply: {t}");
        let (t, e) = call(&ctx, "develop_vibe_remove", json!({"name": "warm"}));
        assert!(!e && t.contains("Deleted"), "remove failed: {t}");
        let (t, _) = call(&ctx, "develop_vibe_list", json!({}));
        assert!(!t.contains("\"WARM\"") && !t.contains("\"Warm\"") , "the look is gone: {t}");
        assert_eq!(value("c.jpg", "exposure"), before[1].0, "photos are untouched by deleting a vibe");
        let (t, e) = call(&ctx, "develop_vibe_remove", json!({"name": "warm"}));
        assert!(e && t.contains("warm"), "deleting what is not there says so: {t}");

        // look like another photo (#685): refusals name what is wrong and change nothing
        let steps_before = library();
        let (t, e) = call(&ctx, "develop_look_run", json!({"collection_id": cid, "from_filename": "nope.jpg", "filenames": ["c.jpg"]}));
        assert!(e && t.contains("nope.jpg"), "a photo to look like that is not there is named: {t}");
        let (t, e) = call(&ctx, "develop_look_run", json!({"collection_id": cid, "from_filename": "b.jpg", "filenames": ["c.jpg", "nope.jpg"]}));
        assert!(e && t.contains("nope.jpg"), "a missing target refuses the whole call: {t}");
        let (t, e) = call(&ctx, "develop_look_run", json!({"collection_id": cid, "from_filename": "b.jpg", "filenames": []}));
        assert!(e && t.contains("filenames"), "it needs somewhere to go: {t}");
        let (t, e) = call(&ctx, "develop_look_run", json!({"collection_id": cid, "from_filename": "b.jpg", "filenames": ["b.jpg"]}));
        assert!(e && t.contains("Nothing to match"), "a photo cannot be matched to itself: {t}");
        assert_eq!(library(), steps_before, "none of those changed anything");

        // Auto strength (#71): the proposal is stored with the sliders; strength scales the eight sliders from it as one step
        let path_of = |n: &str| coll.join(n).to_string_lossy().into_owned();
        let proposal = json!({ "proposed": { "exposure": 0.8, "contrast": 40, "highlights": -20, "shadows": 10, "whites": 0, "blacks": 0, "vibrance": 30, "saturation": 0 }, "strength": 100 });
        cat.develop_set(&path_of("a.jpg"), &json!({ "exposure": 0.8, "contrast": 40, "highlights": -20, "shadows": 10, "vibrance": 30, "temp": 12, "auto": proposal }).to_string()).unwrap();
        let (g, _) = got(json!(["a.jpg", "c.jpg"]));
        assert_eq!(g["photos"][0]["auto_edited"], false, "a fresh Auto is not edited: {g}");
        assert_eq!(g["photos"][0]["settings"]["auto"]["proposed"]["contrast"], 40.0, "develop_get shows the proposal: {g}");
        assert!(g["photos"][1].get("auto_edited").is_none() && g["photos"][1]["settings"].get("auto").is_none(), "a photo with no proposal shows none: {g}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"auto": {"proposed": {"exposure": 1}, "strength": 100}}}));
        assert!(e && t.contains("auto"), "the proposal is not set by hand: {t}");
        let reply = bus_request(crate::commands::auto::STRENGTH, json!({"paths": [path_of("a.jpg")], "strength": 50.0, "actor": Actor::Assistant})).unwrap();
        assert_eq!(reply["changed"], 1, "{reply}");
        let eight = || ((value("a.jpg", "exposure") * 100.0).round() / 100.0, value("a.jpg", "contrast"), value("a.jpg", "highlights"), value("a.jpg", "shadows"), value("a.jpg", "vibrance"));
        assert_eq!(eight(), (0.4, 20.0, -10.0, 5.0, 15.0), "half the proposal");
        // (a count of the history's entries would not do here: an undo earlier in this test left a step to redo, which this change drops)
        let (_, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e);
        assert_eq!(eight(), (0.8, 40.0, -20.0, 10.0, 30.0), "ONE undo takes the whole strength change back");
        assert_eq!(value("a.jpg", "temp"), 12.0);
        let (_, e) = call(&ctx, "history_redo", json!({}));
        assert!(!e);
        assert_eq!(eight(), (0.4, 20.0, -10.0, 5.0, 15.0), "and one redo puts it back");
        assert_eq!(value("a.jpg", "temp"), 12.0, "white balance is left alone");
        let (g, _) = got(json!(["a.jpg"]));
        assert_eq!(g["photos"][0]["auto_edited"], false, "after a strength change it is not edited: {g}");
        assert_eq!(g["photos"][0]["settings"]["auto"]["strength"], 50.0);
        // the page's own move of the ONE strength slider (#1068, JW 12-15: "I slid the slider and it didn't appear to do anything"): a person's request
        // changes the eight sliders and adds exactly ONE step to the library history (nothing is waiting to be redone here, so the count is exact)
        let steps_then = library();
        let reply = bus_request(crate::commands::auto::STRENGTH, json!({"paths": [path_of("a.jpg")], "strength": 80.0, "actor": "user"})).unwrap();
        assert_eq!(reply["changed"], 1, "{reply}");
        assert_eq!(eight(), (0.64, 32.0, -16.0, 8.0, 24.0), "80% of the proposal, moved by a person");
        assert_eq!(library(), steps_then + 1, "ONE step in the history for the whole strength change");
        let (g, _) = got(json!(["a.jpg"]));
        assert_eq!(g["photos"][0]["settings"]["auto"]["strength"], 80.0, "the stored strength moved with it: {g}");
        assert_eq!(g["photos"][0]["auto_edited"], false, "{g}");
        // (back to the 50% the rest of this test goes on from: the person's own step is theirs to undo, not the assistant's tool)
        let back = bus_request(crate::commands::auto::STRENGTH, json!({"paths": [path_of("a.jpg")], "strength": 50.0, "actor": Actor::Assistant})).unwrap();
        assert_eq!(back["changed"], 1, "{back}");
        let (_, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "a.jpg", "settings": {"contrast": 21}}));
        assert!(!e);
        let (g, _) = got(json!(["a.jpg"]));
        assert_eq!(g["photos"][0]["auto_edited"], true, "one slider moved by hand: {g}");
        assert!(bus_request(crate::commands::auto::STRENGTH, json!({"paths": [path_of("a.jpg"), path_of("c.jpg")], "strength": 50.0})).unwrap_err().contains("c.jpg"), "a photo with no proposal refuses the whole call and is named");
        assert!(bus_request(crate::commands::auto::STRENGTH, json!({"paths": [path_of("a.jpg")], "strength": 120.0})).is_err(), "strength is 0 to 100");
        // a paste leaves the proposal out
        let (_, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "copy_from": "a.jpg", "filenames": ["c.jpg"]}));
        assert!(!e);
        let (g, _) = got(json!(["c.jpg"]));
        assert!(g["photos"][0]["settings"].get("auto").is_none(), "a paste carries the sliders, not the proposal: {g}");

        // masks (#147): Claude sets a photo's masks with develop_set; they are stored in the edit, one undo step
        let masks_of =|name: &str| -> Vec<Value> {
            let p = coll.join(name).to_string_lossy().into_owned();
            let j = cat.develop_get(&p).unwrap().map(|(j, _)| j).unwrap_or_default();
            serde_json::from_str::<Value>(&j).ok().and_then(|v| v.get("masks").and_then(Value::as_array).cloned()).unwrap_or_default()
        };
        assert!(masks_of("c.jpg").is_empty());
        // (the undo above left a step to redo; a new change drops it, so make one first and count from there)
        call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"exposure": 0.1}}));
        let steps_before = library();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg", "d.jpg"], "settings": {"masks": [{"name": "Sky", "components": [{"op": "add", "kind": "luminance", "lo": 60, "hi": 100}], "local": {"exposure": -0.5}}]}}));
        assert!(!e, "setting masks failed: {t}");
        for f in ["c.jpg", "d.jpg"] {
            let m = masks_of(f);
            assert!(m.len() == 1 && m[0]["name"] == "Sky" && m[0]["local"]["exposure"] == -0.5 && m[0]["components"][0]["lo"] == 60.0 && m[0]["amount"] == 100.0, "{f} carries the mask in its edit: {m:?}");
        }
        assert_eq!(library(), steps_before + 1, "two photos' masks, one step");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [{"components": [{"op": "wibble"}]}]}}));
        assert!(e && t.contains("masks"), "a bad mask is refused by name: {t}");
        assert_eq!(masks_of("c.jpg").len(), 1, "and changes nothing");
        let (_, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e);
        assert!(masks_of("c.jpg").is_empty() && masks_of("d.jpg").is_empty(), "one undo takes them off both");

        // masks that read masks (#150): set with develop_set by id, a cycle or a dangling reference is refused with the masks named and
        // changes nothing, a reference is one undo step, and a rename leaves it working
        let sky = json!({"id": "m-sky", "name": "Sky", "components": [{"op": "add", "kind": "luminance", "lo": 60, "hi": 100}]});
        let reader = json!({"id": "m-read", "name": "Not sky", "components": [{"op": "add", "kind": "mask", "mask": "m-sky", "invert": true}], "local": {"exposure": 0.4}});
        call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"exposure": 0.2}}));
        let steps_before = library();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [reader.clone(), sky.clone()]}}));
        assert!(!e, "a reader listed before the mask it reads is accepted: {t}");
        let m = masks_of("c.jpg");
        assert!(m.len() == 2 && m[0]["components"][0]["mask"] == "m-sky" && m[0]["components"][0]["kind"] == "mask", "stored by the target's id: {m:?}");
        assert_eq!(library(), steps_before + 1, "one step");
        let cyc = json!([{"id": "m-a", "name": "A", "components": [{"kind": "mask", "mask": "m-b"}]}, {"id": "m-b", "name": "B", "components": [{"kind": "mask", "mask": "m-a"}]}]);
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": cyc}}));
        assert!(e && t.contains("'A' -> 'B' -> 'A'"), "a cycle is refused and the masks are named: {t}");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [reader.clone()]}}));
        assert!(e && t.contains("'Not sky' uses a mask that is not in this edit"), "deleting the mask a reader uses is refused, the reader named: {t}");
        assert_eq!(masks_of("c.jpg").len(), 2, "both refusals changed nothing");
        assert_eq!(library(), steps_before + 1, "and made no step");
        let renamed = json!({"id": "m-sky", "name": "Blue sky", "components": [{"op": "add", "kind": "luminance", "lo": 60, "hi": 100}]});
        let (_, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [reader.clone(), renamed]}}));
        assert!(!e, "a rename of the target is an ordinary edit");
        assert_eq!(masks_of("c.jpg")[0]["components"][0]["mask"], "m-sky", "the reference still names the id");
        let (_, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e);
        assert_eq!(masks_of("c.jpg")[1]["name"], "Sky", "undo of the rename");
        let (_, e) = call(&ctx, "history_undo", json!({}));
        assert!(!e);
        assert!(masks_of("c.jpg").is_empty(), "undo of the step that added the reference");
        let (_, e) = call(&ctx, "history_redo", json!({}));
        assert!(!e);
        assert_eq!(masks_of("c.jpg").len(), 2, "redo puts both back");

        // #934: the limits are 16 masks and 16 components, REFUSED by name past them (never cut), by ONE check for the MCP and the Develop screen alike
        // #935, #1093: agents give long-edge proportions of the full-size photo (6000 x 4000 here: 6000 px is 1.0); the core is pixels, stored as percent inside
        let p_dims = coll.join("c.jpg").to_string_lossy().into_owned();
        cat.transaction(|tx| tx.set_exif(&p_dims, None, None, None, Some(6000), Some(4000))).unwrap();
        // (long-edge proportions of 6000 x 4000: a 120 px circle is rx = ry = 0.02; the middle down is 0.333333)
        let ring = |n: usize| (0..n).map(|k| json!({"op": "add", "kind": "radial", "cx": (300.0 + 300.0 * k as f64) / 6000.0, "cy": 1.0 / 3.0, "rx": 0.02, "ry": 0.02})).collect::<Vec<_>>();
        let lips = |n: usize| json!({"id": "lips", "name": "lips", "components": ring(n)});
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [lips(16)]}}));
        assert!(!e, "sixteen components are accepted: {t}");
        // #935: an edit Claude makes on one photo says so (develop.changed), so the photo repaints if it is open in Develop; the reply no longer says "reopen it"
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_in = seen.clone();
        let _watch = storylight_bus::bus().subscribe(storylight_bus::Filter::exact("develop.changed"), move |m| seen_in.lock().unwrap().push(m.payload["path"].as_str().unwrap_or("").to_string()));
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"exposure": 0.31}}));
        assert!(!e && !t.contains("reopen"), "the reply no longer sends the user to reopen the photo: {t}");
        storylight_bus::bus().wait_idle(std::time::Duration::from_secs(5));
        assert!(seen.lock().unwrap().iter().any(|p| pathkey::canon(p) == pathkey::canon(&p_dims)), "the open photo is told: {:?}", seen.lock().unwrap());
        assert_eq!(masks_of("c.jpg")[0]["components"].as_array().unwrap().len(), 16, "and all sixteen are stored");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [lips(17)]}}));
        assert!(e && t.contains("mask 'lips' has 17 components; at most 16") && t.contains("flatten"), "the MCP refuses the 17th by name and says Flatten: {t}");
        assert_eq!(masks_of("c.jpg")[0]["components"].as_array().unwrap().len(), 16, "nothing was stored");
        let many: Vec<Value> = (0..17).map(|k| json!({"id": format!("m{k}"), "name": format!("m{k}"), "components": ring(1)})).collect();
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": many}}));
        assert!(e && t.contains("17 masks; at most 16"), "and a 17th mask: {t}");
        let p = coll.join("c.jpg").to_string_lossy().into_owned();
        let stored = cat.develop_get(&p).unwrap().unwrap().0;
        let after: Value = {
            let mut a: Value = serde_json::from_str(&stored).unwrap();
            a["masks"] = json!([lips(17)]);
            a
        };
        let e = bus_request(crate::commands::develop::TOPIC, json!({"path": p, "before": serde_json::from_str::<Value>(&stored).unwrap(), "after": after})).unwrap_err();
        assert!(e.contains("mask 'lips' has 17 components"), "the Develop screen's write is held to the same limit: {e}");
        assert_eq!(cat.develop_get(&p).unwrap().unwrap().0, stored, "and stores nothing");
        // #935: the stored form is percent (across / down; both radii of the height), the interface's pixels come back as they went in
        let stored = masks_of("c.jpg");
        let c0 = &stored[0]["components"][0];
        assert_eq!((c0["cx"].as_f64(), c0["cy"].as_f64(), c0["rx"].as_f64(), c0["ry"].as_f64()), (Some(5.0), Some(50.0), Some(3.0), Some(3.0)), "stored: {c0}");
        let (t, e) = call(&ctx, "develop_get", json!({"collection_id": cid, "filenames": ["c.jpg"]}));
        assert!(!e, "{t}");
        let (t2, e2) = call(&ctx, "develop_get", json!({"collection_id": cid, "filename": "c.jpg"}));
        assert!(!e2, "develop_get takes filename too, like develop_set: {t2}");
        assert_eq!(serde_json::from_str::<Value>(&t2).unwrap()["photos"][0]["filename"], "c.jpg");
        let got: Value = serde_json::from_str(&t).unwrap();
        // #935, #1093: the crop in long-edge proportions of the full-size photo (c.jpg is 6000 x 4000: x 0 to 1, y 0 to 0.666667)
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"crop_box": [0.1, 0.05, 0.9, 0.6]}}));
        assert!(!e, "crop_box is accepted: {t}");
        let (t, _) = call(&ctx, "develop_get", json!({"collection_id": cid, "filename": "c.jpg"}));
        let g: Value = serde_json::from_str(&t).unwrap();
        let s = &g["photos"][0]["settings"];
        let cb: Vec<f64> = s["crop_box"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert!(cb.iter().zip([0.1, 0.05, 0.9, 0.6]).all(|(a, b)| (a - b).abs() < 1e-6) && s.get("crop_left").is_none(), "develop_get shows the crop as one long-edge box, not four insets: {s}");
        assert!((cat.develop_get(&p_dims).unwrap().map(|(j, _)| serde_json::from_str::<Value>(&j).unwrap()["crop_top"].as_f64().unwrap()).unwrap() - 0.075).abs() < 1e-6, "stored as insets inside");
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"crop_box": [0.1, 0.1, 1.1, 0.5]}}));
        assert!(e && t.contains("long-edge proportions"), "an out-of-bounds crop is refused with the bounds named: {t}");
        let g0 = &got["photos"][0]["settings"]["masks"][0]["components"][0];
        assert_eq!((g0["cx"].as_f64(), g0["cy"].as_f64(), g0["rx"].as_f64(), g0["ry"].as_f64()), (Some(0.05), Some(0.333333333), Some(0.02), Some(0.02)), "develop_get speaks long-edge proportions: {g0}");
        // units_convert: percent <-> pixels for this photo, and a returned image's pixels
        let (t, e) = call(&ctx, "units_convert", json!({"collection_id": cid, "filename": "c.jpg", "from": "percent", "to": "pixels", "points": [[50, 25]]}));
        assert!(!e && serde_json::from_str::<Value>(&t).unwrap()["points"][0] == json!([3000.0, 1000.0]), "{t}");
        let (t, e) = call(&ctx, "units_convert", json!({"width": 6000, "height": 4000, "from": "image", "to": "long-edge", "box": [1631, 1679], "scale": 1, "points": [[0, 0]]}));
        assert!(!e, "{t}");
        let (_, e) = call(&ctx, "units_convert", json!({"from": "percent", "to": "pixels", "points": [[1, 1]]}));
        assert!(e, "a photo or its size is needed");
        // Flatten: the 16 components become one raster that selects the same places (the CPU grid, so the same alpha), one undo step
        let flat = crate::commands::mask::flatten(&cat, &p, &masks_of("c.jpg"), "lips", Some(1.5)).unwrap();
        assert_eq!(flat[0]["components"].as_array().unwrap().len(), 1);
        assert_eq!(flat[0]["components"][0]["kind"], "raster");
        let rid = flat[0]["components"][0]["raster"].as_str().unwrap().to_string();
        let row = cat.mask_raster_get(&rid).unwrap().expect("the raster is stored");
        assert_eq!((row.w, row.h), (1024, 683), "the picture's shape, 1024 on the long side");
        assert!(row.alpha[(341 * 1024 + 512) as usize] > 200 && row.alpha[(341 * 1024 + 8) as usize] == 0, "selected inside a ring, nothing far from them");
        assert!(crate::commands::mask::flatten(&cat, &p, &masks_of("c.jpg"), "nope", Some(1.5)).unwrap_err().contains("no mask with the id"));
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "flatten": "lips"}));
        if e {
            assert!(t.contains("size is not known"), "the only way a flatten of places fails here: {t}");
        } else {
            assert_eq!(masks_of("c.jpg")[0]["components"].as_array().unwrap().len(), 1, "flattened through develop_set: {t}");
            // #1048 3c: the agent's flatten is the same row the page sends, so it stores the same raster the page's Flatten would (the id is the content's)
            assert_eq!(masks_of("c.jpg")[0]["components"][0]["raster"], flat[0]["components"][0]["raster"], "the same raster as the row gives the page");
            // ...and the history entry is the page's kind: ONE develop step whose changed keys are the masks alone, holding that raster
            let top = cat.history_list(&crate::commands::develop::scope(&p), 1).unwrap();
            match top.first().map(|h| &h.op) {
                Some(storylight_catalog::Op::SetDevelop { keys, .. }) => {
                    assert_eq!(keys.keys().collect::<Vec<_>>(), ["masks"], "a flatten changes the masks and nothing else: {keys:?}");
                    assert_eq!(keys["masks"][0]["components"][0]["raster"], flat[0]["components"][0]["raster"]);
                }
                other => panic!("the newest develop step is a SetDevelop of the masks, got {other:?}"),
            }
        }
        let colour = json!({"id": "c1", "name": "Skin", "components": [{"op": "add", "kind": "hue", "hue": 10.0, "width": 20.0, "min_sat": 10.0}]});
        let (_, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filenames": ["c.jpg"], "settings": {"masks": [colour]}}));
        assert!(!e);
        let why = crate::commands::mask::flatten(&cat, &p, &masks_of("c.jpg"), "c1", Some(1.5)).unwrap_err();
        assert!(why.contains("'Skin' reads the photo's colours"), "a colour range is refused by name: {why}");
        // #936: a polygon and a turned radial (long-edge proportions) round-trip, and the reply says where each landed in both units; fewer than 3 points and more than 256 are refused by name
        let shapes = json!([{"id": "sh", "name": "Shapes", "components": [
            {"op": "add", "kind": "polygon", "points": [[0.1, 0.1], [0.5, 0.1], [0.5, 0.5]], "polygon_feather": 0.05},
            {"op": "add", "kind": "radial", "cx": 0.5, "cy": 1.0 / 3.0, "rx": 0.25, "ry": 0.25, "radial_feather": 20, "angle": 30}
        ], "local": {"exposure": 0.2}}]);
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"masks": shapes}}));
        assert!(!e, "a polygon and a turned radial are accepted: {t}");
        assert!(t.contains("Where the shapes landed") && t.contains("6000 x 4000") && t.contains("rx 0.250000 (1500.00 px)") && t.contains("ry 0.250000 (1500.00 px)") && t.contains("polygon, 3 corners"), "every shape edit echoes where it landed, in both units: {t}");
        // the crop (0.1 to 0.9 on each edge) was set above: the reply says the numbers stay of the UNCROPPED photo, and where the crop is
        assert!(t.contains("uncropped photo; a crop is set") && t.contains("x 0.100000 to 0.900000") && t.contains("not of the crop"), "with a crop set the reply says which picture the proportions are of: {t}");
        let (t0, e0) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"crop_box": [0.0, 0.0, 1.0, 4000.0 / 6000.0]}}));
        assert!(!e0, "{t0}");
        let flat_shape = json!([{"id": "sh2", "name": "Ring", "components": [{"op": "add", "kind": "radial", "cx": 0.5, "cy": 1.0 / 3.0, "rx": 0.1, "ry": 0.1}]}]);
        let (t1, e1) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"masks": flat_shape}}));
        assert!(!e1 && t1.contains("uncropped photo (no crop is set)"), "and with no crop it says so: {t1}");
        // put the shapes of the next checks back
        let (_, e2) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"masks": shapes}}));
        assert!(!e2);
        let (t, _) = call(&ctx, "develop_get", json!({"collection_id": cid, "filename": "c.jpg"}));
        let g: Value = serde_json::from_str(&t).unwrap();
        let comps = g["photos"][0]["settings"]["masks"][0]["components"].clone();
        assert_eq!(comps[0]["points"], json!([[0.1, 0.1], [0.5, 0.1], [0.5, 0.5]]), "{comps}");
        assert!((comps[0]["polygon_feather"].as_f64().unwrap() - 0.05).abs() < 1e-6 && comps[1]["angle"].as_f64() == Some(30.0), "{comps}");
        let few = json!([{"id": "f", "name": "Few", "components": [{"op": "add", "kind": "polygon", "points": [[0.1, 0.1], [0.2, 0.2]]}]}]);
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"masks": few}}));
        assert!(e && t.contains("Few") && t.contains("at least 3"), "{t}");
        let many: Vec<Value> = (0..257).map(|i| json!([(i + 1) as f64 / 300.0, ((i % 7) + 1) as f64 / 12.0])).collect();
        let big = json!([{"id": "b", "name": "Big", "components": [{"op": "add", "kind": "polygon", "points": many}]}]);
        let (t, e) = call(&ctx, "develop_set", json!({"collection_id": cid, "filename": "c.jpg", "settings": {"masks": big}}));
        assert!(e && t.contains("Big") && t.contains("at most 256"), "{t}");

        // stack_reset: forget the kept stacks; the history can bring them back
        let (t, e) = call(&ctx, "stack_reset", json!({"collection_id": cid}));
        assert!(!e, "stack_reset failed: {t}");
        assert!(call(&ctx, "stack_reset", json!({"collection_id": "no-such-collection"})).1);

        // #379: Claude's undo undoes Claude's own step. The assistant rejects a, then the user picks b before
        // Claude undoes: the user's pick is on top, and Claude's undo refuses and says whose step it is,
        // instead of reversing the user's newest edit.
        let (pa, pb) = (coll.join("a.jpg").to_string_lossy().into_owned(), coll.join("b.jpg").to_string_lossy().into_owned());
        let flag = |p: &str| cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(p).unwrap())).unwrap();
        let top = || cat.history_list("library", 1).unwrap().remove(0);
        bus_request("photo.flag.set", json!({"paths": [pa], "flag": "reject", "actor": "assistant"})).unwrap();
        let claude_step = top().id;
        bus_request("photo.flag.set", json!({"paths": [pb], "flag": "pick"})).unwrap();
        let user_step = top().id;
        assert_ne!(claude_step, user_step);
        let (t, _) = call(&ctx, "history_undo", json!({}));
        assert_eq!((flag(&pa), flag(&pb)), (-1, 1), "nothing was undone: {t}");
        assert!(t.contains("newest step") && t.contains("user") && t.contains(&user_step.to_string()), "it says whose step is on top: {t}");
        let (t, _) = call(&ctx, "history_undo", json!({"step": claude_step}));
        assert_eq!((flag(&pa), flag(&pb)), (-1, 1), "a step that is not on top is not undone: {t}");
        assert!(t.contains("newest step"), "{t}");
        // Naming the step on top is the deliberate way to undo someone else's step.
        let (t, _) = call(&ctx, "history_undo", json!({"step": user_step}));
        assert_eq!((flag(&pa), flag(&pb)), (-1, 0), "the named newest step is undone: {t}");
        // Now Claude's own step is on top: a plain undo takes it.
        let (t, _) = call(&ctx, "history_undo", json!({}));
        assert_eq!(flag(&pa), 0, "{t}");
        // Redo is guarded the same way: the most recently undone step must be the one named.
        let (t, _) = call(&ctx, "history_redo", json!({"step": user_step}));
        assert_eq!(flag(&pa), 0, "the claude step was undone last, so the user's cannot be redone first: {t}");
        let (t, _) = call(&ctx, "history_redo", json!({}));
        assert_eq!(flag(&pa), -1, "Claude redoes its own step: {t}");

        drop(ctx);
        // the scans its edits started have ended and written under this test's own redirect, and none of it is in the real folder
        drop(_settled);
        _cache.assert_cached_only_here();
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod letter_proof {
    use storylight_library::rubric::Score;

    /// The `grade()` this module used before it took `Score::letter`, copied
    /// here so the replacement is proven identical.
    fn old_grade(score: f32) -> char {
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

    #[test]
    fn score_letter_is_identical_to_the_old_grade() {
        let mut n = 0u32;
        let mut v = -1.0f32;
        while v <= 5.0 {
            assert_eq!(Score::new(v).letter(), old_grade(v), "at {v}");
            v += 0.001;
            n += 1;
        }
        // Every neighbouring float around each band edge, and the odd values.
        for edge in [0.7f32, 1.5, 2.5, 3.5, 4.0] {
            let mut x = edge;
            for _ in 0..50 {
                x = f32::from_bits(x.to_bits() - 1);
            }
            for _ in 0..101 {
                assert_eq!(Score::new(x).letter(), old_grade(x), "at {x}");
                x = f32::from_bits(x.to_bits() + 1);
                n += 1;
            }
        }
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, -0.0] {
            assert_eq!(Score::new(odd).letter(), old_grade(odd), "at {odd}");
            n += 1;
        }
        eprintln!("letter: {n} inputs identical");
    }
}

#[cfg(test)]
mod listing_tags_tests {
    use super::*;

    /// #272: a listing derives tags (a stat and a record read each) for the rows it shows, not for every photo under the
    /// folder.
    #[test]
    fn tags_are_derived_for_the_shown_rows_only() {
        let mut facts = AnalysisFacts::new();
        for n in 0..1000 {
            let p = format!("E:/Photography/2025/sub/{n}.cr3");
            facts.insert(pathkey::canon(&p), (p, Some("{}".into()), None));
        }
        let shown: Vec<String> = facts.keys().take(30).cloned().collect();
        let mut calls = 0;
        let tags = tags_of_shown(&facts, shown.clone(), |_, _, _| {
            calls += 1;
            vec!["night".to_string()]
        });
        assert_eq!(calls, 30, "30 rows shown, 30 derivations");
        assert_eq!(tags.len(), 30);
        assert!(shown.iter().all(|k| tags[k] == ["night"]));
        // a shown row with no stored facts has no tags and costs nothing
        assert!(tags_of_shown(&facts, ["e:/none.cr3".to_string()], |_, _, _| unreachable!()).is_empty());
    }
}

#[cfg(test)]
mod wait_note_tests {
    use super::*;
    use std::time::Duration;

    /// #535: a tool that measured on demand says how long it waited, and why when the machine was the hold-up; nothing under a second.
    #[test]
    fn a_wait_over_a_second_is_reported_with_the_machines_cause() {
        assert_eq!(wait_note(Duration::from_millis(900), Some("the computer is busy (processor at 95%)")), None);
        assert_eq!(wait_note(Duration::from_secs(1), None), None, "exactly a second is not over it");
        assert_eq!(
            wait_note(Duration::from_millis(3600), Some("the computer is busy (processor at 95%)")).as_deref(),
            Some("Measured after waiting 4 s: the computer is busy (processor at 95%).")
        );
        assert_eq!(wait_note(Duration::from_secs(2), None).as_deref(), Some("Measured after waiting 2 s."), "a healthy machine names no cause");
    }

    #[test]
    fn a_slow_tool_gets_the_note_at_the_end_of_its_text_and_a_fast_one_does_not() {
        let slow = with_wait_note(|| {
            std::thread::sleep(Duration::from_millis(1100));
            Ok(text_reply("Frame metrics\n".to_string()))
        })
        .unwrap();
        let text = slow.pointer("/content/0/text").and_then(Value::as_str).unwrap();
        assert!(text.starts_with("Frame metrics\n") && text.contains("Measured after waiting 1 s"), "{text}");
        let fast = with_wait_note(|| Ok(text_reply("Frame metrics\n".to_string()))).unwrap();
        assert_eq!(fast.pointer("/content/0/text").and_then(Value::as_str), Some("Frame metrics\n"));
        assert!(with_wait_note(|| Err("no".to_string())).is_err());
    }
}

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
//! in between, so the receiver asks again), then runs it. A row's `run` answers
//! with a [`Run`]: either the Ops of a change for `execute` to apply in one
//! catalog transaction, record in the history and publish ([`Run::Ops`]), or the
//! reply of a command that applied and recorded its own change ([`Run::Done`]).

#[cfg(test)]
mod agent_parity;
pub mod art_filter;
pub mod auto;
pub mod card_delete;
pub mod auto_texture;
pub mod backdrop;
pub mod list;
#[cfg(test)]
mod parity;
pub mod remove;
pub mod caption;
pub mod label;
pub mod label_name;
pub mod cover;
pub mod develop;
pub mod flag;
pub mod hdr;
pub mod sync;
pub mod listing;
pub mod hdr_mosaic;
pub mod hdr_orient;
pub mod hdr_region;
pub mod history;
mod change;
pub mod keys;
pub mod look_match;
pub mod wb_match;
pub mod mask;
pub mod models;
pub mod name;
pub mod order;
pub mod photo_collection;
pub mod photo_delete;
pub mod photo_remove;
pub mod photo_export;
pub mod problem_report;
pub mod load_check;
pub mod update_check;
pub mod handlers;
pub mod saves;
pub mod event_edits;
pub mod mcp_tools;
pub mod queries;
pub mod vibe;
pub mod stack;
pub mod collection;
pub mod collection_privacy;
pub mod collection_status;
pub mod score;
pub mod shortlist;
pub mod tag;
pub mod timeline;
pub use change::{apply_change, record_change, Recorded};
pub use list::{find, for_tool, init, init_on, list, tool_name, COMMANDS};

use serde_json::{json, Value};
use storylight_bus::{timing, Message};
use storylight_catalog::{Actor, Catalog, CatalogTx, Fact, Op, SeqId};

/// Is there a catalog row for this photo's path text? Text that is no place has none (the answer the lookup always gave for an unknown path).
pub(crate) fn photo_known(cat: &Catalog, text: &str) -> anyhow::Result<bool> {
    match storylight_ingest::location::File::parse(text) {
        Ok(file) => cat.photo_exists(&file),
        Err(_) => Ok(false),
    }
}

/// [`photo_known`] inside a transaction.
pub(crate) fn photo_known_tx(tx: &CatalogTx, text: &str) -> anyhow::Result<bool> {
    match storylight_ingest::location::File::parse(text) {
        Ok(file) => tx.photo_exists(&file),
        Err(_) => Ok(false),
    }
}

/// What a command can see when it is asked to run (or whether it can).
pub struct Ctx<'a> {
    pub cat: &'a Catalog,
    pub msg: &'a Message,
    /// The bus the command runs on; a command that needs its own lane steps
    /// (`stack.reset`) sends them through it.
    pub bus: &'a storylight_bus::Bus,
}

/// Test only: the tests that register the command lanes on the process-wide bus take turns (a topic takes one receiver, and the lanes drop with their test).
#[cfg(test)]
pub(crate) static GLOBAL_BUS_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The catalog handles the command lane serves, by address: a row that starts background work needs the `Arc` (a job outlives the call) and its `Ctx` holds
/// only a reference. [`init_on`] records its catalog here; a catalog nobody recorded has none (a test that runs a row by hand).
static ARCS: std::sync::Mutex<Vec<(usize, std::sync::Arc<Catalog>)>> = std::sync::Mutex::new(Vec::new());

/// Remember the lane's catalog handle for [`arc_of`].
pub fn remember_arc(cat: &std::sync::Arc<Catalog>) {
    let mut v = ARCS.lock().unwrap_or_else(|e| e.into_inner());
    let key = std::sync::Arc::as_ptr(cat) as usize;
    if !v.iter().any(|(k, _)| *k == key) {
        v.push((key, cat.clone()));
    }
}

/// The handle of `cat`, if its lane recorded one.
pub fn arc_of(cat: &Catalog) -> Option<std::sync::Arc<Catalog>> {
    let key = cat as *const Catalog as usize;
    ARCS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key).map(|(_, a)| a.clone())
}

/// Whether a command that shows the file it wrote should show it: yes unless the payload says `"reveal": false` (the palette sends none).
pub(crate) fn reveal_wanted(payload: &Value) -> bool {
    payload.get("reveal").and_then(Value::as_bool).unwrap_or(true)
}

/// One command.
pub struct CommandSpec {
    /// Stable id and bus request topic: `photo.flag.set`.
    pub id: &'static str,
    /// Human words: "Flag as pick".
    pub label: &'static str,
    /// The UI actions this command runs and the keys that run them by default.
    /// One command can have several (P, X and U are `photo.flag.set` with
    /// three values).
    pub bindings: &'static [Binding],
    /// JSON Schema (as JSON text) for the request payload.
    pub params: &'static str,
    /// Why it cannot run now, or `Ok`. Reads the catalog and the request;
    /// never blocks.
    pub enabled: fn(&Ctx) -> Result<(), String>,
    /// Do it: the Ops of the change, or the reply of one already made.
    pub run: fn(&Ctx) -> Result<Run, String>,
    /// How agents see it: `None` = not offered over MCP.
    pub mcp: Option<Agent>,
    /// What it does to the world, stated once per kind (never per call): what it reads and writes, whether its result is somebody's
    /// decision or can be worked out again, whether it can be undone. Required: a row without it does not compile
    /// (docs/design/work-scheduling.md 11.2; #988). Behaviours are derived from these, never switched per row (JW 215).
    pub effects: Effects,
}

/// A place a command reads or writes (the "what it reads and writes" of [`Effects`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    /// The catalog database: photos, edits, flags, stacks, history.
    Catalog,
    /// The photo files and the sidecars beside them: read, moved or written.
    PhotoFiles,
    /// Caches that can be rebuilt: thumbnails, renders, fills, merge drafts.
    Cache,
    /// The AI models on disk.
    Models,
    /// The page's and the render thread's own state: what is on screen, a card opened. Nothing of it is kept.
    Window,
    /// The task list: the command starts, or stops, a background task.
    Tasks,
    /// The app's own files outside the library: logs, traces, the flight recorder.
    Logs,
    /// Something of the user's outside Storylight's own folders and the photos: the OS clipboard, another program's config.
    Outside,
}

/// Whose is the result: somebody's decision, which only they can make again, or something worked out from other things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// A choice of the user's or an agent's (a flag, an edit, a name): losing it loses their work.
    Decision,
    /// Worked out from other things (a thumbnail, a list, a score): can be made again.
    Recomputable,
}

/// Whether the history can take the command back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    /// One step in a history: undo restores what it changed.
    Undoable,
    /// It cannot be taken back: a command that only reads, files written out, a download, a task started or stopped.
    Not,
}

/// What a command row states about its kind of work (#988). `reads` and `writes` name the places; a row that writes nothing has
/// nothing to undo (`Undo::Not`) and nothing it decides (`Kept::Recomputable`).
#[derive(Clone, Copy, Debug)]
pub struct Effects {
    pub reads: &'static [Store],
    pub writes: &'static [Store],
    pub kept: Kept,
    pub undo: Undo,
}

impl Effects {
    /// A setter of the catalog that is one step in the history (a flag, a label, a name, an order): the commonest kind.
    pub const CATALOG_STEP: Effects = Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable };
    /// A step that changes a photo's flag or stored edit: the sidecar writer wakes on `photo.flag.` and `develop.` (main.rs) and rewrites the
    /// photo's .xmp beside the file, so it writes the photo files too.
    /// (`develop.set` is this too, with one exception the table cannot say: the Develop screen's own save mid-drag, `step: false`, stores the edit and writes no history step.)
    pub const EDIT_STEP: Effects = Effects { reads: &[Store::Catalog], writes: &[Store::Catalog, Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Undoable };
    /// A question the catalog answers: writes nothing.
    pub const CATALOG_QUERY: Effects = Effects { reads: &[Store::Catalog], writes: &[], kept: Kept::Recomputable, undo: Undo::Not };
    /// A request to the page for something on screen: nothing is kept.
    pub const WINDOW_ONLY: Effects = Effects { reads: &[], writes: &[Store::Window], kept: Kept::Recomputable, undo: Undo::Not };
}

/// What a command's `run` answers with.
pub enum Run {
    /// A change for [`execute`] to make: apply the Ops in one transaction,
    /// record what changed in the history, publish the facts, and reply.
    Ops(Change),
    /// The same, folded into the step the request id names when nothing came between (#1141, `change::apply_change_into`).
    OpsInto(Change, String),
    /// The command already made (and recorded) its own change, or changed
    /// nothing; this is its reply. `stack.set` and `stack.reset` (their reply
    /// carries the new groupings), `develop.set` (it writes the whole edit and
    /// records only the settings the gesture changed) and `history.undo|redo`
    /// (they step the history themselves) answer this way.
    Done(Value),
}

/// A change as a command builds it. `build` runs inside the transaction, so a
/// command that reads the catalog to decide its Ops (a reorder reads the current
/// positions) sees the same state it then writes.
pub struct Change {
    pub build: Box<dyn FnOnce(&CatalogTx) -> anyhow::Result<Vec<Op>>>,
    /// The history scope the entry goes in.
    pub scope: String,
    pub actor: Actor,
    pub seq: SeqId,
    /// Why the change was made, as stack facts say it (`update`, `order`).
    pub cause: &'static str,
    /// The history label, once the change is known ("Pick 3 frames").
    pub label: Box<dyn FnOnce(&Done) -> String>,
    /// The reply to the sender, once the change is made.
    pub reply: Box<dyn FnOnce(&Catalog, &Done) -> Result<Value, String>>,
}

/// What a [`Change`] did: the facts it made true (none if nothing changed) and,
/// once built, the reply.
pub struct Done {
    pub facts: Vec<Fact>,
    pub reply: Value,
}

/// Publish what a change made true, each fact on its own topic. `by` is the
/// request's id; `cause` says why a stack changed (`update`, `order`, `undo`).
pub fn publish_facts(facts: &[Fact], by: &str, actor: Actor, cause: &str) {
    for fact in facts {
        match fact {
            Fact::Flags(changes) => flag::publish_changed(changes, by, actor),
            Fact::Stacks { collection, kinds } => stack::publish(collection, by, cause, kinds),
            Fact::Develop { path, edit } => develop::publish_changed(path, edit),
            Fact::Cover { collection, cover } => cover::publish_changed(collection, cover.as_deref()),
            Fact::HdrRegions { merge } => hdr_region::publish_changed(merge),
            Fact::Caption { path, caption } => caption::publish_changed(path, caption.as_deref()),
            Fact::Label { path, slot } => label::publish_changed(path, *slot),
            Fact::LabelName { slot, name } => label_name::publish_changed(*slot, name),
            Fact::Tag { path, tag, edit } => tag::publish_changed(path, tag, *edit),
            Fact::Score { path, score } => score::publish_changed(path, *score),
            Fact::Shortlist { path, on } => shortlist::publish_changed(path, *on),
            Fact::Collection { path, name, removed } => collection::publish_changed(path, name, *removed),
            Fact::Privacy { path, archived, sensitive } => collection_privacy::publish_changed(path, *archived, *sensitive),
            Fact::Status { path, status } => collection_status::publish_changed(path, *status),
            Fact::Moved { from, to, files } => photo_collection::publish_changed(from, to, files),
            Fact::Removed { collection, files, back } => photo_remove::publish_changed(collection, files, *back),
            Fact::EventEdits { scope } => event_edits::publish_changed(scope),
        }
    }
}

/// One keyboard action: a name in the UI's `KEYMAP`, the words for it, its
/// default keys (`KeyboardEvent.key` values, which the UI matches
/// case-insensitively) and the fixed part of the request it sends.
pub struct Binding {
    pub action: &'static str,
    pub label: &'static str,
    pub keys: &'static [&'static str],
    /// JSON object merged into the request payload ("{\"flag\":1}").
    pub params: &'static str,
}

/// A command as an MCP tool. The tool is named from the id (`photo_flag_set`);
/// its arguments are the agent's, who knows collection ids and filenames, not
/// the bus payload's absolute paths, and `mcp.rs` translates one into the other.
pub struct Agent {
    /// The tool description.
    pub about: &'static str,
    /// JSON Schema (as JSON text) for the tool's arguments.
    pub params: &'static str,
}

/// The topic a refused request is announced on, for the screen to say so: `{ command, error }`.
pub const REQUEST_REFUSED: &str = "request/refused";

/// Whether `p` names a file by its full path: a drive (`E:/x` or `E:\x`), a share (`\\host\x`) or a root (`/x`). A file name alone is not.
fn is_full_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')) || p.starts_with("\\\\") || p.starts_with('/')
}

/// A request that names photos (`paths`, and the `from` of a paste or a look match) names each by its full path. A bare file name
/// (`x.cr3`, what a tile shows) is always refused, naming the entry: it would otherwise be flagged, edited or exported as a file nobody
/// has, or silently as nothing. A full path the catalog does not know yet is accepted if it is a photo file that exists (its row is
/// created, as before) and refused by name if the file is missing or is not a photo.
fn check_photo_paths(cat: &Catalog, payload: &Value) -> Result<(), String> {
    let mut named: Vec<&str> = Vec::new();
    match payload.get("paths") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            for v in a {
                named.push(v.as_str().ok_or_else(|| format!("paths holds something that is not a path: {v}"))?);
            }
        }
        Some(other) => return Err(format!("paths is a list of full photo paths, not {other}")),
    }
    // With paths, `from` is the photo a paste or a look match copies from; without them it is something else (the folder a move leaves).
    if let Some(from) = payload.get("from").and_then(Value::as_str).filter(|s| !s.is_empty() && payload.get("paths").is_some()) {
        named.push(from);
    }
    for p in named {
        if !is_full_path(p) {
            return Err(format!("{p:?} is not a full path: a photo is named by its full path, not by the file name a tile shows"));
        }
        // A photo the catalog does not have yet is fine when it is a photo file that exists (the change creates its row, as it always did);
        // a file that is not there, or is not a photo, is refused by name.
        if !crate::commands::photo_known(cat, p).map_err(|e| e.to_string())? {
            let file = std::path::Path::new(p);
            if !file.exists() {
                return Err(format!("{p} does not exist: no photo there, and none in the catalog"));
            }
            if !file.is_file() || !storylight_ingest::is_media_path(file) {
                return Err(format!("{p} is not a photo file, so no photo can be named by it"));
            }
        }
    }
    Ok(())
}

/// The receiver behind every row: check the command is enabled, run it, and
/// make the change it asks for.
pub fn execute(spec: &CommandSpec, cat: &Catalog, bus: &storylight_bus::Bus, msg: &Message) -> Result<Value, String> {
    let ctx = Ctx { cat, msg, bus };
    if let Err(error) = check_photo_paths(cat, &msg.payload) {
        crate::applog::warn("proc", &format!("{} refused: {error}", spec.id));
        crate::bus_bridge::publish(REQUEST_REFUSED, json!({ "command": spec.id, "error": error }));
        return Err(error);
    }
    (spec.enabled)(&ctx)?;
    timing::log_event("prepared");
    storylight_catalog::timing::begin();
    let done = (spec.run)(&ctx).and_then(|run| match run {
        Run::Done(reply) => Ok(reply),
        Run::Ops(change) => apply_change(cat, spec.id, &msg.id, change).map(|d| d.reply),
        Run::OpsInto(change, into) => change::apply_change_into(cat, spec.id, &msg.id, change, Some(&into)).map(|d| d.reply),
    });
    for (name, at) in storylight_catalog::timing::take() {
        timing::log_event_at(name, at);
    }
    done
}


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
    let g = crate::library_cmds::shown_stacks(cat, path)?;
    serde_json::to_value(g).map_err(|e| e.to_string())
}

/// How long the fastest of `n` runs of a lane step took (FPA 4259, #1025). A test that says a command holds the lane for under so many ms times the step `n`
/// times and asserts on the fastest: load (a neighbour's build) can only make a run slower, so the minimum still fails every time for a step that decodes or
/// reads a file, and ignores a stolen time slice. `step` is run `n` times, each run timed alone.
#[cfg(test)]
pub fn hold_time_min_of<T>(n: usize, mut step: impl FnMut() -> T) -> std::time::Duration {
    (0..n.max(1))
        .map(|_| {
            let t = std::time::Instant::now();
            let _ = step();
            t.elapsed()
        })
        .min()
        .expect("at least one run")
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const VERBS: &str = "set|add|remove|open|close|toggle|select|undo|redo|reset|list|get|run|search|render|cancel";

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

    /// #988: every row states its effects (the field is required, so a row without them does not compile), and they agree with each other and
    /// with the verb in the id: a `get` or `list` writes nothing; a row that writes nothing decides nothing and has nothing to undo; an
    /// undoable row writes the catalog (the history lives there).
    #[test]
    fn every_rows_effects_agree_with_each_other_and_with_its_verb() {
        for c in COMMANDS {
            let e = &c.effects;
            let verb = c.id.rsplit('.').next().unwrap();
            if matches!(verb, "get" | "list") {
                assert!(e.writes.is_empty(), "'{}' reads, so it writes nothing", c.id);
            }
            if e.writes.is_empty() {
                assert_eq!((e.kept, e.undo), (Kept::Recomputable, Undo::Not), "'{}' writes nothing: nothing to decide, nothing to undo", c.id);
            }
            if e.undo == Undo::Undoable {
                assert!(e.writes.contains(&Store::Catalog), "'{}' is undoable, so it writes the catalog's history", c.id);
                assert_eq!(e.kept, Kept::Decision, "'{}': a step in the history is somebody's decision", c.id);
            }
            if e.writes == [Store::Window] {
                assert!(e.reads.is_empty() && e.undo == Undo::Not, "'{}' only asks the screen", c.id);
            }
        }
    }

    /// #988 sha 4: `crates/mcp-proxy/tools.json` (the relay's fallback list) is what `mcp_tools::TOOLS` writes: the tools' names, descriptions and schemas
    /// are written once. With `STORYLIGHT_WRITE_TOOLS=1` the test writes the file instead of comparing. The facts of each tool agree as the rows' do.
    #[test]
    fn the_tools_file_is_what_the_table_writes() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mcp-proxy/tools.json");
        let want = mcp_tools::tools_json();
        if std::env::var_os("STORYLIGHT_WRITE_TOOLS").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(&want).unwrap() + "\n").unwrap();
        }
        let have: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(have, want, "crates/mcp-proxy/tools.json is not what commands/mcp_tools.rs says: regenerate it (see that file's header)");
        let mut names: Vec<_> = mcp_tools::TOOLS.iter().map(|t| t.name).collect();
        names.sort();
        assert!(names.windows(2).all(|w| w[0] != w[1]), "a tool is listed twice");
        for t in mcp_tools::TOOLS {
            let e = t.effects;
            if e.writes.is_empty() {
                assert!(e.kept == Kept::Recomputable && e.undo == Undo::Not, "'{}' writes nothing, so nothing of it is kept or undone", t.name);
            }
            if e.undo == Undo::Undoable {
                assert!(e.writes.contains(&Store::Catalog) && e.kept == Kept::Decision, "'{}' is undoable, so it writes the catalog as a decision", t.name);
            }
            if t.name.ends_with("_get") || t.name.ends_with("_list") {
                assert!(e.kept == Kept::Recomputable && !e.writes.iter().any(|w| matches!(w, Store::Catalog | Store::PhotoFiles)), "'{}' only reads", t.name);
            }
        }
    }

    /// #988 sha 3b: `handlers::HANDLERS` is the list of `generate_handler!` in main.rs, entry for entry, so a handler cannot be added without its
    /// facts and a table entry cannot outlive its handler; and each entry's facts agree with each other as the rows' do.
    #[test]
    fn the_handler_table_is_the_handler_list_of_main_rs() {
        let main = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).unwrap();
        let from = main.find("generate_handler![").expect("main.rs registers handlers") + "generate_handler![".len();
        let block = &main[from..from + main[from..].find("])").unwrap()];
        let mut listed: Vec<String> = block
            .lines()
            .map(|l| l.split("//").next().unwrap().trim().trim_end_matches(',').trim())
            .filter(|l| !l.is_empty())
            .map(|l| l.rsplit("::").next().unwrap().to_string())
            .collect();
        let mut table: Vec<String> = handlers::HANDLERS.iter().map(|(n, _)| n.to_string()).collect();
        listed.sort();
        table.sort();
        assert!(listed.len() > 100, "the block was read ({} entries)", listed.len());
        let dup: Vec<_> = table.windows(2).filter(|w| w[0] == w[1]).collect();
        assert!(dup.is_empty(), "a handler is listed twice: {dup:?}");
        let missing: Vec<_> = listed.iter().filter(|n| !table.contains(n)).collect();
        let stale: Vec<_> = table.iter().filter(|n| !listed.contains(n)).collect();
        assert!(missing.is_empty(), "handlers with no facts in commands/handlers.rs: {missing:?}");
        assert!(stale.is_empty(), "entries of commands/handlers.rs that main.rs no longer registers: {stale:?}");
        for (name, e) in handlers::HANDLERS {
            if e.writes.is_empty() {
                assert!(e.kept == Kept::Recomputable && e.undo == Undo::Not, "'{name}' writes nothing, so nothing of it is kept or undone");
            }
            if e.undo == Undo::Undoable {
                assert!(e.writes.contains(&Store::Catalog) && e.kept == Kept::Decision, "'{name}' is undoable, so it writes the catalog as a decision");
            }
            if e.writes == [Store::Window] {
                assert!(e.kept == Kept::Recomputable && e.undo == Undo::Not, "'{name}' only moves the window's state, which is nobody's decision");
            }
        }
    }

    /// #1047: four entries said what the code does not (found by the 12-13 review, each checked against its code): the export records one
    /// library history step (`photo_export::record`: undoable, a catalog write and a decision, as every undoable entry is), a recycle forgets the
    /// photo in the catalog (`photo_forget`), and a handler states what its twin row states when both call the same function.
    #[test]
    fn a_trace_is_shown_unless_the_sender_says_not_to() {
        assert!(reveal_wanted(&json!({})), "the palette sends nothing: shown, as before");
        assert!(reveal_wanted(&json!({ "reveal": true })));
        assert!(!reveal_wanted(&json!({ "reveal": false })), "the Efficiency tab has its own Show file");
        assert!(find("trace.run").unwrap().params.contains("reveal"), "the row's schema names it");
    }

    #[test]
    fn the_export_the_recycle_and_the_shot_info_say_what_they_do() {
        let row = find("photo.export.run").expect("the agent's export row");
        let handler = |name: &str| handlers::HANDLERS.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("handler {name}")).1;
        assert!(handlers::HANDLERS.iter().all(|(n, _)| *n != "library_recycle_file" && *n != "photo_export_run"), "an undecodable file is deleted through photo.delete.run: no handler of its own (#1048 4b)");
        // the row records one history step for the agent (Actor::Assistant) and none for the person's own Export screen (Actor::User; export.rs, FPA 4061)
        let e = row.effects;
        assert_eq!((e.undo, e.kept), (Undo::Undoable, Kept::Decision), "the agent's export records a history step the user can undo");
        assert!(e.writes.contains(&Store::Catalog) && e.writes.contains(&Store::PhotoFiles), "it writes the files and the history step");
    }

    /// #988: a row that reaches a catalog call that dirties a sidecar (the flag, a develop edit, a label, a label's name, a caption, moved files:
    /// each sets `xmp_dirty`, and the writer rewrites the .xmp beside the photo at its next drain) lists PhotoFiles. Keyed on the CAUSE, read from the
    /// source of each command module, not on the topic's prefix: a row named otherwise (a label, a caption, an Auto) dirties sidecars as well.
    #[test]
    fn a_row_that_dirties_a_sidecar_lists_the_photo_files() {
        const DIRTIES: &[&str] = &[
            "Op::SetFlag", "Op::SetLabel", "Op::SetLabelName", "Op::SetCaption", "Op::SetDevelop", "Op::MoveFiles", "develop_write", "develop_set", ".set_flag(",
            "develop::many", "develop::TOPIC",
        ];
        // each command module that reaches one, and the rows that run from it and do
        const REACHING: &[(&str, &[&str])] = &[
            ("art_filter", &["develop.artfilter.run"]),
            ("auto", &["develop.auto.run", "develop.auto.strength.set"]),
            ("backdrop", &["develop.backdrop.smooth.run"]),
            ("caption", &["photo.caption.set"]),
            ("develop", &["develop.set", "develop.rotate.run", "develop.wb.eyedropper.run"]),
            ("flag", &["photo.flag.set"]),
            ("hdr", &["hdr.merge.run"]),
            ("history", &["history.undo", "history.redo"]),
            ("label", &["photo.label.set"]),
            ("label_name", &["label.name.set"]),
            ("look_match", &["develop.look.run"]),
            ("wb_match", &["develop.wb.match.run"]),
            ("mask", &["develop.mask.add", "develop.mask.sky.set"]),
            ("photo_collection", &["photo.collection.set"]),
            ("remove", &["develop.remove.run"]),
            ("vibe", &["develop.vibe.run"]),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let reaches = |module: &str| -> bool {
            let src = std::fs::read_to_string(dir.join(format!("{module}.rs"))).unwrap_or_else(|e| panic!("{module}.rs: {e}"));
            let code = src.split("\n#[cfg(test)]").next().unwrap(); // the module-level test mod: a #[cfg(test)] item inside the code (an indented one) is code
            DIRTIES.iter().any(|d| code.contains(d))
        };
        let modules: Vec<String> = std::fs::read_to_string(dir.join("mod.rs"))
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("pub mod ").map(|m| m.trim_end_matches(';').to_string()))
            .filter(|m| !matches!(m.as_str(), "list" | "handlers" | "mcp_tools")) // tables: their words name the calls, they make none
            .collect();
        for m in &modules {
            if reaches(m) {
                assert!(REACHING.iter().any(|(n, _)| n == m), "command module '{m}' reaches a call that dirties a sidecar: name its rows in REACHING, with PhotoFiles");
            }
        }
        for (m, ids) in REACHING {
            assert!(reaches(m), "'{m}' no longer reaches a sidecar-dirtying call: drop it from REACHING");
            for id in *ids {
                let row = COMMANDS.iter().find(|c| c.id == *id).unwrap_or_else(|| panic!("{id} is a row"));
                assert!(row.effects.writes.contains(&Store::PhotoFiles), "'{id}' reaches a call that dirties a sidecar, so it lists PhotoFiles");
            }
        }
    }

    /// One word for the concept (#590): the UI and the command descriptions say "stack",
    /// never the old word. (Words that merely contain it, like "compile", are fine.)
    #[test]
    fn nothing_the_user_or_the_assistant_reads_says_the_old_word() {
        let old = ["pi", "le"].concat();
        let says_it = |text: &str| {
            let lower = text.to_lowercase();
            lower.match_indices(&old).any(|(i, _)| !lower[..i].ends_with("com"))
        };
        for c in COMMANDS {
            let agent = c.mcp.as_ref().map_or(String::new(), |m| format!("{} {}", m.about, m.params));
            assert!(
                !says_it(c.id) && !says_it(c.label) && !says_it(c.params) && !says_it(&agent),
                "command {} says the old word",
                c.id
            );
        }
        // (The UI's own files are checked in tools/ui-smoke/contract-values.js.)
    }

    #[test]
    fn every_command_takes_an_object_of_params() {
        for c in COMMANDS {
            let v: Value = serde_json::from_str(c.params).unwrap_or_else(|e| panic!("{}: {e}", c.id));
            assert_eq!(v["type"], "object", "{}", c.id);
        }
    }

    /// The UI ships a default keymap so keys work from the first frame; the registry is the source and the UI's table a copy. The two are
    /// compared in tools/ui-smoke/contract-values.js (#779), against the bindings written to tools/ui-smoke/rust-facts.json. This keeps the
    /// registry's side: the bound actions are these, and each binding's params is a JSON object.
    #[test]
    fn the_default_bindings_are_the_twenty_two_actions_and_take_object_params() {
        let mut seen = 0;
        for c in COMMANDS {
            for b in c.bindings {
                let p: Value = serde_json::from_str(b.params).unwrap();
                assert!(p.is_object(), "{}: params is a JSON object", b.action);
                seen += 1;
            }
        }
        assert_eq!(seen, 24, "the freeze mark (#1099), pick, reject, unflag, keep (#1073), the six color label actions, the five score actions (#710), shortlist (#839), cover, copy settings, paste settings, the crop tool, the eyedropper, show before (#1092) and open Settings are the bound actions");
    }

    /// #1048 step 2: no file but `change.rs` can record a history step. Every catalog change goes through `apply_change` (an Op list) or
    /// `record_change` (a writer that states its own forward and inverse Op), which share one tail: the entry only if something changed, the facts
    /// after the commit, the timing and the 20 ms line. A writer that called the history itself would skip that tail.
    #[test]
    fn only_change_rs_records_a_history_step() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let (record, entry) = (concat!("history::", "record"), concat!("history::", "Entry"));
        let mut offenders = Vec::new();
        for f in files {
            if f.file_name().is_some_and(|n| n == "change.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            for (i, line) in text.lines().enumerate() {
                if !line.trim_start().starts_with("//") && (line.contains(record) || line.contains(entry)) {
                    offenders.push(format!("{}:{}", f.file_name().unwrap().to_string_lossy(), i + 1));
                }
            }
        }
        assert!(offenders.is_empty(), "these record a step themselves, not through apply_change or record_change: {offenders:?}");
    }

    /// A flag and the undo sent right after it are served in that order, every
    /// time: the undo finds the flag's step and takes it back. (On a receiver
    /// each they raced, and an undo could find nothing and be followed by the edit.)
    #[test]
    fn an_undo_sent_right_after_an_edit_never_overtakes_it() {
        let d = std::env::temp_dir().join(format!("sl-cmd-lane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = init_on(bus, cat.clone());
        let wait = std::time::Duration::from_secs(10);
        for i in 0..150 {
            bus.request(Message::backend("photo.flag.set", json!({"paths": ["c:/shoot/a.cr3"], "flag": "pick"}))).unwrap();
            let undo = bus.call(Message::backend("history.undo", json!({"scope": "library"})), wait).unwrap();
            assert_eq!(undo["status"], "applied", "round {i}: the undo ran before the edit: {undo}");
            assert_eq!(cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse("c:/shoot/a.cr3").unwrap())).unwrap(), 0, "round {i}: the flag is back off");
        }
    }

    /// `stack.reset` re-clusters for seconds. That must not hold the lane: a flag
    /// sent while the scan runs is answered before the scan ends, and the reset
    /// is still one undoable step that restores what it removed.
    #[test]
    fn a_flag_is_answered_while_a_reset_scan_is_still_running() {
        let d = std::env::temp_dir().join(format!("sl-cmd-reset-lane-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Arc::new(Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = init_on(bus, cat.clone());
        cat.collection_add("c:/shoot", "Shoot", "import").unwrap();
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let (started_tx, started) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = std::sync::Mutex::new(released);
        let slow_cat = cat.clone();
        // The real stack.reset runs `commands::scan`; this stands in with a scan that waits.
        let _slow = bus.receive("test.reset.slow", move |m| {
            stack::handle_reset(bus, &slow_cat, m, &|_, _, _| {
                started_tx.send(()).unwrap();
                released.lock().unwrap().recv_timeout(std::time::Duration::from_secs(20)).map_err(|e| e.to_string())?;
                Ok(Value::Null)
            })
        });
        let wait = std::time::Duration::from_secs(10);
        let reset = std::thread::spawn(move || {
            bus.call(Message::backend("test.reset.slow", json!({"path": "c:/shoot"})), std::time::Duration::from_secs(30))
        });
        started.recv_timeout(wait).expect("the scan started");
        let t = std::time::Instant::now();
        let r = bus.call(Message::backend("photo.flag.set", json!({"paths": ["c:/shoot/a.cr3"], "flag": "pick"})), wait).unwrap();
        assert_eq!(r["count"], 1, "the flag was answered while the scan was still blocked");
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        release.send(()).unwrap();
        reset.join().unwrap().unwrap();
        // The lane is usable afterwards and the flag is still one undo step.
        let undo = bus.call(Message::backend("history.undo", json!({"scope": "library"})), wait).unwrap();
        assert_eq!(undo["status"], "applied");
    }

    /// #151: the hue eyedropper reads the hue a range mask would see: a blue spot and a green one on the
    /// same photo give their own hues (to a degree or two), a grey spot has none, and the command is a read.
    #[test]
    fn the_hue_eyedropper_reads_the_hue_of_the_spot_and_refuses_a_grey() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("the_hue_eyedropper_reads_the_hue_of_the_spot_and_refuses_a_grey") {
            return;
        }
        let d = std::env::temp_dir().join(format!("sl-cmd-huepick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // 300x100: a sky blue third, a leaf green third, a mid grey third
        image::RgbImage::from_fn(300, 100, |x, _| match x {
            0..=99 => image::Rgb([90u8, 140, 230]),
            100..=199 => image::Rgb([60, 160, 50]),
            _ => image::Rgb([128, 128, 128]),
        })
        .save(d.join("hues.png"))
        .unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let path = d.join("hues.png").to_string_lossy().replace('\\', "/");
        let (blue, sat) = crate::commands::develop::hue_at(&cat, &path, 1.0 / 6.0, 0.5).unwrap();
        assert!((blue - 218.6).abs() < 2.5, "a sky blue: {blue}");
        assert!((sat - 60.9).abs() < 3.0, "its saturation: {sat}");
        let (green, _) = crate::commands::develop::hue_at(&cat, &path, 0.5, 0.5).unwrap();
        assert!((green - 114.5).abs() < 2.5, "a leaf green: {green}");
        let grey = crate::commands::develop::hue_at(&cat, &path, 5.0 / 6.0, 0.5).unwrap_err();
        assert!(grey.contains("grey"), "{grey}");
        assert!(crate::commands::develop::hue_at(&cat, &path, 1.5, 0.5).is_err(), "a spot outside the frame is refused");
        // the command answers the same, and changes nothing
        let m = Message::backend("develop.hue.get", json!({"path": path, "x": 1.0 / 6.0, "y": 0.5}));
        let reply = execute(find("develop.hue.get").unwrap(), &cat, storylight_bus::bus(), &m).unwrap();
        assert_eq!(reply["hue"].as_f64().unwrap() as f32, blue);
        assert!(cat.develop_get(&path).unwrap().is_none(), "a read leaves no edit behind");
    }

    /// #648: the white balance eyedropper. A grey card under a warm cast: the picker's Temp and Tint
    /// neutralise it (through the shader's own gains), the command sets what the app's click
    /// reads, one click is one undo step in the photo's own history, and a clipped or dark spot is
    /// refused with the reason and changes nothing.
    #[test]
    fn the_white_balance_eyedropper_neutralises_the_spot_and_is_one_undo_step() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("the_white_balance_eyedropper_neutralises_the_spot_and_is_one_undo_step") {
            return;
        }
        let d = std::env::temp_dir().join(format!("sl-cmd-wbpick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // 240x160: left quarter blown white, a warm "grey card" in the middle, right quarter near black.
        let card = [150u8, 140, 128];
        image::RgbImage::from_fn(240, 160, |x, _| match x {
            0..=59 => image::Rgb([255, 255, 255]),
            60..=179 => image::Rgb(card),
            _ => image::Rgb([2, 2, 2]),
        })
        .save(d.join("card.png"))
        .unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let path = d.join("card.png").to_string_lossy().replace('\\', "/");
        let pick = |x: f64, y: f64| {
            let m = Message::backend("develop.wb.eyedropper.run", json!({"path": path, "x": x, "y": y}));
            execute(find("develop.wb.eyedropper.run").unwrap(), &cat, storylight_bus::bus(), &m)
        };
        let stored = || -> Value { serde_json::from_str(&cat.develop_get(&path).unwrap().map(|(j, _)| j).unwrap_or("{}".into())).unwrap() };
        let number = |k: &str| stored()[k].as_f64().unwrap_or(0.0);

        let reply = pick(0.5, 0.5).unwrap();
        let (temp, tint) = (number("temp") as f32, number("tint") as f32);
        assert!(temp < -5.0, "a warm card is cooled: temp {temp}");
        assert_eq!((reply["temp"].as_f64().unwrap() as f32, reply["tint"].as_f64().unwrap() as f32), (temp, tint));
        let lin = |v: u8| {
            let c = v as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let gain = storylight_pipeline::color::white_balance_gain(temp / 100.0, tint / 100.0);
        let out: Vec<f32> = (0..3).map(|c| lin(card[c]) * gain[c]).collect();
        let mean = out.iter().sum::<f32>() / 3.0;
        assert!(out.iter().all(|c| (c - mean).abs() < 0.03 * mean), "the card is neutral after it: {out:?} from temp {temp} tint {tint}");
        // The app's click reads the same two numbers as the command wrote.
        assert_eq!(crate::commands::develop::wb_eyedropper(&cat, &path, 0.5, 0.5).unwrap(), (temp, tint));

        // One pick, one step in the photo's own history: undo puts both sliders back.
        assert_eq!(cat.history_list(&crate::commands::develop::scope(&path), 10).unwrap().len(), 1);
        let undo = Message::backend("history.undo", json!({"image": path}));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!((number("temp"), number("tint")), (0.0, 0.0), "one undo undoes both");

        // Clipped and dark spots are refused with the reason, and nothing is written.
        let e = pick(0.1, 0.5).unwrap_err();
        assert!(e.contains("clipped"), "{e}");
        let e = pick(0.95, 0.5).unwrap_err();
        assert!(e.contains("black") || e.contains("dark"), "{e}");
        assert_eq!(number("temp"), 0.0, "a refused spot changes nothing");
        assert!(pick(1.5, 0.5).unwrap_err().contains("fractions"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #529: a caption on several photos is one step, a repeat records nothing, undo and redo put it
    /// back, and a photo the catalog does not have is not made.
    #[test]
    fn a_caption_is_one_undo_step_for_all_its_photos() {
        let d = std::env::temp_dir().join(format!("sl-cmd-caption-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let (a, b) = ("c:/shoot/a.cr3", "c:/shoot/b.cr3");
        for p in [a, b] {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let spec = find("photo.caption.set").unwrap();
        let send = |caption: Value| {
            let m = Message::backend("photo.caption.set", json!({"paths": [a, b], "caption": caption}));
            execute(spec, &cat, storylight_bus::bus(), &m)
        };
        let caption = |p: &str| cat.transaction(|tx| tx.caption_of(&storylight_ingest::location::File::parse(p).unwrap())).unwrap();
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        assert_eq!(send(json!("misty morning")).unwrap()["count"], 2);
        assert_eq!((caption(a).as_deref(), caption(b).as_deref()), (Some("misty morning"), Some("misty morning")));
        assert_eq!(steps(&cat), before + 1, "two photos, one step");
        assert_eq!(send(json!("misty morning")).unwrap()["count"], 0, "the same caption again changes nothing");
        assert_eq!(steps(&cat), before + 1, "...and is not a step");
        let undo = Message::backend("history.undo", json!({"scope": "library"}));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!((caption(a), caption(b)), (None, None), "one undo takes both back");
        let redo = Message::backend("history.redo", json!({"scope": "library"}));
        execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        assert_eq!(caption(b).as_deref(), Some("misty morning"));
        assert_eq!(send(Value::Null).unwrap()["count"], 2, "null clears");
        assert_eq!(caption(a), None);
        assert!(send(json!(7)).is_err(), "a caption that is not text is refused, not taken as a clear");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #691: a tag correction on several photos is one step; a tag the photo already has records nothing; a removed tag
    /// stays gone when the stats are measured again; undo and redo put it back; an empty tag is an error.
    #[test]
    fn a_tag_correction_is_one_undo_step_and_survives_a_remeasure() {
        let d = std::env::temp_dir().join(format!("sl-cmd-tag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let (a, b) = ("c:/shoot/a.cr3", "c:/shoot/b.cr3");
        for p in [a, b] {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let measure = || {
            let dark = storylight_library::ImageStats { luma_mean: 40.0, luma_std: 30.0, chroma_mean: 0.2, ..Default::default() };
            cat.set_stats_rows(&[storylight_catalog::StatsRow { path: a.into(), stats_json: serde_json::to_string(&dark).unwrap() }]).unwrap();
        };
        measure();
        let tags_of = |p: &str| {
            let stats = cat.photo_record(&storylight_ingest::location::File::parse(p).unwrap()).unwrap().and_then(|r| r.stats_json);
            let c = crate::library_cmds::tag_corrections_of(&cat, p);
            storylight_library::tags::FrameTags::stored(p, None, stats.as_deref(), &c)
        };
        assert!(tags_of(a).problems.contains(&"underexposed".to_string()), "the analysis gives a underexposed");
        let send = |v: Value| {
            let mut payload = v;
            payload["paths"] = json!([a, b]);
            execute(find("photo.tag.set").unwrap(), &cat, storylight_bus::bus(), &Message::backend("photo.tag.set", payload))
        };
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        assert_eq!(send(json!({"add": ["Bird"]})).unwrap()["count"], 2);
        assert_eq!(steps(&cat), before + 1, "two photos, one step");
        assert_eq!(tags_of(b).objects, ["animal", "bird"], "a hand-added animal class brings animal");
        assert_eq!(tags_of(b).added, ["bird"]);
        assert_eq!(send(json!({"add": ["bird"]})).unwrap()["count"], 0, "the same tag again changes nothing");
        assert_eq!(send(json!({"add": ["underexposed"]})).unwrap()["count"], 1, "b lacks it, a has it: only b changes");
        assert_eq!(steps(&cat), before + 2, "adding what a photo already has records nothing for that photo");
        assert_eq!(cat.tag_edits_of(&storylight_ingest::location::File::parse(a).unwrap()).unwrap().get("underexposed"), None, "the analysis's own tag is not stored as an addition");

        assert_eq!(send(json!({"remove": ["underexposed"]})).unwrap()["count"], 2);
        assert_eq!(tags_of(a).removed, ["underexposed"]);
        assert!(!tags_of(a).all().contains(&"underexposed".to_string()));
        measure();
        assert!(!tags_of(a).all().contains(&"underexposed".to_string()), "a removed tag stays gone after the stats are measured again");

        let undo = Message::backend("history.undo", json!({"scope": "library"}));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert!(tags_of(a).all().contains(&"underexposed".to_string()), "undo gives the analysis's tag back");
        let redo = Message::backend("history.redo", json!({"scope": "library"}));
        execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        assert!(!tags_of(a).all().contains(&"underexposed".to_string()), "redo removes it again");

        assert_eq!(send(json!({"remove": ["bird"]})).unwrap()["count"], 2, "removing a hand-added tag drops the addition");
        assert_eq!(tags_of(b).objects, Vec::<String>::new(), "and the animal it brought");
        assert!(send(json!({"add": ["  "]})).is_err(), "an empty tag is refused");
        assert!(send(json!({})).is_err(), "no tag named");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #111: a colour label on several photos is one step, a repeat records nothing, undo and redo put it back,
    /// and a word that is not a colour is refused rather than read as a clear.
    #[test]
    fn a_color_label_is_one_undo_step_for_all_its_photos() {
        let d = std::env::temp_dir().join(format!("sl-cmd-label-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let (a, b) = ("c:/shoot/a.cr3", "c:/shoot/b.cr3");
        for p in [a, b] {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let spec = find("photo.label.set").unwrap();
        let send = |label: Value| {
            let m = Message::backend("photo.label.set", json!({"paths": [a, b], "label": label}));
            execute(spec, &cat, storylight_bus::bus(), &m)
        };
        let label = |p: &str| cat.transaction(|tx| tx.label_of(&storylight_ingest::location::File::parse(p).unwrap())).unwrap();
        let steps = |c: &Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        assert_eq!(send(json!("green")).unwrap()["count"], 2);
        assert_eq!((label(a), label(b)), (Some(3), Some(3)));
        assert_eq!(steps(&cat), before + 1, "two photos, one step");
        assert_eq!(send(json!("green")).unwrap()["count"], 0, "the same label again changes nothing");
        assert_eq!(steps(&cat), before + 1, "...and is not a step");
        let undo = Message::backend("history.undo", json!({"scope": "library"}));
        execute(find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert_eq!((label(a), label(b)), (None, None), "one undo takes both back");
        let redo = Message::backend("history.redo", json!({"scope": "library"}));
        execute(find("history.redo").unwrap(), &cat, storylight_bus::bus(), &redo).unwrap();
        assert_eq!(label(b), Some(3));
        assert_eq!(send(Value::Null).unwrap()["count"], 2, "null clears");
        assert!(send(json!("pink")).is_err() && send(json!("Green")).is_err(), "not a colour word: refused, not a clear");
        assert_eq!(label(a), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_disabled_command_returns_its_reason_and_does_not_run() {
        fn never(_: &Ctx) -> Result<(), String> {
            Err("not now".into())
        }
        fn boom(_: &Ctx) -> Result<Run, String> {
            panic!("ran a disabled command")
        }
        let spec = CommandSpec { id: "x.y.set", label: "", bindings: &[], params: "{}", enabled: never, run: boom, mcp: None, effects: Effects::WINDOW_ONLY };
        let d = std::env::temp_dir().join(format!("sl-cmd-disabled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let msg = Message::backend("x.y.set", json!({}));
        assert_eq!(execute(&spec, &cat, storylight_bus::bus(), &msg), Err("not now".to_string()));
    }

    /// A request that names photos names them by full path, each a photo the catalog knows; the first entry that is not is refused by name
    /// and nothing is changed (a bare file name, as a tile shows it, is what a screen can hand over by mistake).
    #[test]
    fn a_request_naming_a_bare_file_name_or_an_unknown_photo_is_refused_by_name_and_changes_nothing() {
        let d = std::env::temp_dir().join(format!("sl-cmd-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let history = |c: &Catalog| c.history_list("library", 10).unwrap().len();
        let flag = find("photo.flag.set").unwrap();
        let send = |spec: &CommandSpec, payload: Value| execute(spec, &cat, storylight_bus::bus(), &Message::backend(spec.id, payload));
        // a bare name, alone and among good ones
        let err = send(flag, json!({"paths": ["x.cr3"], "flag": "pick"})).unwrap_err();
        assert!(err.contains("\"x.cr3\"") && err.contains("full path"), "{err}");
        let err = send(flag, json!({"paths": ["c:/shoot/a.cr3", "x.cr3"], "flag": "pick"})).unwrap_err();
        assert!(err.contains("x.cr3"), "the entry is named: {err}");
        assert_eq!(history(&cat), 0, "nothing was flagged, not even the good entry");
        // a full path to a file that is not there, and to a file that is not a photo: refused by name, nothing flagged
        let missing = d.join("nobody.cr3").to_string_lossy().replace('\\', "/");
        let err = send(flag, json!({"paths": [missing], "flag": "pick"})).unwrap_err();
        assert!(err.contains("nobody.cr3") && err.contains("does not exist"), "{err}");
        std::fs::write(d.join("notes.txt"), b"not a photo").unwrap();
        let notes = d.join("notes.txt").to_string_lossy().replace('\\', "/");
        let err = send(flag, json!({"paths": [notes], "flag": "pick"})).unwrap_err();
        assert!(err.contains("notes.txt") && err.contains("not a photo file"), "{err}");
        assert_eq!(history(&cat), 0, "still nothing flagged");
        // every command that takes paths is held to it, and a paste's source photo too
        for id in ["photo.label.set", "photo.score.set", "develop.set", "photo.tag.set"] {
            let spec = find(id).unwrap();
            let err = send(spec, json!({"paths": ["x.cr3"], "label": "red", "score": 3, "settings": {"exposure": 0.5}, "add": ["a"]})).unwrap_err();
            assert!(err.contains("x.cr3") && err.contains("full path"), "{id}: {err}");
        }
        let err = send(find("develop.set").unwrap(), json!({"paths": ["c:/shoot/a.cr3"], "from": "x.cr3"})).unwrap_err();
        assert!(err.contains("x.cr3"), "the photo a paste copies from: {err}");
        // the same request with the full path of a known photo goes through
        assert_eq!(send(flag, json!({"paths": ["c:/shoot/a.cr3"], "flag": "pick"})).unwrap()["count"], 1);
        assert_eq!(history(&cat), 1);
        // a photo file that exists but the catalog has not met yet is accepted: its row is created, as before
        std::fs::write(d.join("new.cr3"), b"raw").unwrap();
        let fresh = d.join("new.cr3").to_string_lossy().replace('\\', "/");
        assert!(!cat.photo_exists(&storylight_ingest::location::File::parse(&fresh).unwrap()).unwrap());
        assert_eq!(send(flag, json!({"paths": [fresh.clone()], "flag": "reject"})).unwrap()["count"], 1);
        assert!(cat.photo_exists(&storylight_ingest::location::File::parse(&fresh).unwrap()).unwrap(), "the change created its row");
    }

    #[test]
    fn a_full_path_is_a_drive_a_share_or_a_root() {
        for p in ["E:/Photos/a.cr3", r"e:\Photos\a.cr3", r"\\nas\share\a.cr3", "/home/a.cr3"] {
            assert!(is_full_path(p), "{p}");
        }
        for p in ["a.cr3", "x.cr3", "Photos/a.cr3", "E:a.cr3", "", "E:"] {
            assert!(!is_full_path(p), "{p:?}");
        }
    }

    #[test]
    fn execute_runs_the_row_and_records_one_history_entry_per_change_and_none_for_a_no_op() {
        let d = std::env::temp_dir().join(format!("sl-cmd-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        cat.photo_add(&[("c:/shoot/a.cr3".into(), 1)]).unwrap();
        let spec = find("photo.flag.set").unwrap();
        let send = |flag: Value| {
            let m = Message::backend("photo.flag.set", json!({"paths": ["c:/shoot/a.cr3"], "flag": flag}));
            execute(spec, &cat, storylight_bus::bus(), &m).unwrap()
        };
        let n = |c: &Catalog| c.history_list("library", 10).unwrap().len();
        assert_eq!(send(json!("pick"))["count"], 1);
        assert_eq!(n(&cat), 1);
        assert_eq!(send(json!("pick"))["count"], 0, "the second identical request changes nothing");
        assert_eq!(n(&cat), 1, "...and is not an undo step");
        assert_eq!(send(json!("reject"))["count"], 1);
        assert_eq!(n(&cat), 2);
    }

    /// After B6 the change and the read-back are separate pieces: a slow
    /// `reply` lands between `readback_started` and `readback_done`, not before
    /// `applied`, and the events follow each other in order. Checked by ordering
    /// (the reply stamps the moment it runs, and that moment must fall after
    /// `applied` and inside the read-back), never by how long the change took: a
    /// wall-clock bound on the change failed whenever the machine was busy (#582).
    #[test]
    fn execute_stamps_applied_before_readback_after_b6() {
        /// When the slow reply ran, on the clock the events are stamped with.
        static REPLY_AT: std::sync::Mutex<Option<f64>> = std::sync::Mutex::new(None);
        fn ok(_: &Ctx) -> Result<(), String> {
            Ok(())
        }
        fn run(_: &Ctx) -> Result<Run, String> {
            Ok(Run::Ops(Change {
                build: Box::new(|_| Ok(vec![Op::SetFlag { path: "c:/shoot/a.cr3".into(), flag: 1 }])),
                scope: "library".into(),
                actor: Actor::User,
                seq: SeqId::next(),
                cause: "update",
                label: Box::new(|_| "Pick".into()),
                reply: Box::new(|_, _| {
                    *REPLY_AT.lock().unwrap() = Some(timing::now());
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    Ok(json!({}))
                }),
            }))
        }
        let spec = CommandSpec { id: "x.y.set", label: "", bindings: &[], params: "{}", enabled: ok, run, mcp: None, effects: Effects::WINDOW_ONLY };
        let d = std::env::temp_dir().join(format!("sl-cmd-stamps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let msg = Message::backend("x.y.set", json!({}));
        let (r, events, _) = timing::scope(|| execute(&spec, &cat, storylight_bus::bus(), &msg));
        r.unwrap();
        // The catalog's writer events are stamped when they happen and handed over
        // when the command ends, so order the record by its stamps.
        let mut events = events;
        events.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap());
        let names: Vec<&str> = events.iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            ["prepared", "writer_requested", "writer_acquired", "applied", "readback_started", "readback_done"],
            "each event once, in the order they happened"
        );
        let at = |n: &str| events.iter().find(|e| e.name == n).unwrap().at;
        // A floor, not a ceiling: the sleep always takes at least this long, loaded or not.
        assert!(at("readback_done") - at("readback_started") >= 0.040, "the slow reply is the read-back");
        let reply_at = REPLY_AT.lock().unwrap().expect("the reply ran");
        assert!(at("applied") <= reply_at, "...and ran after the change was applied, not inside it");
        assert!(at("readback_started") <= reply_at && reply_at <= at("readback_done"), "...inside the read-back window");
        assert!(events.windows(2).all(|w| w[0].at <= w[1].at), "stamps never go backwards here: {events:?}");
    }
}

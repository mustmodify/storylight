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

use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_bus::{bus, timing, Message, Receiver};
use storylight_catalog::{ops::By, Actor, Catalog, CatalogTx, Fact, Op, SeqId};

use crate::mutations::{auto, backdrop, caption, cover, develop, flag, hdr, hdr_mosaic, hdr_region, history, label, look_match, mask, models, name, order, vibe, score, shortlist, stack, sync, tag};
use crate::mutations::{collection, collection_privacy, label_name, overflow, photo_collection, photo_delete, photo_export, photo_remove, timeline};

/// What a command can see when it is asked to run (or whether it can).
pub struct Ctx<'a> {
    pub cat: &'a Catalog,
    pub msg: &'a Message,
    /// The bus the command runs on; a command that needs its own lane steps
    /// (`stack.reset`) sends them through it.
    pub bus: &'a storylight_bus::Bus,
}

/// One command.
pub struct CommandSpec {
    /// Stable id and bus request topic: `photo.flag.set`.
    pub id: &'static str,
    /// Human words: "Flag as pick".
    pub label: &'static str,
    /// Where a menu would put it; empty until a menu exists.
    pub menu: &'static [&'static str],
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
}

/// What a command's `run` answers with.
pub enum Run {
    /// A change for [`execute`] to make: apply the Ops in one transaction,
    /// record what changed in the history, publish the facts, and reply.
    Ops(Change),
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

/// Make a change: apply its Ops in one transaction, record only what changed
/// (nothing, if nothing did: pressing P on a pick records no step), publish the
/// facts after the commit, and build the reply. `topic` and `msg_id` are the
/// command's id and the request's id.
pub fn apply_change(cat: &Catalog, topic: &str, msg_id: &str, change: Change) -> Result<Done, String> {
    let t0 = std::time::Instant::now();
    let Change { build, scope, actor, seq, cause, label, reply } = change;
    let facts = cat
        .transaction(|tx| {
            let op = Op::batch(build(tx)?);
            let (forward, inverse) = op.apply_recorded(tx, &By { actor, seq })?;
            if inverse.is_empty() {
                return Ok(Vec::new());
            }
            let facts = forward.facts(&inverse, tx)?;
            let label = label(&Done { facts: facts.clone(), reply: Value::Null });
            history::record(
                tx,
                &history::Entry { scope: &scope, msg_id, topic, actor, label },
                &forward,
                &inverse,
            )?;
            Ok(facts)
        })
        .map_err(|e| e.to_string())?;
    // The change is committed; reading the result back is the next piece (command
    // timing, docs/design/command-timing.md section 3.2).
    timing::log_event("applied");
    publish_facts(&facts, msg_id, actor, cause);
    let mut done = Done { facts, reply: Value::Null };
    timing::log_event("readback_started");
    let replied = reply(cat, &done);
    timing::log_event("readback_done");
    done.reply = replied?;
    // A keystroke-rate command must stay single-digit ms; the log stays quiet
    // unless it doesn't.
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 20.0 {
        crate::applog::perf(topic, ms, 20.0);
    }
    Ok(done)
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
            Fact::Moved { from, to, files } => photo_collection::publish_changed(from, to, files),
            Fact::Removed { collection, files, back } => photo_remove::publish_changed(collection, files, *back),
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

/// The MCP tool name for a command id: noun first, dots as underscores.
pub fn tool_name(id: &str) -> String {
    id.replace('.', "_")
}

/// The command a tool name stands for, if it is offered to agents.
pub fn for_tool(tool: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.mcp.is_some() && tool_name(c.id) == tool)
}

fn always(_: &Ctx) -> Result<(), String> {
    Ok(())
}

const FLAG_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"flag":{"type":["string","null"],"enum":["pick","reject",null],"description":"pick, reject, or null to clear."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","flag"]}"#;
const STACK_SET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"uuid":{"type":["string","null"],"description":"The stack; null makes a new one."},"images":{"type":["array","null"],"items":{"type":"string"},"description":"Its frames (filenames); null dissolves the stack."},"actor":{"type":"string"}},"required":["path"]}"#;
const STACK_NAME_PARAMS: &str = r#"{"type":"object","properties":{"key":{"type":"string","description":"The stack key, <collection dir>|<anchor filename>."},"name":{"type":["string","null"],"description":"Empty or null clears the name."},"actor":{"type":"string"}},"required":["key"]}"#;
const STACK_ORDER_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"order":{"type":"array","items":{"type":"object"},"description":"Top-level elements in their new order: {\"stack\": uuid} or {\"photo\": filename}."},"actor":{"type":"string"}},"required":["path","order"]}"#;
const STACK_RESET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"params":{"type":"object","description":"Stacking parameters."},"keep_kept":{"type":"boolean","description":"Re-cluster only the drafts and leave every kept stack as it is (the Similarity slider); the value is kept for the collection."},"actor":{"type":"string"}},"required":["path"]}"#;
const COVER_PARAMS: &str = r#"{"type":"object","properties":{"collection":{"type":"string"},"cover":{"type":["string","null"],"description":"The frame path to pin; empty or null unpins."},"actor":{"type":"string"}},"required":["collection"]}"#;
const DEVELOP_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"One photo's gesture: its path, with before and after."},"before":{"type":"object","description":"The edit before the gesture."},"after":{"type":"object","description":"The edit after it."},"paths":{"type":"array","items":{"type":"string"},"description":"Several photos at once, with settings: one change, one undo step in the library history."},"settings":{"type":"object","description":"With paths: the Develop settings to put on each."},"mode":{"type":"string","enum":["set","add"],"description":"With paths: set (default) or add to each photo's own value."},"actor":{"type":"string"}}}"#;
const HISTORY_PARAMS: &str = r#"{"type":"object","properties":{"scope":{"type":"string","description":"'library' (default)."},"image":{"type":"string","description":"A photo path: that photo's Develop history instead."},"actor":{"type":"string"},"expected":{"type":"integer","description":"The history entry id the sender means: refused (status stale) unless it is the one on top."},"own_only":{"type":"boolean","description":"Refused (status not_yours) unless the step on top was made by the same actor."}}}"#;

const HDR_MERGE_PARAMS: &str = r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection the bracket is in."},"bracket":{"type":"string","description":"The bracket's id (its first frame by name)."},"files":{"type":"array","items":{"type":"string"},"description":"The bracket's mergeable raws (paths)."},"base":{"type":"string","description":"The Base among them (path)."},"actor":{"type":"string"}},"required":["collection","bracket","files","base"]}"#;
const HDR_MOSAIC_PARAMS: &str = r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id (the id hdr.merge.run answered with)."}},"required":["merge"]}"#;
const HDR_REGION_PARAMS: &str = r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id (the id hdr.merge.run answered with)."},"region":{"description":"The region's id; for a choice, a bias or a reset a list of ids too (one history step for all of them).","oneOf":[{"type":"integer"},{"type":"array","items":{"type":"integer"},"minItems":1}]},"source":{"type":"integer","description":"The exposure's index (with choice or bias)."},"choice":{"type":"string","enum":["auto","include","exclude"],"description":"What to do with that exposure in the region."},"refine":{"type":"boolean","description":"Split the region into at most five parts."},"recombine":{"type":"boolean","description":"Put a refined region's parts back."},"bias":{"type":"number","description":"With source: the factor that exposure's computed weight is scaled by in the region (1 = as computed, kept between 1/8 and 8)."},"reset":{"type":"boolean","description":"Put the region's biases back to 1 (every region's when region is left out)."},"actor":{"type":"string"}},"required":["merge"]}"#;
const TASK_CANCEL_PARAMS: &str = r#"{"type":"object","properties":{"task":{"type":"integer","description":"The task's id (task/started, or the reply of the command that started it)."}},"required":["task"]}"#;

const HDR_MERGE_AGENT: Agent = Agent {
    about: "Merge an exposure bracket into one HDR DNG, written next to the raws, as a task (replies with its id at once; it takes a minute or more). Name the bracket's raw frames (two or more, as grouped in a stack); the middle exposure is the Base. Refused unless the Base is in a stack. The new DNG joins that stack, and the merge is ONE undoable step in the library history (history_undo sends the DNG to the Recycle Bin and takes it out of the stack). One merge at a time. Writes a new file into the user's collection - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection the bracket is in (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"minItems":2,"description":"The bracket's raw frames (frame_list)."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const TASK_CANCEL_AGENT: Agent = Agent {
    about: "Stop a task Claude started (a render, a merge, a download, a sync), by the id its tool replied with. Only tasks Claude started: one the user started is theirs to stop. The task ends as cancelled; what it had finished stays. Says whether there was anything running to cancel.",
    params: r#"{"type":"object","properties":{"task":{"type":"integer","description":"The task's id, from the reply of the tool that started it."}},"required":["task"],"additionalProperties":false}"#,
};

const MODELS_LIST_AGENT: Agent = Agent {
    about: "The models Storylight uses for its AI features (the AI masks, face and people detection): for each its id, what it is for, its size in bytes, whether it is installed, and whether it ships with the app (`bundled`: nothing to download), plus the free space on the drive a download would use. Read this before offering a download: the sizes are real (the subject model is 224 MB).",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};
const MODELS_DOWNLOAD_AGENT: Agent = Agent {
    about: "Download one AI model that is not installed (see models_list for the ids, sizes and what is missing). It runs as a task (progress in the Tasks panel, cancellable) and each file is kept only if its size and sha256 are exactly the expected ones. Refused when it would leave the drive under 20 GB free, for an unknown id, and for a model that ships with the app. A download is a large network transfer on the user's connection: do it only when the user asked for it, and tell them the size first.",
    params: r#"{"type":"object","properties":{"id":{"type":"string","description":"The model's id from models_list."}},"required":["id"],"additionalProperties":false}"#,
};
const SYNC_AGENT: Agent = Agent {
    about: "Synchronize the catalog with the library folder: every folder under it that holds photos becomes a collection, and each photo file a catalog row (nothing is decoded, so it takes seconds, not hours). Run it when photos were put on the drive outside Storylight. It runs as a task (progress in the Tasks panel, cancellable) and is safe to run again: existing photos, flags, edits and stacks are never touched, and nothing is deleted or moved; folders and photos that are gone from the disk are only counted (a collection is marked Not found on disk). The reply to the task's end says what was new.",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};
const MODELS_DOWNLOAD_PARAMS: &str = r#"{"type":"object","properties":{"id":{"type":"string","description":"The model's id from models_list."}},"required":["id"]}"#;

const HUE_GET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"x":{"type":"number","description":"Across, 0 to 1 of the developed frame."},"y":{"type":"number","description":"Down, 0 to 1."}},"required":["path","x","y"]}"#;

const HUE_GET_AGENT: Agent = Agent {
    about: "The hue a hue-range mask would see at a spot of a photo: pass `x` and `y`, the spot's position in PIXELS of the full-size photo (upright, uncropped, from the top-left; units_convert brings them in from fractions, percent or the pixels of an image a tool returned). Answers the hue in degrees (0 red, 60 yellow, 120 green, 210 sky blue, 300 magenta) and the saturation in percent, measured as a range mask measures (after the photo's own white balance and Exposure, as the screen encodes it, over a small patch), so setting a hue range to that hue selects that colour. Use it to set a mask's `hue` (develop_set `masks`, kind hue) from something you can see. Reads only; changes nothing. A spot that is blown out, black or grey has no hue and is refused with the reason. With `x2` and `y2` (the opposite corner, same pixels) it returns instead a hue-by-saturation histogram of the colours in that box: 12 hue bins of 30 degrees by 4 saturation bins, as a hue range mask reads them. To choose a hue range, look at the biggest bins.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo within the collection."},"x2":{"type":"number","description":"Box mode: the opposite corner across, in pixels."},"y2":{"type":"number","description":"Box mode: the opposite corner down, in pixels."},"filenames":{"type":"array","items":{"type":"string"},"description":"The same as filename: a list of ONE photo."},"x":{"type":"number","description":"Across, in PIXELS of the full-size photo (upright, uncropped, from the top-left)."},"y":{"type":"number","description":"Down, in the same pixels."}},"required":["collection_id","filename","x","y"],"additionalProperties":false}"#,
};

const MASK_ADD_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"group":{"type":"string","enum":["sky","plants","person","water","building","ground","subject","lips","teeth","eyes","irises","face_skin"],"description":"What to select. lips, teeth, eyes, irises and face_skin are cut from the face mesh (no model run to wait for beyond a second or two): one mask per face."},"face":{"type":"integer","minimum":1,"description":"Face parts only: which face, 1 being the largest; default every face (one mask each)."},"name":{"type":"string","description":"What to call the mask (default: the group)."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["path","group"]}"#;

const BACKDROP_SMOOTH_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos."},"strength":{"type":"number","minimum":0,"maximum":100,"description":"Smooth's slider on the mask, 0 to 100 (default 60)."},"keep_shadows":{"type":"boolean","description":"Cast shadows are always left alone; only true (the default) is accepted."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths"]}"#;

const BACKDROP_SMOOTH_AGENT: Agent = Agent {
    about: "Smooth the backdrop of one or several photos (a studio's paper, wall or floor behind a subject): adds a mask named \"Smooth backdrop\" to each photo and puts Smooth on it, so the broad creases and ridges of the backdrop are flattened while its grain, colour, the fall of the light and its cast shadows stay. The mask is the wall and floor the region model sees, less the subject and a margin around it (the creases right under and beside the subject are left alone). Needs the subject model (models_list). Run as a task (a few seconds a photo; the reply is the task's id, it shows in the Tasks panel and says the share of each frame it smoothed and what the mask is made of by class (wall 61%, floor 30%, bed 9%: a room shot shows a lot of bed and table) when it ends); all the photos are changed as ONE undoable step in the library history (history_undo, no scope). The mask stays an ordinary, editable mask: change its Smooth, Amount or Invert (develop_set `masks`, or the Masks card), or delete it. A second run replaces the mask the first made. A photo with no wall or floor in it is left alone and named in the task's last line.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos."},"strength":{"type":"number","minimum":0,"maximum":100,"description":"Smooth's slider on the mask, 0 to 100 (default 60)."},"keep_shadows":{"type":"boolean","description":"Cast shadows are always left alone; only true (the default) is accepted."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const MASK_SKY_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"mask":{"type":"string","description":"The id of the Sky mask in the photo's edit."},"mode":{"type":"string","enum":["clear","whole"],"description":"clear: the sky with the clouds weaker; whole: everything above the land, clouds and haze at full strength."},"precise":{"type":"boolean","description":"true: closed-form matting edges (slow the first time, a stored swap after); false: the ordinary ones."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["path","mask"]}"#;

const MASK_ADD_AGENT: Agent = Agent {
    about: "Add a mask to a photo's edit that selects what a model sees in it: its sky, plants, person, water, building or ground, or its subject (the main thing in the picture; the slower model, several seconds). Or a part of each face, from the face mesh: lips (the lipstick, not the skin round it), teeth, eyes, irises or face_skin (the face less eyes, brows and lips), as editable polygon components, one mask per face (or the one `face` you give, 1 = the largest). The model runs once, as a task (a few seconds; the reply is the task's id and it shows in the Tasks panel), and the result is stored with the photo's edit, so the mask never changes afterwards and re-rendering never runs the model. The mask appears in the photo's masks when the task is done. The mask is an ordinary one with an 'AI selection' range: set its local sliders (exposure, highlights, temp ...) with develop_set `masks`, read it with develop_get, flip it with invert, ease it with amount. It is added as ONE undoable step in the library history (history_undo, no scope) when the task finishes. A photo has at most 16 masks. Needs the segmentation model files; the reply says so if they are missing. Changes the user's edit - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo."},"group":{"type":"string","enum":["sky","plants","person","water","building","ground","subject","lips","teeth","eyes","irises","face_skin"],"description":"What to select. lips, teeth, eyes, irises and face_skin are cut from the face mesh (no model run to wait for beyond a second or two): one mask per face."},"face":{"type":"integer","minimum":1,"description":"Face parts only: which face, 1 being the largest; default every face (one mask each)."},"name":{"type":"string","description":"What to call the mask (default: the group)."}},"required":["collection_id","filename","group"],"additionalProperties":false}"#,
};

const VIBE_SAVE_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"What to call the vibe (an existing name is replaced)."},"from":{"type":"string","description":"A photo whose Develop settings to save."},"settings":{"type":"object","description":"Or the values themselves (what the sliders show)."},"look_from":{"type":"string","description":"With settings: the photo whose look (measured on its developed picture) the vibe matches when it carries Light or Colour. Default none: the values are copied."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","detail","effects","geometry"]},"description":"Which groups to keep. Default light, colour, detail, effects."},"actor":{"type":"string"}},"required":["name"]}"#;
const VIBE_APPLY_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"The vibe."},"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths: one change, one undo step in the library history."},"strength":{"type":"number","description":"0 to 100, default 100: how much of a matched look to apply."},"dry_run":{"type":"boolean","description":"Solve and report, write nothing."},"pooled":{"type":"boolean","description":"A matched look: give every photo the same values (the median of their solves)."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["name","paths"]}"#;
const VIBE_NAME_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"The vibe."}},"required":["name"]}"#;

const VIBE_SAVE_AGENT: Agent = Agent {
    about: "Save a photo's Develop settings as a named vibe, by group: light (Exposure ... the curve), colour (white balance, vibrance, saturation, profile), detail (sharpening, noise reduction), effects (Texture, Clarity, Dehaze, Encrisp, vignette) and geometry (crop, straighten, turns, flips; only when named). `filename` is the photo whose values are kept as they are now; `groups` defaults to the first four. An existing name is replaced. The user's vibes are listed in Develop and by develop_vibe_list; apply one with develop_vibe_run. A vibe that carries Light or Colour also stores the photo's look (colour cast, brightness spread, colour strength), so applying it brings each photo to that look instead of copying slider positions. This saves a look, it changes no photo.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo whose settings to save."},"name":{"type":"string","description":"What to call the vibe."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","detail","effects","geometry"]},"description":"Which groups to keep (default light, colour, detail, effects)."}},"required":["collection_id","filename","name"],"additionalProperties":false}"#,
};
const VIBE_APPLY_AGENT: Agent = Agent {
    about: "Apply a saved vibe (see develop_vibe_list) to photos of one collection: the vibe's values replace each photo's own for the groups it was saved with, as ONE undoable step in the library history (history_undo, no scope), exactly as the user's Apply in Develop does. A vibe that carries a look decides per photo from its neutral colour cast: a photo in the source's light has its Light and Colour sliders solved to what the source's edit changed (about a second a photo), a photo in other light gets the saved values; a photo whose result would come out flat (a good deal narrower in tone than the source) is left unchanged and named (`how`: skipped); the answer says which (`how`: matched or copied), with the values, the residual of a matched one and a line like \"matched 18, copied the values on 6 (different light)\"; `dry_run` answers without writing and `strength` (0-100) blends. A photo that is missing refuses the whole call. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos to apply it to."},"name":{"type":"string","description":"The vibe's name from develop_vibe_list."},"strength":{"type":"number","description":"0 to 100, default 100: how much of a matched look to apply."},"dry_run":{"type":"boolean","description":"Solve and report the values per photo, write nothing."},"pooled":{"type":"boolean","description":"Give every photo the same values (the median of the individual solves), for a burst or stack that must not flicker."}},"required":["collection_id","filenames","name"],"additionalProperties":false}"#,
};
const LOOK_MATCH_PARAMS: &str = r#"{"type":"object","properties":{"from":{"type":"string","description":"The photo whose look to match (its developed picture, as its stored edit shows it)."},"paths":{"type":"array","items":{"type":"string"},"description":"The photos to change: one change, one undo step in the library history."},"strength":{"type":"number","description":"0 to 100, default 100: how much of the solved look to apply."},"dry_run":{"type":"boolean","description":"Solve and report, write nothing."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["from","paths"]}"#;
const LOOK_MATCH_AGENT: Agent = Agent {
    about: "Make photos look like another photo: measure the developed picture of `from_filename` (colour cast, colour strength, and the tones from shadow to highlight) and set each of `filenames`' Light and Colour sliders (Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temp, Tint, Vibrance, Saturation) to the values that bring it closest to that picture. The target is the other photo as it looks, not the numbers on its sliders, so the photos may have been shot in different light; nothing else on a photo changes. ONE undoable step in the library history (history_undo, no scope); more than three photos run as a task. The answer gives per photo the values put, the residual (mean colour difference from the look; under 5 is a match, `matched`) and a line like \"matched 5 to _T1A2661; 1 couldn't fully match\". `dry_run` (at most three photos) answers without writing; `strength` (0-100) blends from neutral. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"from_filename":{"type":"string","description":"The photo to look like (in the same collection)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos to change."},"strength":{"type":"number","description":"0 to 100, default 100: how much of the solved look to apply."},"dry_run":{"type":"boolean","description":"Solve and report the values per photo, write nothing."}},"required":["collection_id","from_filename","filenames"],"additionalProperties":false}"#,
};
const AUTO_AGENT: Agent = Agent {
    about: "Auto: set photos' Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance and Saturation to what Lightroom's Auto would give them (a fixed recipe, plus an Exposure that follows how bright the photo is after its lens correction and white balance). White balance is never touched (set it with develop_wb_eyedropper_run or develop_set). Each photo also keeps what Auto proposed (develop_get shows `auto`, and `auto_edited` once a slider has been moved by hand), so the user can change the strength later. Values replace the photo's own for those eight sliders, as ONE undoable step in the library history (history_undo, no scope); more than three photos run as a task. `pooled` gives every photo the values of the middle photo, for a stack or burst that must not flicker. `dry_run` (at most three photos) reports the values per photo and writes nothing. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos to run Auto on."},"pooled":{"type":"boolean","description":"Give every photo the same values (the middle photo's), for a stack or burst."},"dry_run":{"type":"boolean","description":"Report the values per photo, write nothing."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};
const VIBE_REMOVE_AGENT: Agent = Agent {
    about: "Delete a saved Develop vibe by name (see develop_vibe_list). Only the saved look goes: no photo and no edit is touched, and photos it was applied to keep what it put on them.",
    params: r#"{"type":"object","properties":{"name":{"type":"string","description":"The vibe's name from develop_vibe_list."}},"required":["name"],"additionalProperties":false}"#,
};
const VIBE_LIST_AGENT: Agent = Agent {
    about: "The user's saved Develop vibes: each one's name, the groups it carries and its settings.",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};

const FLAG_AGENT: Agent = Agent {
    about: "Set, or clear, the pick/reject flag on frames of one collection - the P/X/U cull, from an assistant. Pass `flag`: 'pick', 'reject', or null (also 'clear') to remove the flag. Sends the same request the culling UI does: the catalog flag is written (queued for the XMP sidecar), a running app repaints, and the change is recorded in the library history so history_undo (or Ctrl+Z) reverses it. Frames already at that flag are left alone. This changes your library - use it only when you mean to.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","description":"Frame filenames within the collection.","items":{"type":"string"}},"flag":{"type":["string","null"],"description":"'pick', 'reject', or null (also 'clear'/'unflagged') to remove the flag."},"sequence_id":{"type":"string","description":"Optional, and only echoed: it does not chain writes or group undo; every call is its own undo step."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const STACK_AGENT: Agent = Agent {
    about: "Make, change or dissolve a stack. Without stack_id: make a new stack from `filenames` of one collection (collection_id), optionally named. With stack_id: change that stack - `filenames` replaces the whole membership, or add_filenames / remove_filenames adjust it, merge_stacks folds other stacks of the same collection into it (they disappear), `name` renames it (an empty name clears it). With stack_id and dissolve: true: dissolve the stack, its frames become unstacked (no photo is deleted, moved or changed). A frame is in one stack at most, so frames leave the stack they were in. Membership changes in one call are ONE undoable step in the library history (a name change is a second step), tagged as from the assistant ('Claude: ...'); undo with history_undo or Ctrl+Z. An empty result is refused - dissolve instead. Changes the user's library - use it when they asked you to organise their stacks.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"To make a new stack: the collection's id from collection_list (a uuid)."},"stack_id":{"type":"string","description":"To change or dissolve a stack: its id from sheet_list (a uuid)."},"filenames":{"type":"array","description":"The frames of a new stack; with stack_id, the whole new membership.","items":{"type":"string"}},"add_filenames":{"type":"array","description":"Frames to add.","items":{"type":"string"}},"remove_filenames":{"type":"array","description":"Frames to take out (they become unstacked).","items":{"type":"string"}},"merge_stacks":{"type":"array","description":"Other stack ids (same collection) whose frames join this one; those stacks cease to exist.","items":{"type":"string"}},"name":{"type":"string","description":"The stack's name; with stack_id an empty string clears it."},"dissolve":{"type":"boolean","description":"With stack_id: dissolve the stack."}},"additionalProperties":false}"#,
};

const UNDO_AGENT: Agent = Agent {
    about: "Undo the newest applied change in the library history. By default it undoes only YOUR OWN newest step: if the user's step is on top (they pressed a key while you were thinking) nothing is changed and the reply says whose step is on top and what it was. To undo a step on purpose, pass `step`, the id of the history_list entry, which must be the newest. Refuses (and drops that step) if anything it touches was changed since by something outside the history, rather than overwrite the newer change. This changes the library. Pass collection_id + filename to undo one photo's newest Develop edit instead.",
    params: r#"{"type":"object","properties":{"scope":{"type":"string","description":"Which history: 'library' (default)."},"step":{"type":"integer","description":"The id of the history_list entry you mean, which must be the newest. If another step is on top now (the user made one while you were thinking) nothing is changed and the reply says whose step is on top."},"collection_id":{"type":"string","description":"With filename: address that one photo's Develop history (its slider edits) instead of the library's."},"filename":{"type":"string","description":"With collection_id: the photo whose Develop history to use."}},"additionalProperties":false}"#,
};

const REDO_AGENT: Agent = Agent {
    about: "Re-apply the most recently undone change in the library history, as Ctrl+Shift+Z does. By default it redoes only YOUR OWN step; pass `step` (the history_list id) to redo a step on purpose, which must be the next one to redo. Only possible until a new change is made. This changes the library. Pass collection_id + filename to redo on one photo's Develop history instead.",
    params: r#"{"type":"object","properties":{"scope":{"type":"string","description":"Which history: 'library' (default)."},"step":{"type":"integer","description":"The id of the history_list entry you mean, which must be the next to redo. If another step is next, nothing is changed and the reply says whose it is."},"collection_id":{"type":"string","description":"With filename: address that one photo's Develop history (its slider edits) instead of the library's."},"filename":{"type":"string","description":"With collection_id: the photo whose Develop history to use."}},"additionalProperties":false}"#,
};

const NAME_AGENT: Agent = Agent {
    about: "Name a stack, or clear its name with an empty string. One undoable step in the library history, tagged as from the assistant. Changes the user's library - use it when they asked you to name their stacks.",
    params: r#"{"type":"object","properties":{"stack_id":{"type":"string","description":"The stack's id from sheet_list (a uuid)."},"name":{"type":"string","description":"The name; an empty string clears it."}},"required":["stack_id","name"],"additionalProperties":false}"#,
};

const ORDER_AGENT: Agent = Agent {
    about: "Set the order of a collection's grid: list stacks and loose frames in the order they should appear, first to last. Anything you leave out keeps its place after the ones you list. A stack is {stack_id}, a loose frame is {filename}. One undoable step in the library history. Changes the user's library - use it when they asked you to arrange their stacks.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"order":{"type":"array","description":"Items first to last.","items":{"type":"object","properties":{"stack_id":{"type":"string"},"filename":{"type":"string"}},"additionalProperties":false}}},"required":["collection_id","order"],"additionalProperties":false}"#,
};

const COVER_AGENT: Agent = Agent {
    about: "Pin the frame a collection's tile shows on Home and the Library, or unpin it with filename: null (the tile goes back to its automatic pick). One undoable step in the library history. Changes the user's library.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":["string","null"],"description":"The frame to show, or null to unpin."}},"required":["collection_id","filename"],"additionalProperties":false}"#,
};

const RESET_AGENT: Agent = Agent {
    about: "Reset a collection to fresh draft stacks: every stack the user kept is forgotten and the frames are re-grouped from scratch (no photo is changed or deleted). One undoable step - history_undo brings every kept stack back as itself - but it throws away the user's curation of that collection, so use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."}},"required":["collection_id"],"additionalProperties":false}"#,
};

const DEVELOP_AGENT: Agent = Agent {
<<<<<<< HEAD
    about: "Set Develop settings on one photo or several, e.g. {\"exposure\": 0.5, \"contrast\": 10}: the settings you give are merged into each photo's current edit and everything else stays. Unknown settings are refused by name, and a refused call changes nothing. To COPY AND PASTE settings pass `copy_from` (a photo) instead of `settings`, with `filenames` (the photos to paste onto) and optionally `groups` (light, colour, hsl, grading, detail, effects, geometry, masks; all but geometry and masks by default; hsl is the colour mixer's 24 sliders and grading the colour grading's 14): the photo's values of those groups replace each target's own, as ONE undoable step. MASKS (local adjustments, #147) are the `masks` setting: a list of at most 16 (a mask may have at most 16 components; an edit over either limit is REFUSED by name, nothing is stored or dropped; to combine a mask's components into one stored raster, pass flatten: that mask's id), each {id (short unique text: what another mask's reference names), name, invert, amount (0-100, default 100), enabled (true unless you say false: a mask with enabled false applies none of its local sliders but is still selected, so a mask that reads it and the red overlay still see it; the user's eye on the Masks list), components: [{op: add|subtract|intersect, invert, kind: \"luminance\" with lo, lo_feather, hi, hi_feather (percent of the brightness range, as the screen shows it after the global Exposure), or kind: \"hue\" with hue (degrees: 0 red, 60 yellow, 120 green, 210 sky blue, 300 magenta), width and feather (degrees either side of it: full, then easing off), min_sat (percent: colours less saturated than this are left out), or kind: \"linear\" with x0, y0, x1, y1 (PIXELS of the full-size photo, upright and uncropped, from the top-left: full at the start, nothing at the end), or kind: \"radial\" with cx, cy (centre) and rx, ry (radii), all in PIXELS of the full-size photo (upright, uncropped, from the top-left; a circle is rx = ry; develop_get returns the same pixels; units_convert brings in fractions, percent or the pixels of a returned image), and radial_feather (percent), or kind: \"polygon\" with points (a list of [x, y] in PIXELS of the full-size photo, 3 to 256, closed from the last to the first; all a photo's polygons together at most 2048 points) and polygon_feather (a fraction, 0 to 1, of the photo's shorter side: the edge eases in over that width, full beyond it), or a radial's angle (degrees, clockwise, about its centre; 0 is rx across and ry down), or kind: \"raster\" with raster (the id of a stored AI selection; make one with develop_mask_add, do not invent ids), or kind: \"mask\" with mask (the id of ANOTHER mask in the same list: the range is that mask's selection as the user sees it, after its own invert and amount, then this range's invert and op; its local sliders are not carried; a missing mask, the mask itself or a cycle is refused by name, and so is removing a mask another still uses)}], local: {exposure (EV), contrast, highlights, shadows, whites, blacks, temp, tint, saturation, vibrance, texture, clarity (-100..100)}}; the local sliders are added to the global ones, weighted by how much each pixel is selected. `masks` replaces the photo's whole list, so read it with develop_get first to change one; it is its own copy-and-paste group (`masks`, off unless named). CROP: `crop_box` [x1, y1, x2, y2] sets the crop in PIXELS of the full-size photo (upright, uncropped, from the top-left), the same unit as masks; it becomes the crop_left, crop_top, crop_right and crop_bottom insets, which develop_get shows. Pass `filename` for one photo (one undoable step in that photo's own Develop history: history_undo with collection_id + filename), or `filenames` for several (the same settings on each, ONE undoable step in the library history: history_undo with no scope; a photo that is missing refuses the whole call). `mode`: \"set\" (default) puts the values on each photo; \"add\" adds each number to the photo's own value, kept inside the slider's range, for 'brighten each by 0.3 EV' (sliders only; read the current values with develop_get). The photo's file is not touched; the edit is the catalog's, and goes to the Lightroom sidecar like any other. If a photo is open in Develop it repaints by itself. Changes the user's edit - use it only when they asked. A mask's `group`, `precise`, `sky_mode` and `rasters` fields are READ-ONLY for you: develop_mask_add makes them (the model's selection and the Precise edges and sky choices the user makes in the Masks panel), so keep each as develop_get shows it when you send the list back, and never invent or change them. LENS CORRECTION (#604): the setting `lens_correction` (true or false) is the photo's own choice of whether its lens profile corrects distortion, dark corners and colour fringes (develop_get shows the effective value and the profile); null makes it follow the user's default again. It is in the geometry group.",
=======
    about: "Set Develop settings on one photo or several, e.g. {\"exposure\": 0.5, \"contrast\": 10}: the settings you give are merged into each photo's current edit and everything else stays. Unknown settings are refused by name, and a refused call changes nothing. To COPY AND PASTE settings pass `copy_from` (a photo) instead of `settings`, with `filenames` (the photos to paste onto) and optionally `groups` (light, colour, hsl, grading, detail, effects, geometry, masks; all but geometry and masks by default; hsl is the colour mixer's 24 sliders and grading the colour grading's 14): the photo's values of those groups replace each target's own, as ONE undoable step. MASKS (local adjustments, #147) are the `masks` setting: a list of at most 16 (a mask may have at most 16 components; an edit over either limit is REFUSED by name, nothing is stored or dropped; to combine a mask's components into one stored raster, pass flatten: that mask's id), each {id (short unique text: what another mask's reference names), name, invert, amount (0-100, default 100), enabled (true unless you say false: a mask with enabled false applies none of its local sliders but is still selected, so a mask that reads it and the red overlay still see it; the user's eye on the Masks list), components: [{op: add|subtract|intersect, invert, kind: \"luminance\" with lo, lo_feather, hi, hi_feather (percent of the brightness range, as the screen shows it after the global Exposure), or kind: \"hue\" with hue (degrees: 0 red, 60 yellow, 120 green, 210 sky blue, 300 magenta), width and feather (degrees either side of it: full, then easing off), min_sat (percent: colours less saturated than this are left out), or kind: \"linear\" with x0, y0, x1, y1 (PIXELS of the full-size photo, upright and uncropped, from the top-left: full at the start, nothing at the end), or kind: \"radial\" with cx, cy (centre) and rx, ry (radii), all in PIXELS of the full-size photo (upright, uncropped, from the top-left; a circle is rx = ry; develop_get returns the same pixels; units_convert brings in fractions, percent or the pixels of a returned image), and radial_feather (percent), or kind: \"raster\" with raster (the id of a stored AI selection; make one with develop_mask_add, do not invent ids), or kind: \"mask\" with mask (the id of ANOTHER mask in the same list: the range is that mask's selection as the user sees it, after its own invert and amount, then this range's invert and op; its local sliders are not carried; a missing mask, the mask itself or a cycle is refused by name, and so is removing a mask another still uses)}], local: {exposure (EV), contrast, highlights, shadows, whites, blacks, temp, tint, saturation, vibrance, texture, clarity (-100..100)}}; the local sliders are added to the global ones, weighted by how much each pixel is selected. `masks` replaces the photo's whole list, so read it with develop_get first to change one; it is its own copy-and-paste group (`masks`, off unless named). CROP: `crop_box` [x1, y1, x2, y2] sets the crop in PIXELS of the full-size photo (upright, uncropped, from the top-left), the same unit as masks; it becomes the crop_left, crop_top, crop_right and crop_bottom insets, which develop_get shows. Pixel i covers [i, i+1) and its centre is i+0.5, everywhere; the crop is rounded to whole pixels (half up), or with crop_exact: true refused unless its edges are whole pixels. Pass `filename` for one photo (one undoable step in that photo's own Develop history: history_undo with collection_id + filename), or `filenames` for several (the same settings on each, ONE undoable step in the library history: history_undo with no scope; a photo that is missing refuses the whole call). `mode`: \"set\" (default) puts the values on each photo; \"add\" adds each number to the photo's own value, kept inside the slider's range, for 'brighten each by 0.3 EV' (sliders only; read the current values with develop_get). The photo's file is not touched; the edit is the catalog's, and goes to the Lightroom sidecar like any other. If a photo is open in Develop it repaints by itself. Changes the user's edit - use it only when they asked. A mask's `group`, `precise`, `sky_mode` and `rasters` fields are READ-ONLY for you: develop_mask_add makes them (the model's selection and the Precise edges and sky choices the user makes in the Masks panel), so keep each as develop_get shows it when you send the list back, and never invent or change them. LENS CORRECTION (#604): the setting `lens_correction` (true or false) is the photo's own choice of whether its lens profile corrects distortion, dark corners and colour fringes (develop_get shows the effective value and the profile); null makes it follow the user's default again. It is in the geometry group.",
>>>>>>> wt/analysis935
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"One photo within the collection (or use filenames)."},"filenames":{"type":"array","items":{"type":"string"},"description":"Several photos within the collection: the same settings on each, as one undoable step (or use filename)."},"settings":{"type":"object","description":"Develop settings by name (the list is filled in when tools are listed)."},"flatten":{"type":"string","description":"The id of one of the photo's masks to FLATTEN: its components are baked into ONE stored raster component (its selection at the picture's shape, 1024 px on the long side), as one undoable step, so a mask over the limit of 16 components fits. Use it with filename, instead of settings. A mask that reads the photo's colours (a brightness or colour range) cannot be flattened."},"copy_from":{"type":"string","description":"COPY AND PASTE: a photo whose settings go onto `filenames` (instead of settings). Which settings: `groups`."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","hsl","grading","detail","effects","geometry","masks"]},"description":"With copy_from: the setting groups to carry. Default light, colour, hsl, grading, detail, effects; geometry (the crop, straighten, turns, flips) and masks only when named."},"mode":{"type":"string","enum":["set","add"],"description":"\"set\" (default): put these values on each photo. \"add\": add these numbers to each photo's own values, clamped to each slider's range."}},"required":["collection_id"],"additionalProperties":false}"#,
};

const WB_EYEDROPPER_AGENT: Agent = Agent {
    about: "White balance eyedropper: set a photo's Temp and Tint from a spot that should be neutral (a white dress, a grey card, a wall). Pass `x` and `y`, the spot's position in PIXELS of the full-size photo (upright, uncropped, from the top-left; crop_get reports its box in them, and units_convert brings in other units). The spot is a small patch, read before any white balance; clipped and black pixels are ignored. The reply gives the Temp and Tint it set and the ones the photo had. Refused, with the reason, if the spot is too dark, clipped, or a strong colour rather than a grey or white (pick another spot). ONE undoable step in that photo's own Develop history (history_undo with collection_id + filename). Changes the user's edit - use it only when they asked. Other settings are untouched; if the photo is open in Develop, reopen it to see the change.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo within the collection."},"filenames":{"type":"array","items":{"type":"string"},"description":"The same as filename: a list of ONE photo."},"x":{"type":"number","description":"Across, in PIXELS of the full-size photo (upright, uncropped, from the top-left)."},"y":{"type":"number","description":"Down, in the same pixels."}},"required":["collection_id","filename","x","y"],"additionalProperties":false}"#,
};

const CAPTION_AGENT: Agent = Agent {
    about: "Set, or clear, the caption of photos: a line of text about the photo (for example misty morning, Em at the cauldron), kept in the catalog, found by photo_search, and written to the photo's Lightroom sidecar as its description. Pass `caption` (the text; null or an empty string clears it) and `filenames` (the photos of one collection). One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked for captions.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos within the collection."},"caption":{"type":["string","null"],"description":"The caption; null or an empty string clears it."}},"required":["collection_id","filenames","caption"],"additionalProperties":false}"#,
};

const COLLECTION_ADD_AGENT: Agent = Agent {
    about: "Add a folder of photos to the library as a collection (or bring a removed collection back). The folder must exist; `name` defaults to the folder's own name. One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The folder's path."},"name":{"type":"string","description":"The collection's name; the folder's name when left out."}},"required":["path"],"additionalProperties":false}"#,
};

const PHOTO_COLLECTION_AGENT: Agent = Agent {
    about: "Move photos from one collection to another: the files (and the sidecars they own) move on disk, and their flags, scores and edits go with them. One undoable step in the library history (history_undo, no scope) that moves the files back. Never overwrites: a name taken in the destination refuses the whole move. Across drives each file is copied and verified first and the original goes to the Recycle Bin; a drive with no bin keeps both copies and the reply names them. Moves the user's originals - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"from_collection_id":{"type":"string","description":"The collection the photos are in (a uuid from collection_list)."},"to_collection_id":{"type":"string","description":"The collection to move them to (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos' filenames (frame_list)."}},"required":["from_collection_id","to_collection_id","filenames"],"additionalProperties":false}"#,
};

const PHOTO_EXPORT_AGENT: Agent = Agent {
    about: "Export photos as full-size JPEGs, each developed with its own edit, as a task (replies with its id at once; the files appear as it works). Writes new files only: a name already taken gets the next free one, so nothing is overwritten, and a folder inside the photo library is refused. One undoable step in the library history (history_undo sends the files to the Recycle Bin, if they are still as written). Writes files on the user's disk - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection the photos are in (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos' filenames (frame_list)."},"out_dir":{"type":"string","description":"Absolute folder to write into (made if missing), outside the photo library. Default: the user's Export folder setting."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const COLLECTION_RENAME_AGENT: Agent = Agent {
    about: "Rename a collection (its display name; the folder keeps its name). One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"name":{"type":"string","description":"The new name."}},"required":["collection_id","name"],"additionalProperties":false}"#,
};

const COLLECTION_REMOVE_AGENT: Agent = Agent {
    about: "Remove a collection from the library: the catalog forgets it (it leaves every list and search). Its photos, flags, edits and stacks stay stored, and NO file or folder is touched or deleted; adding the folder again, or history_undo, brings it back whole. One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."}},"required":["collection_id"],"additionalProperties":false}"#,
};

const SCORE_AGENT: Agent = Agent {
    about: "Score photos by hand: a decimal from 0 to 4.3 (the best-of-stack scale is 0 to 4), or null to clear it back to the measured score. A hand score replaces both of a photo's measured scores (the quality badge and the best-of-stack rank), so it orders the stack and can win the trophy; re-measuring never overwrites it, and it stays in the catalog (not the Lightroom sidecar). frame_list and stack_rank_get show it as `1.24 (yours)`. Pass `filenames` (the photos of one collection). `dry_run` reports what would change and writes nothing. One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked to score photos.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos within the collection."},"score":{"type":["number","null"],"minimum":0,"maximum":4.3,"description":"The score, 0 to 4.3; null clears it."},"dry_run":{"type":"boolean","description":"Report what would change, write nothing."}},"required":["collection_id","filenames","score"],"additionalProperties":false}"#,
};

const SHORTLIST_AGENT: Agent = Agent {
    about: "Put photos on a collection's shortlist (the photos to publish, picked from what remains after the cull), or take them off with on: false. The shortlist is its own thing: independent of stacks and flags, kept in the catalog (not the Lightroom sidecar), and shown by the app as a bookmark on the photo and in its Shortlist view; frame_list shows a `shortlist` column once a collection has any. Pass `filenames` (the photos of one collection) and `on`. One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked to shortlist photos.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos within the collection."},"on":{"type":"boolean","description":"true puts them on the shortlist, false takes them off."}},"required":["collection_id","filenames","on"],"additionalProperties":false}"#,
};

const TAG_AGENT: Agent = Agent {
    about: "Correct the tags of photos by hand: `add` gives photos a tag the analysis did not (bird, spoon: a word the detectors do not know is fine), `remove` takes away one it gave (a wrong dark-corners or person), `clear` puts a tag back to what the analysis says. Tags are lower case with hyphens (Sports Ball is sports-ball). Corrections live in the catalog (not the Lightroom sidecar), survive re-measuring, and show in photo_search, frame_list (a hand-added tag reads `bird (yours)`, a removed one `removed: bear`) and the Analysis Tags card. Pass `filenames` (the photos of one collection). `dry_run` reports what would change and writes nothing. One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked to correct tags.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos within the collection."},"add":{"type":"array","items":{"type":"string"},"description":"Tags to give the photos."},"remove":{"type":"array","items":{"type":"string"},"description":"Tags to take away."},"clear":{"type":"array","items":{"type":"string"},"description":"Tags to put back to the analysis's own word."},"dry_run":{"type":"boolean","description":"Report what would change, write nothing."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const LABEL_AGENT: Agent = Agent {
    about: "Set, or clear, the color label of photos: one of red, yellow, green, blue or purple, the labels Lightroom has (keys 6 to 9 on red to blue), kept in the catalog and written to the photo's Lightroom sidecar as its label. Pass `label` (a color word; null clears it) and `filenames` (the photos of one collection). One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked for labels.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos within the collection."},"label":{"type":["string","null"],"enum":["red","yellow","green","blue","purple",null],"description":"The color label; null clears it."}},"required":["collection_id","filenames","label"],"additionalProperties":false}"#,
};

/// Every command. One row per thing the app can be told to do.
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "photo.flag.set",
        label: "Set flag",
        menu: &[],
        bindings: &[
            Binding { action: "pick", label: "Pick", keys: &["p"], params: r#"{"flag":"pick"}"# },
            Binding { action: "reject", label: "Reject", keys: &["x"], params: r#"{"flag":"reject"}"# },
            Binding { action: "unflag", label: "Unflag", keys: &["u"], params: r#"{"flag":null}"# },
        ],
        params: FLAG_PARAMS,
        enabled: always,
        run: |c| flag::run(c.msg),
        mcp: Some(FLAG_AGENT),
    },
    CommandSpec {
        id: "photo.label.set",
        label: "Set color label",
        menu: &[],
        bindings: &[
            Binding { action: "red", label: "Red label", keys: &["6"], params: r#"{"label":"red"}"# },
            Binding { action: "yellow", label: "Yellow label", keys: &["7"], params: r#"{"label":"yellow"}"# },
            Binding { action: "green", label: "Green label", keys: &["8"], params: r#"{"label":"green"}"# },
            Binding { action: "blue", label: "Blue label", keys: &["9"], params: r#"{"label":"blue"}"# },
            Binding { action: "purple", label: "Purple label", keys: &[], params: r#"{"label":"purple"}"# },
            Binding { action: "unlabel", label: "Clear color label", keys: &[], params: r#"{"label":null}"# },
        ],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"label":{"type":["string","null"],"enum":["red","yellow","green","blue","purple",null],"description":"The color label; null clears it."},"actor":{"type":"string"}},"required":["paths","label"]}"#,
        enabled: always,
        run: |c| label::run(c.msg),
        mcp: Some(LABEL_AGENT),
    },
    CommandSpec {
        id: "label.name.set",
        label: "Name a color label",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"color":{"type":"string","enum":["red","yellow","green","blue","purple"],"description":"The label's colour: its slot, which keeps Lightroom's colour word."},"name":{"type":"string","description":"The label's new name, up to 40 characters, different from the other four (whatever the case)."},"actor":{"type":"string"}},"required":["color","name"]}"#,
        enabled: always,
        run: |c| label_name::run(c.msg),
        mcp: None,
    },
    CommandSpec {
        id: "photo.caption.set",
        label: "Set caption",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"caption":{"type":["string","null"],"description":"The caption; null or empty clears it."},"actor":{"type":"string"}},"required":["paths","caption"]}"#,
        enabled: always,
        run: |c| caption::run(c.msg),
        mcp: Some(CAPTION_AGENT),
    },
    CommandSpec {
        id: "collection.add",
        label: "Add collection",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The folder's path."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection::add(c),
        mcp: Some(COLLECTION_ADD_AGENT),
    },
    CommandSpec {
        id: "collection.name.set",
        label: "Rename collection",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["path","name"]}"#,
        enabled: always,
        run: |c| collection::rename(c),
        mcp: Some(COLLECTION_RENAME_AGENT),
    },
    CommandSpec {
        id: "collection.remove",
        label: "Remove collection",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection::remove(c),
        mcp: Some(COLLECTION_REMOVE_AGENT),
    },
    CommandSpec {
        id: "photo.collection.set",
        label: "Move photos to a collection",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"from":{"type":"string","description":"The collection folder the photos are in."},"to":{"type":"string","description":"The collection folder to move them to (a folder that is not a collection yet is registered, as `name`). Leave it out, with a `name`, to move them into a NEW collection in the folder the import template chooses."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["from","files"]}"#,
        enabled: always,
        run: |c| photo_collection::run(c),
        mcp: Some(PHOTO_COLLECTION_AGENT),
    },
    CommandSpec {
        id: "photo.export.run",
        label: "Export photos",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Full photo paths."},"out_dir":{"type":"string","description":"Absolute folder; default the Export folder setting."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: |c| photo_export::run(c),
        mcp: Some(PHOTO_EXPORT_AGENT),
    },
    CommandSpec {
        id: "photo.remove.run",
        label: "Remove from Storylight",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the photos."},"actor":{"type":"string"}},"required":["collection","files"]}"#,
        enabled: always,
        run: |c| photo_remove::run(c),
        mcp: None,
    },
    CommandSpec {
        id: "photo.removed.list",
        label: "Photos removed from Storylight",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: |c| photo_remove::list(c),
        mcp: None,
    },
    CommandSpec {
        id: "photo.restore.run",
        label: "Bring back removed photos",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the removed photos."},"actor":{"type":"string"}},"required":["collection","files"]}"#,
        enabled: always,
        run: |c| photo_remove::bring_back(c),
        mcp: None,
    },
    CommandSpec {
        id: "photo.delete.run",
        label: "Delete from disk",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the photos."},"expect":{"type":"array","items":{"type":"object"},"description":"Each file's size as the dialog showed it."}},"required":["collection","files"]}"#,
        enabled: always,
        run: |c| photo_delete::run(c),
        mcp: None,
    },
    CommandSpec {
        id: "photo.shortlist.set",
        label: "Shortlist",
        menu: &[],
        bindings: &[Binding { action: "shortlist", label: "Shortlist", keys: &["s"], params: "{}" }],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"on":{"type":"boolean","description":"true puts them on their collection's shortlist, false takes them off."},"actor":{"type":"string"}},"required":["paths","on"]}"#,
        enabled: always,
        run: |c| shortlist::run(c),
        mcp: Some(SHORTLIST_AGENT),
    },
    CommandSpec {
        id: "photo.score.set",
        label: "Score by hand",
        menu: &[],
        bindings: &[
            Binding { action: "score0", label: "Score 0", keys: &["0"], params: r#"{"score":0}"# },
            Binding { action: "score1", label: "Score 1", keys: &["1"], params: r#"{"score":1}"# },
            Binding { action: "score2", label: "Score 2", keys: &["2"], params: r#"{"score":2}"# },
            Binding { action: "score3", label: "Score 3", keys: &["3"], params: r#"{"score":3}"# },
            Binding { action: "score4", label: "Score 4", keys: &["4"], params: r#"{"score":4}"# },
        ],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"score":{"type":["number","null"],"minimum":0,"maximum":4.3,"description":"The score, 0 to 4.3; null clears it."},"actor":{"type":"string"}},"required":["paths","score"]}"#,
        enabled: always,
        run: |c| score::run(c),
        mcp: Some(SCORE_AGENT),
    },
    CommandSpec {
        id: "photo.tag.set",
        label: "Set tags",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"add":{"type":"array","items":{"type":"string"},"description":"Tags to give the photos."},"remove":{"type":"array","items":{"type":"string"},"description":"Tags to take away."},"clear":{"type":"array","items":{"type":"string"},"description":"Tags to put back to the analysis's own word."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: |c| tag::run(c),
        mcp: Some(TAG_AGENT),
    },
    CommandSpec {
        id: "stack.set",
        label: "Edit stack",
        menu: &[],
        bindings: &[],
        params: STACK_SET_PARAMS,
        enabled: always,
        run: |c| stack::handle(c.cat, c.msg, &crate::mutations::read_stacks).map(Run::Done),
        mcp: Some(STACK_AGENT),
    },
    CommandSpec {
        id: "stack.name.set",
        label: "Name stack",
        menu: &[],
        bindings: &[],
        params: STACK_NAME_PARAMS,
        enabled: always,
        run: |c| name::run(c.msg),
        mcp: Some(NAME_AGENT),
    },
    CommandSpec {
        id: "stack.order.set",
        label: "Reorder",
        menu: &[],
        bindings: &[],
        params: STACK_ORDER_PARAMS,
        enabled: always,
        run: |c| order::run(c.msg),
        mcp: Some(ORDER_AGENT),
    },
    CommandSpec {
        id: "stack.reset",
        label: "Reset to drafts",
        menu: &[],
        bindings: &[],
        params: STACK_RESET_PARAMS,
        enabled: stack::reset_enabled,
        run: |c| stack::handle_reset(c.bus, c.cat, c.msg, &crate::mutations::scan).map(Run::Done),
        mcp: Some(RESET_AGENT),
    },
    CommandSpec {
        id: "stack.cover.set",
        label: "Set collection cover",
        menu: &[],
        bindings: &[Binding { action: "cover", label: "Set as collection cover", keys: &["c"], params: "{}" }],
        params: COVER_PARAMS,
        enabled: always,
        run: |c| cover::run(c.msg),
        mcp: Some(COVER_AGENT),
    },
    CommandSpec {
        id: "collection.privacy.set",
        label: "Archive or mark a collection Sensitive",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"archived":{"type":"boolean"},"sensitive":{"type":"boolean"},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection_privacy::run(c),
        mcp: None,
    },
    CommandSpec {
        id: "develop.set",
        label: "Develop edit",
        menu: &[],
        bindings: &[],
        params: DEVELOP_PARAMS,
        enabled: always,
        run: develop::run,
        mcp: Some(DEVELOP_AGENT),
    },
    CommandSpec {
        id: "develop.wb.eyedropper.run",
        label: "White balance from a spot",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"x":{"type":"number","description":"Across, 0 to 1 of the developed frame."},"y":{"type":"number","description":"Down, 0 to 1."},"actor":{"type":"string"}},"required":["path","x","y"]}"#,
        enabled: always,
        run: develop::wb_eyedropper_run,
        mcp: Some(WB_EYEDROPPER_AGENT),
    },
    CommandSpec {
        id: "develop.auto.run",
        label: "Auto fix",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos."},"pooled":{"type":"boolean","description":"Give every photo the same values (a stack): the middle photo's."},"strength":{"type":"number","description":"0 to 100: the percent of Auto's proposal to put on the sliders (100 when left out). The whole proposal is kept, so it can be raised later."},"dry_run":{"type":"boolean","description":"Report the values per photo, write nothing."},"parts":{"type":"object","description":"Which parts of Auto to run: { exposure, tone, colour } of booleans, each on when left out. Tone is Contrast, Highlights, Shadows, Whites and Blacks; Colour is Vibrance and Saturation. A part that is off leaves its sliders exactly as they are. `texture` is its own switch.","properties":{"exposure":{"type":"boolean"},"tone":{"type":"boolean"},"colour":{"type":"boolean"}}},"texture":{"type":"boolean","description":"Also put an Auto Texture mask on each photo (default off)."},"source":{"type":"string","description":"Where Auto was asked from, for the record: button, drawer, utilities or tool (the default is button, or tool when Claude asks)."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: auto::run,
        mcp: Some(AUTO_AGENT),
    },
    CommandSpec {
        id: "auto.runs.list",
        label: "Stored Auto runs",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"limit":{"type":"integer","description":"How many of the newest runs to list (default 50, at most 1000; 0 gives the count alone)."},"path":{"type":"string","description":"Only this photo's runs."}}}"#,
        enabled: always,
        run: auto::runs_list,
        mcp: None,
    },
    CommandSpec {
        id: "flight.timeline.get",
        label: "Live timeline data",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"seconds":{"type":"number","description":"How far back to read (default 30, at most 120)."},"after_us":{"type":"integer","description":"Only what ended or happened after this moment of the recorder's clock (the last answer's now_us)."}}}"#,
        enabled: always,
        run: timeline::get,
        mcp: None,
    },
    CommandSpec {
        id: "auto.runs.remove",
        label: "Delete stored Auto runs",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: auto::runs_remove,
        mcp: None,
    },
    CommandSpec {
        id: "develop.auto.strength.set",
        label: "Auto fix strength",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos; each must have an Auto proposal."},"strength":{"type":"number","description":"0 to 100: the percent of Auto's proposal to put on the eight sliders."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","strength"]}"#,
        enabled: always,
        run: auto::strength,
        mcp: None,
    },
    CommandSpec {
        id: "models.list",
        label: "List models",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: models::list,
        mcp: Some(MODELS_LIST_AGENT),
    },
    CommandSpec {
        id: "models.download.run",
        label: "Download model",
        menu: &[],
        bindings: &[],
        params: MODELS_DOWNLOAD_PARAMS,
        enabled: always,
        run: models::download,
        mcp: Some(MODELS_DOWNLOAD_AGENT),
    },
    CommandSpec {
        id: "develop.hue.get",
        label: "Read a hue",
        menu: &[],
        bindings: &[],
        params: HUE_GET_PARAMS,
        enabled: always,
        run: develop::hue_get_run,
        mcp: Some(HUE_GET_AGENT),
    },
    CommandSpec {
        id: "develop.mask.add",
        label: "Add AI mask",
        menu: &[],
        bindings: &[],
        params: MASK_ADD_PARAMS,
        enabled: always,
        run: mask::add,
        mcp: Some(MASK_ADD_AGENT),
    },
    CommandSpec {
        id: "develop.backdrop.smooth.run",
        label: "Smooth backdrop",
        menu: &[],
        bindings: &[],
        params: BACKDROP_SMOOTH_PARAMS,
        enabled: always,
        run: backdrop::run,
        mcp: Some(BACKDROP_SMOOTH_AGENT),
    },
    CommandSpec {
        id: "develop.mask.sky.set",
        label: "Sky mask choices",
        menu: &[],
        bindings: &[],
        params: MASK_SKY_PARAMS,
        enabled: always,
        run: mask::sky,
        mcp: None,
    },
    CommandSpec {
        id: "develop.vibe.set",
        label: "Copy vibe",
        menu: &[],
        bindings: &[],
        params: VIBE_SAVE_PARAMS,
        enabled: always,
        run: vibe::save,
        mcp: Some(VIBE_SAVE_AGENT),
    },
    CommandSpec {
        id: "develop.vibe.run",
        label: "Apply vibe",
        menu: &[],
        bindings: &[],
        params: VIBE_APPLY_PARAMS,
        enabled: always,
        run: vibe::apply,
        mcp: Some(VIBE_APPLY_AGENT),
    },
    CommandSpec {
        id: "develop.look.run",
        label: "Match look",
        menu: &[],
        bindings: &[],
        params: LOOK_MATCH_PARAMS,
        enabled: always,
        run: look_match::run,
        mcp: Some(LOOK_MATCH_AGENT),
    },
    CommandSpec {
        id: "develop.vibe.list",
        label: "List vibes",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: vibe::list,
        mcp: Some(VIBE_LIST_AGENT),
    },
    CommandSpec {
        id: "develop.vibe.remove",
        label: "Delete vibe",
        menu: &[],
        bindings: &[],
        params: VIBE_NAME_PARAMS,
        enabled: always,
        run: vibe::delete,
        mcp: Some(VIBE_REMOVE_AGENT),
    },
    CommandSpec {
        id: "settings.open",
        label: "Open Settings",
        menu: &[],
        bindings: &[Binding { action: "openSettings", label: "Open Settings", keys: &["ctrl+,"], params: "{}" }],
        params: r#"{"type":"object","properties":{"section":{"type":"string","description":"The section to show (import, organize, culling, develop, export, keyboard, integrations, advanced)."}}}"#,
        enabled: always,
        // the Settings tab is a screen: the command asks the screen to show it, at the section named if any
        run: |c| {
            crate::bus_bridge::publish("settings.requested", json!({ "section": c.msg.payload.get("section").cloned().unwrap_or(Value::Null) }));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "trace.run",
        label: "Write a trace now",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the flight recorder (#763) runs in every build: this writes the last 30 s of what ran, shows the file, and says its name
        run: |_| {
            let path = crate::flight_trace::write_now()?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = crate::ingest_cmds::ingest_reveal(path.to_string_lossy().into_owned());
            Ok(Run::Done(json!({ "path": path.to_string_lossy(), "name": name })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "develop.copy.open",
        label: "Copy settings",
        menu: &[],
        bindings: &[Binding { action: "copySettings", label: "Copy settings", keys: &["ctrl+shift+c"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the copied settings live on the screen (what the sliders show): the command asks the screen to open its card
        run: |_| {
            crate::bus_bridge::publish("develop.copy.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "develop.crop.toggle",
        label: "Crop tool",
        menu: &[],
        bindings: &[Binding { action: "crop", label: "Crop tool", keys: &["r"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the crop tool is the screen's: the command asks the Develop screen to open or close it
        run: |_| {
            crate::bus_bridge::publish("develop.crop.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "develop.eyedropper.toggle",
        label: "White balance eyedropper",
        menu: &[],
        bindings: &[Binding { action: "eyedropper", label: "White balance eyedropper", keys: &["i"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the eyedropper waits for a click on the photo: the command asks the Develop screen to arm or disarm it
        run: |_| {
            crate::bus_bridge::publish("develop.eyedropper.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "develop.paste.run",
        label: "Paste settings",
        menu: &[],
        bindings: &[Binding { action: "pasteSettings", label: "Paste settings", keys: &["ctrl+shift+v"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // paste what was copied onto the photo open in Develop, or the stacks or photos selected (Claude: develop_set with copy_from)
        run: |_| {
            crate::bus_bridge::publish("develop.paste.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
    },
    CommandSpec {
        id: "history.undo",
        label: "Undo",
        menu: &[],
        bindings: &[],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, false).map(Run::Done),
        mcp: Some(UNDO_AGENT),
    },
    CommandSpec {
        id: "history.redo",
        label: "Redo",
        menu: &[],
        bindings: &[],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, true).map(Run::Done),
        mcp: Some(REDO_AGENT),
    },
    CommandSpec {
        id: "library.sync.run",
        label: "Synchronize",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: sync::enabled,
        run: sync::run,
        mcp: Some(SYNC_AGENT),
    },
    // Reads the Overflow places (#870 slice 2). Started only by this request: never at launch, never by a settings save. No MCP tool: no agent starts it.
    CommandSpec {
        id: "library.overflow.run",
        label: "Read a folder",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"One listed folder to read (a read-in-place one); none: every one."}}}"#,
        enabled: overflow::enabled,
        run: overflow::run,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.merge.run",
        label: "HDR merge",
        menu: &[],
        bindings: &[],
        params: HDR_MERGE_PARAMS,
        enabled: hdr::enabled,
        run: hdr::run,
        mcp: Some(HDR_MERGE_AGENT),
    },
    CommandSpec {
        id: "hdr.preview.run",
        label: "HDR merge preview",
        menu: &[],
        bindings: &[],
        params: HDR_MERGE_PARAMS,
        enabled: always,
        run: hdr::preview_run,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.merge.get",
        label: "HDR merge result",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"by":{"type":"string","description":"The id hdr.merge.run answered with."}},"required":["by"]}"#,
        enabled: always,
        run: |c| hdr::get(c.msg),
        mcp: None,
    },
    CommandSpec {
        id: "hdr.output.render",
        label: "Make an HDR merge's picture again under its choices",
        menu: &[],
        bindings: &[],
        params: HDR_MOSAIC_PARAMS,
        enabled: always,
        run: hdr::render,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.mosaic.open",
        label: "Open an HDR merge's Draft",
        menu: &[],
        bindings: &[],
        params: HDR_MOSAIC_PARAMS,
        enabled: always,
        run: hdr_mosaic::open,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.mosaic.get",
        label: "HDR merge's regions",
        menu: &[],
        bindings: &[],
        params: HDR_MOSAIC_PARAMS,
        enabled: always,
        run: hdr_mosaic::get,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.mosaic.render",
        label: "Render an HDR merge's Draft",
        menu: &[],
        bindings: &[],
        params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id."},"selected":{"type":"integer","description":"A region to outline."}},"required":["merge"]}"#,
        enabled: always,
        run: hdr_mosaic::render,
        mcp: None,
    },
    CommandSpec {
        id: "hdr.region.set",
        label: "HDR region",
        menu: &[],
        bindings: &[],
        params: HDR_REGION_PARAMS,
        enabled: always,
        run: |c| hdr_region::run(c.msg),
        mcp: None,
    },
    CommandSpec {
        id: "task.cancel",
        label: "Cancel task",
        menu: &[],
        bindings: &[],
        params: TASK_CANCEL_PARAMS,
        enabled: always,
        run: |c| {
            let id = c.msg.payload.get("task").and_then(Value::as_u64).ok_or("task (the task's id) is required")?;
            if crate::mutations::actor_of(&c.msg.payload) == Actor::Assistant && !crate::tasks::started_by_assistant(id) {
                return Err(format!("Task {id} was not started by Claude; only the user can cancel it."));
            }
            Ok(Run::Done(json!({ "cancelled": crate::tasks::cancel(id) })))
        },
        mcp: Some(TASK_CANCEL_AGENT),
    },
];

/// The row for an id.
pub fn find(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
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
        if !cat.photo_exists(p).map_err(|e| e.to_string())? {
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
    });
    for (name, at) in storylight_catalog::timing::take() {
        timing::log_event_at(name, at);
    }
    done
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
                    "bindings": c.bindings.iter().map(|b| json!({
                        "action": b.action,
                        "label": b.label,
                        "keys": b.keys,
                        "params": serde_json::from_str::<Value>(b.params).unwrap_or(Value::Null),
                    })).collect::<Vec<_>>(),
                    "params": serde_json::from_str::<Value>(c.params).unwrap_or(Value::Null),
                    "mcp": c.mcp.as_ref().map(|a| json!({ "tool": tool_name(c.id), "about": a.about })),
                })
            })
            .collect(),
    )
}

/// The receivers live for the life of the process.
static RECEIVERS: OnceLock<Vec<Receiver>> = OnceLock::new();

/// Register the receivers for every row. Call once, after the catalog is open.
pub fn init(cat: Arc<Catalog>) {
    let _ = RECEIVERS.set(init_on(bus(), cat));
}

/// [`init`] on a given bus. All the commands share **one lane** (one inbox, one
/// thread): they change the user's data and undo steps through the same history,
/// so they must be served in the order they were sent. With a receiver each, an
/// undo sent right after an edit could be served first, find nothing to undo,
/// and the edit would commit after it (audit MSG-2). The cost is that a long
/// command (`stack.reset` re-clusters a collection) holds the others for its
/// duration.
pub fn init_on(bus: &'static storylight_bus::Bus, cat: Arc<Catalog>) -> Vec<Receiver> {
    // `stack.reset` is the one command off the lane: its re-cluster takes
    // seconds. It sends the lane its two quick steps (stack::RESET_BEGIN and
    // RESET_FINISH, which are not commands) and runs the scan on its own thread.
    let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).filter(|id| *id != "stack.reset").collect();
    ids.extend([stack::RESET_BEGIN, stack::RESET_FINISH, hdr::FINISH]);
    hdr::init(cat.clone());
    photo_export::init(cat.clone());
    sync::init(cat.clone());
    overflow::init(cat.clone());
    crate::exif_queue::init(cat.clone());
    crate::exif_queue::seed_from_catalog(); // #724: collections nobody opens still get their camera info
    crate::tag_index::init(cat.clone());
    let lane_cat = cat.clone();
    let mut receivers = bus.receive_lane(&ids, move |m| match m.topic.as_str() {
        stack::RESET_BEGIN => stack::reset_begin(&lane_cat, m),
        stack::RESET_FINISH => stack::reset_finish(&lane_cat, m),
        hdr::FINISH => hdr::finish(&lane_cat, m),
        topic => match find(topic) {
            Some(spec) => execute(spec, &lane_cat, bus, m),
            None => Err(format!("{topic} is not a command")),
        },
    });
    let reset = find("stack.reset").expect("stack.reset is a command");
    receivers.push(crate::stacking::init(bus, cat.clone()));
    receivers.push(bus.receive(reset.id, move |m| execute(reset, &cat, bus, m)));
    receivers
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_default_bindings_are_the_twenty_one_actions_and_take_object_params() {
        let mut seen = 0;
        for c in COMMANDS {
            for b in c.bindings {
                let p: Value = serde_json::from_str(b.params).unwrap();
                assert!(p.is_object(), "{}: params is a JSON object", b.action);
                seen += 1;
            }
        }
        assert_eq!(seen, 21, "pick, reject, unflag, the six color label actions, the five score actions (#710), shortlist (#839), cover, copy settings, paste settings, the crop tool, the eyedropper and open Settings are the bound actions");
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
            assert_eq!(cat.transaction(|tx| tx.flag_of("c:/shoot/a.cr3")).unwrap(), 0, "round {i}: the flag is back off");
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
        // The real stack.reset runs `mutations::scan`; this stands in with a scan that waits.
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
        let (blue, sat) = crate::mutations::develop::hue_at(&cat, &path, 1.0 / 6.0, 0.5).unwrap();
        assert!((blue - 218.6).abs() < 2.5, "a sky blue: {blue}");
        assert!((sat - 60.9).abs() < 3.0, "its saturation: {sat}");
        let (green, _) = crate::mutations::develop::hue_at(&cat, &path, 0.5, 0.5).unwrap();
        assert!((green - 114.5).abs() < 2.5, "a leaf green: {green}");
        let grey = crate::mutations::develop::hue_at(&cat, &path, 5.0 / 6.0, 0.5).unwrap_err();
        assert!(grey.contains("grey"), "{grey}");
        assert!(crate::mutations::develop::hue_at(&cat, &path, 1.5, 0.5).is_err(), "a spot outside the frame is refused");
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
        assert_eq!(crate::mutations::develop::wb_eyedropper(&cat, &path, 0.5, 0.5).unwrap(), (temp, tint));

        // One pick, one step in the photo's own history: undo puts both sliders back.
        assert_eq!(cat.history_list(&crate::mutations::develop::scope(&path), 10).unwrap().len(), 1);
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
            cat.set_flag(p, 1, Actor::User, SeqId::next()).unwrap();
        }
        let spec = find("photo.caption.set").unwrap();
        let send = |caption: Value| {
            let m = Message::backend("photo.caption.set", json!({"paths": [a, b], "caption": caption}));
            execute(spec, &cat, storylight_bus::bus(), &m)
        };
        let caption = |p: &str| cat.transaction(|tx| tx.caption_of(p)).unwrap();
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
            cat.set_flag(p, 1, Actor::User, SeqId::next()).unwrap();
        }
        let measure = || {
            let dark = storylight_library::ImageStats { luma_mean: 40.0, luma_std: 30.0, chroma_mean: 0.2, ..Default::default() };
            cat.set_stats_rows(&[storylight_catalog::StatsRow { path: a.into(), stats_json: serde_json::to_string(&dark).unwrap() }]).unwrap();
        };
        measure();
        let tags_of = |p: &str| {
            let stats = cat.photo_record(p).unwrap().and_then(|r| r.stats_json);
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
        assert_eq!(cat.tag_edits_of(a).unwrap().get("underexposed"), None, "the analysis's own tag is not stored as an addition");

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
            cat.set_flag(p, 1, Actor::User, SeqId::next()).unwrap();
        }
        let spec = find("photo.label.set").unwrap();
        let send = |label: Value| {
            let m = Message::backend("photo.label.set", json!({"paths": [a, b], "label": label}));
            execute(spec, &cat, storylight_bus::bus(), &m)
        };
        let label = |p: &str| cat.transaction(|tx| tx.label_of(p)).unwrap();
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
        let spec = CommandSpec { id: "x.y.set", label: "", menu: &[], bindings: &[], params: "{}", enabled: never, run: boom, mcp: None };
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
        assert!(!cat.photo_exists(&fresh).unwrap());
        assert_eq!(send(flag, json!({"paths": [fresh.clone()], "flag": "reject"})).unwrap()["count"], 1);
        assert!(cat.photo_exists(&fresh).unwrap(), "the change created its row");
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
        let spec = CommandSpec { id: "x.y.set", label: "", menu: &[], bindings: &[], params: "{}", enabled: ok, run, mcp: None };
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

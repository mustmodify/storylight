//! The command table (docs/design/commands-and-ops.md section 3.3): one row per command, the parameter schemas and agent
//! descriptions its rows share, and the receivers that serve them (`init`).
//!
//! Moved here from `commands/mod.rs` with the mutations (#979): `mod.rs` keeps the types and `execute`; the table is data.

use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_bus::{bus, Receiver};
use storylight_catalog::{Actor, Catalog};

use super::{art_filter, auto, backdrop, caption, cover, develop, flag, hdr, hdr_mosaic, hdr_region, history, label, look_match, wb_match, mask, models, name, order, vibe, score, shortlist, stack, sync, tag};
use super::{event_edits, listing, collection, collection_privacy, collection_status, label_name, photo_collection, photo_delete, photo_export, photo_remove, queries, timeline};
use super::{Agent, Binding, CommandSpec, Ctx, Effects, Kept, Run, Store, Undo, execute};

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

const FLAG_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"flag":{"type":["string","null"],"enum":["pick","keep","reject",null],"description":"pick, keep, reject, or null to clear (undecided)."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","flag"]}"#;
const STACK_SET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"uuid":{"type":["string","null"],"description":"The stack; null makes a new one."},"images":{"type":["array","null"],"items":{"type":"string"},"description":"Its frames (filenames); null dissolves the stack."},"actor":{"type":"string"}},"required":["path"]}"#;
const STACK_NAME_PARAMS: &str = r#"{"type":"object","properties":{"key":{"type":"string","description":"The stack key, <collection dir>|<anchor filename>."},"name":{"type":["string","null"],"description":"Empty or null clears the name."},"actor":{"type":"string"}},"required":["key"]}"#;
const STACK_ORDER_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"order":{"type":"array","items":{"type":"object"},"description":"Top-level elements in their new order: {\"stack\": uuid} or {\"photo\": filename}."},"actor":{"type":"string"}},"required":["path","order"]}"#;
const STACK_RESET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection."},"params":{"type":"object","description":"Stacking parameters."},"keep_kept":{"type":"boolean","description":"Re-cluster only the drafts and leave every kept stack as it is (the Similarity slider); the value is kept for the collection."},"actor":{"type":"string"}},"required":["path"]}"#;
const COVER_PARAMS: &str = r#"{"type":"object","properties":{"collection":{"type":"string"},"cover":{"type":["string","null"],"description":"The frame path to pin; empty or null unpins."},"actor":{"type":"string"}},"required":["collection"]}"#;
const DEVELOP_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"One photo's gesture: its path, with before and after."},"before":{"type":"object","description":"The edit before the gesture."},"after":{"type":"object","description":"The edit after it."},"paths":{"type":"array","items":{"type":"string"},"description":"Several photos at once, with settings: one change, one undo step in the library history."},"settings":{"type":"object","description":"With paths: the Develop settings to put on each."},"step":{"type":"boolean","description":"The Develop screen's own save of the sliders mid-drag only: false stores the whole `after` and records NO undo step (the gesture's own develop.set is the step). Default true. An agent is refused false."},"mode":{"type":"string","enum":["set","add"],"description":"With paths: set (default) or add to each photo's own value."},"actor":{"type":"string"}}}"#;
const HISTORY_PARAMS: &str = r#"{"type":"object","properties":{"scope":{"type":"string","description":"'library' (default)."},"image":{"type":"string","description":"A photo path: that photo's Develop history instead."},"actor":{"type":"string"},"expected":{"type":"integer","description":"The history entry id the sender means: refused (status stale) unless it is the one on top."},"own_only":{"type":"boolean","description":"Refused (status not_yours) unless the step on top was made by the same actor."}}}"#;

const HDR_MERGE_PARAMS: &str = r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection the bracket is in."},"bracket":{"type":"string","description":"The bracket's id (its first frame by name)."},"files":{"type":"array","items":{"type":"string"},"description":"The bracket's mergeable raws (paths)."},"base":{"type":"string","description":"The Base among them (path)."},"actor":{"type":"string"}},"required":["collection","bracket","files","base"]}"#;
const HDR_MOSAIC_PARAMS: &str = r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id (the id hdr.merge.run answered with)."}},"required":["merge"]}"#;
const HDR_FIND_PARAMS: &str = r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id (the id hdr.merge.run answered with)."},"path":{"type":"string","description":"Instead of merge: the merged -SL-HDR file, or one of the raws it was made from."}}}"#;
const HDR_REGION_PARAMS: &str = r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id (the id hdr.merge.run answered with)."},"region":{"description":"The region's id; for a choice, a bias or a reset a list of ids too (one history step for all of them).","oneOf":[{"type":"integer"},{"type":"array","items":{"type":"integer"},"minItems":1}]},"source":{"type":"integer","description":"The exposure's index (with choice or bias)."},"choice":{"type":"string","enum":["auto","include","exclude"],"description":"What to do with that exposure in the region."},"refine":{"type":"boolean","description":"Split the region into at most five parts."},"recombine":{"type":"boolean","description":"Put a refined region's parts back."},"bias":{"type":"number","description":"With source: the factor that exposure's computed weight is scaled by in the region (1 = as computed, kept between 1/8 and 8)."},"reset":{"type":"boolean","description":"Put the region's biases back to 1 (every region's when region is left out)."},"actor":{"type":"string"}},"required":["merge"]}"#;
const TASK_CANCEL_PARAMS: &str = r#"{"type":"object","properties":{"task":{"type":"integer","description":"The task's id (task/started, or the reply of the command that started it)."}},"required":["task"]}"#;

const HDR_OPEN_AGENT: Agent = Agent {
    about: "Get an HDR merge's regions ready to read and edit (the Eligibility tab's data), by the merge id hdr_merge_run replied with, or by the path of the merged file or a raw of it (give one of merge, path). Replies { ready: true } or the id of a task that makes them (it takes about as long as the merge; task_cancel stops it). Then hdr_mosaic_get reads them.",
    params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id, from hdr_merge_run's reply."},"path":{"type":"string","description":"Instead of merge, for a merge made earlier (by anyone): the merged -SL-HDR file, or one of the raws it was made from. The reply gives its merge id."}},"additionalProperties":false}"#,
};
const HDR_MOSAIC_AGENT: Agent = Agent {
    about: "An HDR merge's regions: for each its id, share of the picture, which exposures it may use (index 0 is the first), what was chosen, and how much of each exposure is clipped, crushed or moved there; with a coarse map of which region every part of the picture is in (rows from the top). Numbers only, no picture. Open the merge first with hdr_mosaic_open.",
    params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id, from hdr_merge_run's reply."},"path":{"type":"string","description":"Instead of merge, for a merge made earlier (by anyone): the merged -SL-HDR file, or one of the raws it was made from. The reply gives its merge id."}},"additionalProperties":false}"#,
};
const HDR_REGION_AGENT: Agent = Agent {
    about: "Change which exposures a region of an HDR merge uses, as the Eligibility tab does: give one of source with choice (auto, include, exclude), source with bias, reset, refine or recombine. One undoable step in the library history. This changes the regions only: the saved merge file updates when it is remade with hdr_output_render, and undoing the step needs a remake too.",
    params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id, from hdr_merge_run's reply."},"region":{"description":"The region's id (hdr_mosaic_get); for a choice, a bias or a reset a list of ids too (one history step for all of them).","oneOf":[{"type":"integer"},{"type":"array","items":{"type":"integer"},"minItems":1}]},"source":{"type":"integer","description":"The exposure's index (with choice or bias)."},"choice":{"type":"string","enum":["auto","include","exclude"],"description":"What to do with that exposure in the region."},"refine":{"type":"boolean","description":"Split the region into at most five parts."},"recombine":{"type":"boolean","description":"Put a refined region's parts back."},"bias":{"type":"number","description":"With source: the factor that exposure's computed weight is scaled by in the region (1 = as computed, kept between 1/8 and 8)."},"reset":{"type":"boolean","description":"Put the region's biases back to 1 (every region's when region is left out)."}},"required":["merge"],"additionalProperties":false}"#,
};
const HDR_RENDER_AGENT: Agent = Agent {
    about: "Remake an HDR merge's saved file under the regions' current choices (after hdr_region_set, or after undoing one). The file is written over the old one. Runs as a task (progress in the Tasks panel; task_cancel stops it).",
    params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id, from hdr_merge_run's reply."}},"required":["merge"],"additionalProperties":false}"#,
};

const HDR_MERGE_AGENT: Agent = Agent {
    about: "Merge an exposure bracket into one HDR DNG, written next to the raws, as a task (replies with its id at once; it takes a minute or more). Name the bracket's raw frames (two or more, as grouped in a stack); the middle exposure is the Base. Refused unless the Base is in a stack. The new DNG joins that stack, and the merge is ONE undoable step in the library history (history_undo sends the DNG to the Recycle Bin and takes it out of the stack). One merge at a time. Writes a new file into the user's collection - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection the bracket is in (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"minItems":2,"description":"The bracket's raw frames (frame_list)."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const TASK_CANCEL_AGENT: Agent = Agent {
    about: "Stop a task Claude started (a render, a merge, a download, a sync), by the id its tool replied with. Only tasks Claude started: one the user started is theirs to stop. The task ends as cancelled; what it had finished stays. Says whether there was anything running to cancel.",
    params: r#"{"type":"object","properties":{"task":{"type":"integer","description":"The task's id, from the reply of the tool that started it."}},"required":["task"],"additionalProperties":false}"#,
};

const MODELS_LIST_AGENT: Agent = Agent {
    about: "The models Storylight uses for its AI features (the AI masks, face and people detection): for each its id, what it is for, its size in bytes, and whether it is installed, plus the free space on the drive a download would use. Read this before offering a download: the sizes are real (the subject model is 224 MB).",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};
const MODELS_DOWNLOAD_AGENT: Agent = Agent {
    about: "Download one AI model that is not installed (see models_list for the ids, sizes and what is missing). It runs as a task (progress in the Tasks panel, cancellable) and each file is kept only if its size and sha256 are exactly the expected ones. Refused when it would leave the drive under 20 GB free, for an unknown id, and for a model that ships with the app. A download is a large network transfer on the user's connection: do it only when the user asked for it, and tell them the size first.",
    params: r#"{"type":"object","properties":{"id":{"type":"string","description":"The model's id from models_list."}},"required":["id"],"additionalProperties":false}"#,
};
const PROBLEM_REPORT_AGENT: Agent = Agent {
    about: "Save a problem report: one .zip with the app's recent logs, the versions, the computer and the settings (folder paths cut to their last name), no photos and no catalog; Sensitive collections' names are replaced. Without path it only shows what the report would hold. It never replaces a file, refuses a place inside the photo folders, and sends nothing anywhere.",
    params: r#"{"type":"object","properties":{"path":{"type":"string","description":"A new .zip file, in a folder outside the photos. Leave out to preview."}},"additionalProperties":false}"#,
};
const UPDATE_GET_AGENT: Agent = Agent {
    about: "The update notice now: { version, url } while a newer Storylight is waiting to be shown, else null. The app asks at most once a day, and only when Settings > Advanced > Check for new versions is on.",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};
const UPDATE_CLOSE_AGENT: Agent = Agent {
    about: "Not now: hide the update notice for that version. A newer version shows it again.",
    params: r#"{"type":"object","properties":{"version":{"type":"string","description":"The version the notice names."}},"required":["version"],"additionalProperties":false}"#,
};
const SYNC_AGENT: Agent = Agent {
    about: "Synchronize the catalog with the folders listed in Settings > Organize > Folders: every folder under them that holds photos becomes a collection, and each photo file a catalog row (nothing is decoded, so it takes seconds, not hours). Run it when photos were put on a drive outside Storylight. Give `path` to synchronize one listed folder (a path that is not listed is refused, and the reply lists the ones that are), or none for all of them. It runs as a task (progress in the Tasks panel, cancellable) and is safe to run again: existing photos, flags, edits and stacks are never touched, and nothing is deleted or moved; folders and photos that are gone from the disk are only counted (a collection is marked Not found on disk). A folder whose drive is not there is skipped and reported as offline. Folders marked Sensitive are registered as Sensitive and are never described. The reply to the task's end says what was new.",
    params: r#"{"type":"object","properties":{"path":{"type":"string","description":"One listed folder to synchronize; none: every listed folder."}},"additionalProperties":false}"#,
};
const MODELS_DOWNLOAD_PARAMS: &str = r#"{"type":"object","properties":{"id":{"type":"string","description":"The model's id from models_list."}},"required":["id"]}"#;

const HUE_GET_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"x":{"type":"number","description":"Across, 0 to 1 of the developed frame."},"y":{"type":"number","description":"Down, 0 to 1."}},"required":["path","x","y"]}"#;

const HUE_GET_AGENT: Agent = Agent {
    about: "The hue a hue-range mask would see at a spot of a photo: pass `x` and `y`, the spot's position as LONG-EDGE PROPORTIONS of the full-size photo (the photo's LONG side is 1.0 and the short side its fraction: on a 3:2 landscape x runs 0 to 1 and y 0 to 0.666667, on a portrait the other way; from the top-left of the upright, uncropped photo; give 6 or more decimals for pixel-exact work); units_convert turns pixels, percent or the pixels of an image a tool returned into them. Answers the hue in degrees (0 red, 60 yellow, 120 green, 210 sky blue, 300 magenta) and the saturation in percent, measured as a range mask measures (after the photo's own white balance and Exposure, as the screen encodes it, over a small patch), so setting a hue range to that hue selects that colour. Use it to set a mask's `hue` (develop_set `masks`, kind hue) from something you can see. Reads only; changes nothing. A spot that is blown out, black or grey has no hue and is refused with the reason. With `x2` and `y2` (the opposite corner, same proportions) it returns instead a hue-by-saturation histogram of the colours in that box: 12 hue bins of 30 degrees by 4 saturation bins, as a hue range mask reads them. To choose a hue range, look at the biggest bins. With `mask` (the id of one of the photo's masks, from develop_get) it returns the same histogram for the pixels that mask selects (a box with x, y, x2, y2 narrows it); no spot is needed.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo within the collection."},"x2":{"type":"number","description":"Box mode: the opposite corner across, a long-edge proportion (the photo's long side is 1.0)."},"y2":{"type":"number","description":"Box mode: the opposite corner down, a long-edge proportion (the same unit as x and y)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The same as filename: a list of ONE photo."},"x":{"type":"number","description":"Across: a long-edge proportion (the photo's long side is 1.0), from the left (upright, uncropped photo; 6 or more decimals for pixel-exact work)."},"y":{"type":"number","description":"Down: a long-edge proportion (the same unit; a landscape's y runs 0 to its short-side fraction), from the top."},"mask":{"type":"string","description":"Mask mode: a mask id from develop_get; answers the hue-by-saturation histogram of the colours that mask selects (x and y are then optional, a box narrows it)."}},"required":["collection_id","filename"],"additionalProperties":false}"#,
};

const MASK_ADD_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"group":{"type":"string","enum":["sky","plants","person","water","building","ground","subject","lips","teeth","eyes","irises","face_skin"],"description":"What to select: a region of the picture, the subject, or a part of a face (lips, teeth, eyes, irises, face_skin)."},"face":{"type":"integer","minimum":1,"description":"Only for a face part: which face, 1 being the biggest (default: every face, one mask each)."},"name":{"type":"string","description":"What to call the mask (default: the group)."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["path","group"]}"#;

const BACKDROP_SMOOTH_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos."},"strength":{"type":"number","minimum":0,"maximum":100,"description":"Smooth's slider on the mask, 0 to 100 (default 60)."},"keep_shadows":{"type":"boolean","description":"Cast shadows are always left alone; only true (the default) is accepted."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths"]}"#;

const BACKDROP_SMOOTH_AGENT: Agent = Agent {
    about: "Smooth the backdrop of one or several photos (a studio's paper, wall or floor behind a subject): adds a mask named \"Smooth backdrop\" to each photo and puts Smooth on it, so the broad creases and ridges of the backdrop are flattened while its grain, colour, the fall of the light and its cast shadows stay. The mask is the wall and floor the region model sees, less the subject and a margin around it (the creases right under and beside the subject are left alone). Needs the subject model (models_list). Run as a task (a few seconds a photo; the reply is the task's id, it shows in the Tasks panel and says the share of each frame it smoothed and what the mask is made of by class (wall 61%, floor 30%, bed 9%: a room shot shows a lot of bed and table) when it ends); all the photos are changed as ONE undoable step in the library history (history_undo, no scope). The mask stays an ordinary, editable mask: change its Smooth, Amount or Invert (develop_set `masks`, or the Masks card), or delete it. A second run replaces the mask the first made. A photo with no wall or floor in it is left alone and named in the task's last line.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos."},"strength":{"type":"number","minimum":0,"maximum":100,"description":"Smooth's slider on the mask, 0 to 100 (default 60)."},"keep_shadows":{"type":"boolean","description":"Cast shadows are always left alone; only true (the default) is accepted."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const REMOVE_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"spots":{"type":"array","items":{"type":"object"},"description":"Circles {kind:'circle', cx, cy, r, feather?} and brush strokes {kind:'brush', points:[[x,y],..], size, feather?}: x and y long-edge proportions (the photo's long side is 1.0; the same unit as masks and crop_get), r and size in the same unit (fractions of the long edge), feather 0 to 100 (default 20)."},"mode":{"type":"string","enum":["add","set"],"description":"add (default): the spots go last in the list; set: they are the whole list (an empty list takes every spot away)."}},"required":["path","spots"]}"#;

const MASK_SKY_PARAMS: &str = r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"mask":{"type":"string","description":"The id of the Sky mask in the photo's edit."},"mode":{"type":"string","enum":["clear","whole"],"description":"clear: the sky with the clouds weaker; whole: everything above the land, clouds and haze at full strength."},"precise":{"type":"boolean","description":"true: closed-form matting edges (slow the first time, a stored swap after); false: the ordinary ones."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["path","mask"]}"#;

const MASK_SKY_AGENT: Agent = Agent {
    about: "Change a Sky mask's choices on a photo (the same command as the Sky mask's switches in Develop): `mode` is `clear` (the sky with the clouds weaker) or `whole` (everything above the land, clouds and haze at full strength), and `precise` true gives closed-form matting edges instead of the ordinary ones; give either or both. `mask` is the id of a Sky mask in the photo's edit (develop_get lists the masks; a Sky mask is one made with develop_mask_add group sky). A selection made before is swapped in at once; one not made yet is made first, as a task (the whole sky takes a few seconds, the precise edges seconds to tens of seconds; it shows in the Tasks panel). Either way it is ONE undoable change of the photo's edit (history_undo takes it back).",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo."},"mask":{"type":"string","description":"The id of the Sky mask in the photo's edit (develop_get)."},"mode":{"type":"string","enum":["clear","whole"],"description":"clear: the sky with the clouds weaker; whole: everything above the land, clouds and haze at full strength."},"precise":{"type":"boolean","description":"true: closed-form matting edges (slow the first time, a stored swap after); false: the ordinary ones."}},"required":["collection_id","filename","mask"],"additionalProperties":false}"#,
};

const REMOVE_AGENT: Agent = Agent {
    about: "Remove spots from a photo: dust, a blemish, a wire, a stray object. Give circles and brush strokes; each is filled by the removal model from the picture around it (a model on this computer; it is a download, models_download_run with id remove). The spots are stored in the photo's edit (one undo step per call, history_undo takes them off) and the fill is drawn when the photo is open in the app, a few seconds after it opens or the list changes; it is made once at the working picture's resolution and matched to the photo's own noise, so it looks like the rest at 100 % and in an export. Positions are long-edge proportions of the picture as it is shown upright and uncropped (the photo's long side is 1.0; 0,0 top left); a circle's r and a brush's size are in the same unit (0.01 is one hundredth of the long side). Nothing is written to Lightroom: the spots live in Storylight's edit only. Changes the user's edit - use it only when they asked. Weak case: a spot inside a clipped highlight is filled from the flat plateau around it, so it cannot bring back detail that is not there.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo."},"spots":{"type":"array","items":{"type":"object"},"description":"Circles {kind:'circle', cx, cy, r, feather?} and brush strokes {kind:'brush', points:[[x,y],..], size, feather?} (at most 64 spots, 512 points a stroke, r or size at most 0.5). feather 0 to 100 softens the paste edge (default 20)."},"mode":{"type":"string","enum":["add","set"],"description":"add (default): the spots go last in the list; set: they are the whole list (an empty list takes every spot away)."}},"required":["collection_id","filename","spots"]}"#,
};

const MASK_ADD_AGENT: Agent = Agent {
    about: "Add a mask to a photo's edit that selects what a model sees in it: its sky, plants, person, water, building or ground, or its subject (the main thing in the picture; the slower model, several seconds), or a PART OF A FACE: lips, teeth (the bright pixels of the mouth opening), eyes, irises or face_skin (the face minus eyes, brows and lips), found by the face mesh, one mask per face (`face` picks one, 1 being the biggest), made of polygon components you can edit. The model runs once, as a task (a few seconds; the reply is the task's id and it shows in the Tasks panel), and the result is stored with the photo's edit, so the mask never changes afterwards and re-rendering never runs the model. The mask appears in the photo's masks when the task is done. The mask is an ordinary one with an 'AI selection' range: set its local sliders (exposure, highlights, temp ...) with develop_set `masks`, read it with develop_get, flip it with invert, ease it with amount. It is added as ONE undoable step in the library history (history_undo, no scope) when the task finishes. A photo has at most 16 masks. Needs the segmentation model files; the reply says so if they are missing. Changes the user's edit - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo."},"group":{"type":"string","enum":["sky","plants","person","water","building","ground","subject","lips","teeth","eyes","irises","face_skin"],"description":"What to select: a region of the picture, the subject, or a part of a face (lips, teeth, eyes, irises, face_skin)."},"face":{"type":"integer","minimum":1,"description":"Only for a face part: which face, 1 being the biggest (default: every face, one mask each)."},"name":{"type":"string","description":"What to call the mask (default: the group)."}},"required":["collection_id","filename","group"],"additionalProperties":false}"#,
};

const VIBE_SAVE_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"What to call the vibe (an existing name is replaced)."},"from":{"type":"string","description":"A photo whose Develop settings to save."},"settings":{"type":"object","description":"Or the values themselves (what the sliders show)."},"look_from":{"type":"string","description":"With settings: the photo whose look (measured on its developed picture) the vibe matches when it carries Light or Colour. Default none: the values are copied."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","detail","effects","art_filter","geometry"]},"description":"Which groups to keep. Default all but geometry."},"actor":{"type":"string"}},"required":["name"]}"#;
const VIBE_APPLY_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"The vibe."},"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths: one change, one undo step in the library history."},"strength":{"type":"number","description":"0 to 100, default 100: how much of a matched look to apply."},"dry_run":{"type":"boolean","description":"Solve and report, write nothing."},"pooled":{"type":"boolean","description":"A matched look: give every photo the same values (the median of their solves)."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["name","paths"]}"#;
const ART_FILTER_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths: one change, one undo step in the library history."},"id":{"type":["string","null"],"description":"A filter's id from develop.artfilter.list; null takes the filter off."},"strength":{"type":"number","description":"0 to 100, default 100."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","id"]}"#;
const ART_FILTER_LIST_AGENT: Agent = Agent {
    about: "The art filters: fixed looks that go on top of a photo's own corrections. Each one's id, name and what it does.",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};
const ART_FILTER_AGENT: Agent = Agent {
    about: "Put an art filter (see develop_artfilter_list) on photos of one collection, or with `id` null take theirs off, as ONE undoable step in the library history. The filter is laid over each photo's own settings, which it leaves as they are; a second filter replaces the first. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos."},"id":{"type":["string","null"],"description":"The filter's id from develop_artfilter_list; null takes the filter off."},"strength":{"type":"number","description":"0 to 100, default 100."}},"required":["collection_id","filenames","id"],"additionalProperties":false}"#,
};
const VIBE_NAME_PARAMS: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"The vibe."}},"required":["name"]}"#;

const VIBE_SAVE_AGENT: Agent = Agent {
    about: "Save a photo's Develop settings as a named vibe, by group: light (Exposure ... the curve), colour (white balance, vibrance, saturation, profile), detail (sharpening, noise reduction), effects (Texture, Clarity, Dehaze, Encrisp, vignette), art_filter (the art filter on the photo) and geometry (crop, straighten, turns, flips; only when named). `filename` is the photo whose values are kept as they are now; `groups` defaults to all but geometry. An existing name is replaced. The user's vibes are listed in Develop and by develop_vibe_list; apply one with develop_vibe_run. A vibe that carries Light or Colour also stores the photo's look (colour cast, brightness spread, colour strength), so applying it brings each photo to that look instead of copying slider positions. This saves a look, it changes no photo.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo whose settings to save."},"name":{"type":"string","description":"What to call the vibe."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","detail","effects","art_filter","geometry"]},"description":"Which groups to keep (default all but geometry)."}},"required":["collection_id","filename","name"],"additionalProperties":false}"#,
};
const VIBE_APPLY_AGENT: Agent = Agent {
    about: "Apply a saved vibe (see develop_vibe_list) to photos of one collection: the vibe's values replace each photo's own for the groups it was saved with, as ONE undoable step in the library history (history_undo, no scope), exactly as the user's Apply in Develop does. A vibe that carries a look decides per photo from its neutral colour cast: a photo in the source's light has its Light and Colour sliders solved to what the source's edit changed (about a second a photo), a photo in other light gets the saved values; a photo whose result would come out flat (a good deal narrower in tone than the source) is left unchanged and named (`how`: skipped); the answer says which (`how`: matched or copied), with the values, the residual of a matched one and a line like \"matched 18, copied the values on 6 (different light)\"; `dry_run` answers without writing and `strength` (0-100) blends. A photo that is missing refuses the whole call. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos to apply it to."},"name":{"type":"string","description":"The vibe's name from develop_vibe_list."},"strength":{"type":"number","description":"0 to 100, default 100: how much of a matched look to apply."},"dry_run":{"type":"boolean","description":"Solve and report the values per photo, write nothing."},"pooled":{"type":"boolean","description":"Give every photo the same values (the median of the individual solves), for a burst or stack that must not flicker."}},"required":["collection_id","filenames","name"],"additionalProperties":false}"#,
};
const LOOK_MATCH_PARAMS: &str = r#"{"type":"object","properties":{"from":{"type":"string","description":"The photo whose look to match (its developed picture, as its stored edit shows it)."},"paths":{"type":"array","items":{"type":"string"},"description":"The photos to change: one change, one undo step in the library history."},"strength":{"type":"number","description":"0 to 100, default 100: how much of the solved look to apply."},"dry_run":{"type":"boolean","description":"Solve and report, write nothing."},"only":{"type":"string","enum":["light","colour"],"description":"Solve only the Light sliders or only the Colour sliders; the other group stays as it is. Default both."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["from","paths"]}"#;
const LOOK_MATCH_AGENT: Agent = Agent {
    about: "Make photos look like another photo: measure the developed picture of `from_filename` (colour cast, colour strength, and the tones from shadow to highlight) and set each of `filenames`' Light and Colour sliders (Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temp, Tint, Vibrance, Saturation) to the values that bring it closest to that picture. The target is the other photo as it looks, not the numbers on its sliders, so the photos may have been shot in different light; nothing else on a photo changes. ONE undoable step in the library history (history_undo, no scope); more than three photos run as a task. The answer gives per photo the values put, the residual (mean colour difference from the look; under 5 is a match, `matched`) and a line like \"matched 5 to _T1A2661; 1 couldn't fully match\". `dry_run` (at most three photos) answers without writing; `strength` (0-100) blends from neutral. Changes the user's edits - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"from_filename":{"type":"string","description":"The photo to look like (in the same collection)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos to change."},"strength":{"type":"number","description":"0 to 100, default 100: how much of the solved look to apply."},"dry_run":{"type":"boolean","description":"Solve and report the values per photo, write nothing."},"only":{"type":"string","enum":["light","colour"],"description":"\"light\": solve only Exposure, Contrast, Highlights, Shadows, Whites and Blacks, and leave Temp, Tint, Vibrance and Saturation as they are (so a set matched on a backdrop by develop_wb_eyedropper_run keeps it). \"colour\": only Temp, Tint, Vibrance and Saturation. Default both."}},"required":["collection_id","from_filename","filenames"],"additionalProperties":false}"#,
};
const WB_MATCH_PARAMS: &str = r#"{"type":"object","properties":{"from":{"type":"string","description":"The photo whose spot to match."},"x":{"type":"number","description":"The spot on it, across: a long-edge proportion of the full-size, upright, uncropped photo (its long side is 1.0)."},"y":{"type":"number","description":"Down, a long-edge proportion."},"paths":{"type":"array","items":{"type":"string"},"description":"The photos to change: one change, one undo step in the library history."},"spots":{"type":"object","description":"Per photo path, {x, y}: where to measure it when that is not the same place as on the first photo."},"dry_run":{"type":"boolean","description":"Solve and report, write nothing."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["from","x","y","paths"]}"#;
const WB_MATCH_AGENT: Agent = Agent {
    about: "Match white balance: make a spot of each of `paths` look like a spot of the photo `from`, as developed: solves Temp and Tint only (everything else on a photo stays) on each, at the same place unless `spots` names another, as ONE undoable step in the library history, all or nothing. x, y and spots are long-edge proportions of the full-size, upright, uncropped photo (long side 1.0), and must be inside its crop. Answers per photo the Temp and Tint put, where it measured and how far its R/G and B/G still are from the reference's (under 0.01 is a match). `dry_run` writes nothing.",
    params: WB_MATCH_PARAMS,
};
const AUTO_AGENT: Agent = Agent {
    about: "Auto, for raw photos only (a JPEG, TIFF or PNG is left as it is and the answer lists it; a DNG is a raw): set photos' Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Vibrance and Saturation to what Lightroom's Auto would give them (a fixed recipe, plus an Exposure that follows how bright the photo is after its lens correction and white balance). White balance: when the person's setting 'Auto corrects white balance' is on (the default), Auto also moves Temp from the camera's own white balance toward the light that makes the scene average grey, by no more than a modest step, and leaves Tint; a photo whose camera or picture cannot tell gets no move; off leaves Temp and Tint alone (set them with develop_wb_eyedropper_run or develop_set). Each photo also keeps what Auto proposed (develop_get shows `auto`, and `auto_edited` once a slider has been moved by hand), so the user can change the strength later. Values replace the photo's own for those eight sliders, as ONE undoable step in the library history (history_undo, no scope); more than three photos run as a task. `pooled` gives every photo the values of the middle photo, for a stack or burst that must not flicker. `dry_run` (at most three photos) reports the values per photo and writes nothing. Changes the user's edits - use it only when they asked.",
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
    about: "Set, or clear, the pick/keep/reject flag on frames of one collection - the P/K/X/U cull, from an assistant. Pass `flag`: 'pick', 'keep', 'reject', or null (also 'clear') to make the frame undecided again. Lightroom has no Keep: it sees a kept frame as unflagged. Sends the same request the culling UI does: the catalog flag is written (queued for the XMP sidecar), a running app repaints, and the change is recorded in the library history so history_undo (or Ctrl+Z) reverses it. Frames already at that flag are left alone. This changes your library - use it only when you mean to.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filenames":{"type":"array","description":"Frame filenames within the collection.","items":{"type":"string"}},"flag":{"type":["string","null"],"description":"'pick', 'keep', 'reject', or null (also 'clear'/'undecided') to remove the flag."},"sequence_id":{"type":"string","description":"Optional, and only echoed: it does not chain writes or group undo; every call is its own undo step."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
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
    about: "Set Develop settings on one photo or several, e.g. {\"exposure\": 0.5, \"contrast\": 10}: the settings you give are merged into each photo's current edit and everything else stays. Unknown settings are refused by name, and a refused call changes nothing. To COPY AND PASTE settings pass `copy_from` (a photo) instead of `settings`, with `filenames` (the photos to paste onto) and optionally `groups` (light, colour, hsl, grading, detail, effects, art_filter, geometry, masks; all but geometry and masks by default; hsl is the colour mixer's 24 sliders and grading the colour grading's 14): the photo's values of those groups replace each target's own, as ONE undoable step. MASKS (local adjustments, #147) are the `masks` setting: a list of at most 16 (a mask may have at most 16 components; an edit over either limit is REFUSED by name, nothing is stored or dropped; to combine a mask's components into one stored raster, pass flatten: that mask's id), each {id (short unique text: what another mask's reference names), name, invert, amount (0-100, default 100), enabled (true unless you say false: a mask with enabled false applies none of its local sliders but is still selected, so a mask that reads it and the red overlay still see it; the user's eye on the Masks list), components: [{op: add|subtract|intersect, invert, kind: \"luminance\" with lo, lo_feather, hi, hi_feather (percent of the brightness range, as the screen shows it after the global Exposure), or kind: \"hue\" with hue (degrees: 0 red, 60 yellow, 120 green, 210 sky blue, 300 magenta), width and feather (degrees either side of it: full, then easing off), min_sat (percent: colours less saturated than this are left out), or kind: \"linear\" with x0, y0, x1, y1 (long-edge proportions, as below; full at the start, nothing at the end), or kind: \"radial\" with cx, cy (centre) and rx, ry (radii), all LONG-EDGE PROPORTIONS of the full-size photo (the photo's LONG side is 1.0 and the short side its fraction: on a 3:2 landscape x runs 0 to 1 and y 0 to 0.666667, on a portrait the other way; from the top-left of the upright, uncropped photo; give 6 or more decimals for pixel-exact work); a size is in the same unit, so a circle is rx = ry; the reply says where each shape landed in both proportions and pixels; develop_get returns the same proportions; units_convert turns pixels, percent or the pixels of a returned image into them), and radial_feather (percent), or kind: \"polygon\" with points (a list of [x, y] long-edge proportions, 3 to 256, closed from the last to the first; all a photo's polygons together at most 2048 points) and polygon_feather (a fraction, 0 to 1, of the photo's shorter side: the edge eases in over that width, full beyond it), or a radial's angle (degrees, clockwise, about its centre; 0 is rx across and ry down), or kind: \"raster\" with raster (the id of a stored AI selection; make one with develop_mask_add, do not invent ids), or kind: \"mask\" with mask (the id of ANOTHER mask in the same list: the range is that mask's selection as the user sees it, after its own invert and amount, then this range's invert and op; its local sliders are not carried; a missing mask, the mask itself or a cycle is refused by name, and so is removing a mask another still uses)}], local: {exposure (EV), contrast, highlights, shadows, whites, blacks, temp, tint, saturation, vibrance, texture, clarity (-100..100)}}; the local sliders are added to the global ones, weighted by how much each pixel is selected. `masks` replaces the photo's whole list, so read it with develop_get first to change one; it is its own copy-and-paste group (`masks`, off unless named). CROP: `crop_box` [x1, y1, x2, y2] sets the crop in long-edge proportions of the full-size photo (the long side is 1.0), the same unit as masks; develop_get shows the crop the same way, as crop_box (the crop_left, crop_top, crop_right and crop_bottom insets are not agent settings). Pixel i covers [i, i+1) and its centre is i+0.5, everywhere; pixel-exact work needs 6 or more decimals (one pixel of a 50,000 px side is 0.00002); the crop is rounded to whole pixels (half up), or with crop_exact: true refused unless its edges are whole pixels (to a ten-thousandth of a pixel). Pass `filename` for one photo (one undoable step in that photo's own Develop history: history_undo with collection_id + filename), or `filenames` for several (the same settings on each, ONE undoable step in the library history: history_undo with no scope; a photo that is missing refuses the whole call). `mode`: \"set\" (default) puts the values on each photo; \"add\" adds each number to the photo's own value, kept inside the slider's range, for 'brighten each by 0.3 EV' (sliders only; read the current values with develop_get). The photo's file is not touched; the edit is the catalog's, and goes to the Lightroom sidecar like any other. If a photo is open in Develop it repaints by itself. Changes the user's edit - use it only when they asked. A mask's `group`, `precise`, `sky_mode` and `rasters` fields are READ-ONLY for you: develop_mask_add makes them (the model's selection and the Precise edges and sky choices the user makes in the Masks panel), so keep each as develop_get shows it when you send the list back, and never invent or change them. LENS CORRECTION (#604): the setting `lens_correction` (true or false) is the photo's own choice of whether its lens profile corrects distortion, dark corners and colour fringes (develop_get shows the effective value and the profile); null makes it follow the user's default again. It is in the geometry group.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"One photo within the collection (or use filenames)."},"filenames":{"type":"array","items":{"type":"string"},"description":"Several photos within the collection: the same settings on each, as one undoable step (or use filename)."},"settings":{"type":"object","description":"Develop settings by name (the list is filled in when tools are listed)."},"flatten":{"type":"string","description":"The id of one of the photo's masks to FLATTEN: its components are baked into ONE stored raster component (its selection at the picture's shape, 1024 px on the long side), as one undoable step, so a mask over the limit of 16 components fits. Use it with filename, instead of settings. A mask that reads the photo's colours (a brightness or colour range) cannot be flattened."},"copy_from":{"type":"string","description":"COPY AND PASTE: a photo whose settings go onto `filenames` (instead of settings). Which settings: `groups`."},"groups":{"type":"array","items":{"type":"string","enum":["light","colour","hsl","grading","detail","effects","art_filter","geometry","masks"]},"description":"With copy_from: the setting groups to carry. Default light, colour, hsl, grading, detail, effects, art_filter; geometry (the crop, straighten, turns, flips) and masks only when named."},"mode":{"type":"string","enum":["set","add"],"description":"\"set\" (default): put these values on each photo. \"add\": add these numbers to each photo's own values, clamped to each slider's range."}},"required":["collection_id"],"additionalProperties":false}"#,
};

const ROTATE_PARAMS: &str = r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos to turn."},"edit":{"type":"object","description":"Instead of paths: an edit whose turned geometry is answered; nothing is written."},"direction":{"type":"string","enum":["left","right"]},"actor":{"type":"string"}},"required":["direction"]}"#;

const ROTATE_AGENT: Agent = Agent {
    about: "Rotate photos 90 degrees left (anticlockwise) or right (clockwise), as the person sees each picture, whatever turn, flip, straighten or crop it already has; the crop turns with it. Each photo turns from its own current turn. ONE undoable step in the library history (history_undo, no scope). The photo's file is not touched. Changes the user's edit - use it only when they asked.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"One photo within the collection (or use filenames)."},"filenames":{"type":"array","items":{"type":"string"},"description":"Several photos within the collection, turned as one undoable step (or use filename)."},"direction":{"type":"string","enum":["left","right"]}},"required":["collection_id","direction"],"additionalProperties":false}"#,
};

const WB_EYEDROPPER_AGENT: Agent = Agent {
    about: "White balance eyedropper: set a photo's Temp and Tint from a spot that should be neutral (a white dress, a grey card, a wall). Pass `x` and `y`, the spot's position as LONG-EDGE PROPORTIONS of the full-size photo (the photo's LONG side is 1.0 and the short side its fraction: on a 3:2 landscape x runs 0 to 1 and y 0 to 0.666667, on a portrait the other way; from the top-left of the upright, uncropped photo; give 6 or more decimals for pixel-exact work); crop_get reports its box in them, and units_convert brings in other units. The spot is a small patch, read before any white balance; clipped and black pixels are ignored. The reply gives the Temp and Tint it set and the ones the photo had. Refused, with the reason, if the spot is too dark, clipped, or a strong colour rather than a grey or white (pick another spot). ONE undoable step in that photo's own Develop history (history_undo with collection_id + filename). Changes the user's edit - use it only when they asked. Other settings are untouched; if the photo is open in Develop, reopen it to see the change.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"filename":{"type":"string","description":"The photo within the collection."},"filenames":{"type":"array","items":{"type":"string"},"description":"The same as filename: a list of ONE photo."},"x":{"type":"number","description":"Across: a long-edge proportion (the photo's long side is 1.0), from the left (upright, uncropped photo; 6 or more decimals for pixel-exact work)."},"y":{"type":"number","description":"Down: a long-edge proportion (the same unit; a landscape's y runs 0 to its short-side fraction), from the top."}},"required":["collection_id","filename","x","y"],"additionalProperties":false}"#,
};

const CAPTION_AGENT: Agent = Agent {
    about: "Set, or clear, the caption of photos: a line of text about the photo (for example misty morning, a witch at the cauldron), kept in the catalog, found by photo_search, and written to the photo's Lightroom sidecar as its description. Pass `caption` (the text; null or an empty string clears it) and `filenames` (the photos of one collection). One undoable step in the library history for the whole call (history_undo, no scope). Changes the user's library - use it only when they asked for captions.",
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
    about: "Export photos as full-size JPEGs, each developed with its own edit, as a task (replies with its id at once; the files appear as it works). An HDR bracket goes out as ONE picture: its merge in Storylight, or else its middle exposure (the reply says so); naming exactly one of its files in filenames exports that file. Writes new files only: a name already taken gets the next free one, so nothing is overwritten, and a folder inside the photo library is refused. One undoable step in the library history (history_undo sends the files to the Recycle Bin, if they are still as written). Writes files on the user's disk - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"filter":{"description":"The app's Filter card value, as frame_list takes it: a string of flags to show (p picks, k kept, u undecided, r rejects) with an optional s for Shortlisted ('pk', 'ps', 'pkurs'; or 'all', 'picks'). An optional | part narrows by the shape the photo shows after crop and rotation: p portrait, l landscape, o other (square or nearly): 'pk|l'; none is every shape. Or {flags, shortlisted, orientation:['portrait','landscape','other']}. All the frames that pass it, in collection order."},"collection_id":{"type":"string","description":"The collection the photos are in (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos' filenames (frame_list)."},"out_dir":{"type":"string","description":"Absolute folder to write into (made if missing), outside the photo library. Default: the user's Export folder setting."},"long_edge":{"type":"integer","description":"The long edge in pixels; leave out for the original size."},"high_quality":{"type":"boolean","description":"Take the slower, better draw where it applies to a photo (photo_export_estimate says whether, and what it costs). Default false."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const PHOTO_EXPORT_ESTIMATE_AGENT: Agent = Agent {
    about: "Before exporting: does the High quality choice apply to this export (a camera raw at a size under full size), what does it do, and how long will the export take with it off and on. Changes nothing.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection the photos are in (a uuid from collection_list)."},"filenames":{"type":"array","items":{"type":"string"},"description":"The photos' filenames (frame_list)."},"long_edge":{"type":"integer","description":"The long edge in pixels; leave out for the original size."},"high_quality":{"type":"boolean","description":"The choice to estimate for; default the user's last choice."}},"required":["collection_id","filenames"],"additionalProperties":false}"#,
};

const COLORMIX_SHARES_AGENT: Agent = Agent {
    about: "How much of each Color Mixer colour (red, orange, yellow, green, aqua, blue, purple, magenta) the photo open in Develop has: each a share of the whole photo, 0 to 1, measured as the colour enters the mixer, so the mixer's own sliders do not change it. Greys count nothing. The photo in front; changes nothing.",
    params: r#"{"type":"object","properties":{},"additionalProperties":false}"#,
};

const COLLECTION_RENAME_AGENT: Agent = Agent {
    about: "Rename a collection (its display name; the folder keeps its name). One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"name":{"type":"string","description":"The new name."}},"required":["collection_id","name"],"additionalProperties":false}"#,
};

const COLLECTION_REMOVE_AGENT: Agent = Agent {
    about: "Remove a collection from the library: the catalog forgets it (it leaves every list and search). Its photos, flags, edits and stacks stay stored, and NO file or folder is touched or deleted; adding the folder again, or history_undo, brings it back whole. One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."}},"required":["collection_id"],"additionalProperties":false}"#,
};

const COLLECTION_STATUS_AGENT: Agent = Agent {
    about: "Set, or clear, a collection's status: one of the user's own named, coloured statuses (collection_list shows the list and each collection's; the defaults are Unprocessed, To post, Done and posted, and the user can rename, add and remove them in Settings). Pass `status` (a status's name, whatever the case; null or an empty string clears it). A collection has one status or none; it is kept in the catalog (not the Lightroom sidecar) and the app shows it as a colour on the collection's tile and a dropdown in its header. One undoable step in the library history (history_undo, no scope). Changes the user's library - use it only when they asked for it.",
    params: r#"{"type":"object","properties":{"collection_id":{"type":"string","description":"The collection's id from collection_list (a uuid)."},"status":{"type":["string","null"],"description":"The status's name from collection_list; null or an empty string clears it."}},"required":["collection_id","status"],"additionalProperties":false}"#,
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

const BACKGROUND_AGENT: Agent = Agent {
    about: "Set the app's background color (the person's `/bg`): `color` as #RRGGBB or #RGB is exactly what shows behind the photos in the Library, the other surfaces follow it, and it is remembered on this PC; null goes back to the app's own colors. A color too light to read the text on is refused. Changes how their app looks - use it only when they asked.",
    params: r##"{"type":"object","properties":{"color":{"type":["string","null"],"description":"#RRGGBB or #RGB; null: the app's own colors."}},"required":["color"],"additionalProperties":false}"##,
};

/// Every command. One row per thing the app can be told to do.
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "photo.flag.set",
        label: "Set flag",
        bindings: &[
            Binding { action: "pick", label: "Pick", keys: &["p"], params: r#"{"flag":"pick"}"# },
            Binding { action: "keep", label: "Keep", keys: &[], params: r#"{"flag":"keep"}"# }, // JW (store 370): K is "Keep and next" (the UI action keepNext); Keep alone has no key
            Binding { action: "reject", label: "Reject", keys: &["x"], params: r#"{"flag":"reject"}"# },
            Binding { action: "unflag", label: "Clear flag", keys: &["u"], params: r#"{"flag":null}"# },
        ],
        params: FLAG_PARAMS,
        enabled: always,
        run: |c| flag::run(c.cat, c.msg),
        mcp: Some(FLAG_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "photo.label.set",
        label: "Set color label",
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
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "label.name.set",
        label: "Name a color label",
        bindings: &[],
        params: r#"{"type":"object","properties":{"color":{"type":"string","enum":["red","yellow","green","blue","purple"],"description":"The label's colour: its slot, which keeps Lightroom's colour word."},"name":{"type":"string","description":"The label's new name, up to 40 characters, different from the other four (whatever the case)."},"actor":{"type":"string"}},"required":["color","name"]}"#,
        enabled: always,
        run: |c| label_name::run(c.msg),
        mcp: None,
        // HEAVY on the photos' drive: one rename re-dirties EVERY photo wearing the label (catalog set_label_name), so the sidecar writer rewrites
        // that many .xmp files at its next drain.
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "photo.caption.set",
        label: "Set caption",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"caption":{"type":["string","null"],"description":"The caption; null or empty clears it."},"actor":{"type":"string"}},"required":["paths","caption"]}"#,
        enabled: always,
        run: |c| caption::run(c.msg),
        mcp: Some(CAPTION_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "collection.add",
        label: "Add collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The folder's path."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection::add(c),
        mcp: Some(COLLECTION_ADD_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "collection.name.set",
        label: "Rename collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["path","name"]}"#,
        enabled: always,
        run: |c| collection::rename(c),
        mcp: Some(COLLECTION_RENAME_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "collection.remove",
        label: "Remove collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection::remove(c),
        mcp: Some(COLLECTION_REMOVE_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "photo.collection.set",
        label: "Move photos to a collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"from":{"type":"string","description":"The collection folder the photos are in."},"to":{"type":"string","description":"The collection folder to move them to (a folder that is not a collection yet is registered, as `name`). Leave it out, with a `name`, to move them into a NEW collection in the folder the import template chooses."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames."},"hidden":{"type":"array","items":{"type":"string"},"description":"Bare filenames a filter hides, which stay: a stack all of whose other photos move keeps its name in both places. Leave it out to move by stacks alone."},"name":{"type":"string"},"actor":{"type":"string"}},"required":["from","files"]}"#,
        enabled: always,
        run: |c| photo_collection::run(c),
        mcp: Some(PHOTO_COLLECTION_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "ingest.import.run", // the literal: the smoke scrape reads ids here (it is ingest_cmds::IMPORT_RUN)
        label: "Import photos",
        bindings: &[],
        params: r#"{"type":"object","properties":{"key":{"type":"string","description":"The group's key (its card event)."},"name":{"type":"string","description":"The event's name: the collection and the folder are named after it."},"start":{"type":"string"},"content_hash":{"type":"string"},"shots":{"type":"array","items":{"type":"object"},"description":"The card files to copy."},"dest":{"type":"string","description":"A folder chosen for this import."},"extra_copy":{"type":"boolean","description":"Make another copy into dest, without touching the import record or making a collection."},"force_verify":{"type":"boolean"},"rename":{"type":"string"},"auto_color":{"type":"boolean"},"auto_wb":{"type":"boolean"}},"required":["key"]}"#,
        enabled: always,
        run: |c| crate::ingest_cmds::import_run(c),
        mcp: None, // the agent face is #1077
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles, Store::Tasks], kept: Kept::Decision, undo: Undo::Not }, // a copy of new files: the card's originals are never touched, and an import stays out of the history
    },
    CommandSpec {
        id: "photo.export.run",
        label: "Export photos",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Full photo paths."},"out_dir":{"type":"string","description":"Absolute folder; default the Export folder setting."},"long_edge":{"type":"integer","description":"The long edge in pixels; leave out for the original size."},"high_quality":{"type":"boolean","description":"Take the slower, better draw where it applies (default false)."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: |c| photo_export::run(c),
        mcp: Some(PHOTO_EXPORT_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles, Store::Models, Store::Cache], writes: &[Store::Catalog, Store::PhotoFiles, Store::Cache, Store::Tasks], kept: Kept::Decision, undo: Undo::Undoable }, // records one library history step (photo_export::record), #1047
    },
    CommandSpec {
        id: "photo.export.estimate.get",
        label: "Estimate an export",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Full photo paths."},"long_edge":{"type":"integer","description":"The long edge in pixels; leave out for the original size."},"high_quality":{"type":"boolean"}},"required":["paths"]}"#,
        enabled: always,
        run: |c| photo_export::estimate(c).map(Run::Done),
        mcp: Some(PHOTO_EXPORT_ESTIMATE_AGENT),
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "develop.colormix.shares.get",
        label: "Colours in the photo",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: |_| crate::colormix::get().map(Run::Done),
        mcp: Some(COLORMIX_SHARES_AGENT),
        effects: Effects { reads: &[Store::Window, Store::PhotoFiles], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.remove.run",
        label: "Remove from Storylight",
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the photos."},"actor":{"type":"string"}},"required":["collection","files"]}"#,
        enabled: always,
        run: |c| photo_remove::run(c),
        mcp: None,
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "photo.removed.list",
        label: "Photos removed from Storylight",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: |c| photo_remove::list(c),
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "photo.restore.run",
        label: "Bring back removed photos",
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the removed photos."},"actor":{"type":"string"}},"required":["collection","files"]}"#,
        enabled: always,
        run: |c| photo_remove::bring_back(c),
        mcp: None,
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "photo.delete.run",
        label: "Delete from disk",
        bindings: &[],
        params: r#"{"type":"object","properties":{"collection":{"type":"string","description":"The collection's folder."},"files":{"type":"array","items":{"type":"string"},"description":"Bare filenames of the photos."},"expect":{"type":"array","items":{"type":"object"},"description":"Each file's size as the dialog showed it."},"paths":{"type":"array","items":{"type":"string"},"description":"The photos by their own paths, instead of collection and files (one folder)."}},"required":[]}"#,
        enabled: always,
        run: |c| photo_delete::run(c),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "photo.shortlist.set",
        label: "Shortlist",
        bindings: &[Binding { action: "shortlist", label: "Shortlist", keys: &["s"], params: "{}" }],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"on":{"type":"boolean","description":"true puts them on their collection's shortlist, false takes them off."},"actor":{"type":"string"}},"required":["paths","on"]}"#,
        enabled: always,
        run: |c| shortlist::run(c),
        mcp: Some(SHORTLIST_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "photo.score.set",
        label: "Score by hand",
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
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "photo.tag.set",
        label: "Set tags",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Photo paths."},"add":{"type":"array","items":{"type":"string"},"description":"Tags to give the photos."},"remove":{"type":"array","items":{"type":"string"},"description":"Tags to take away."},"clear":{"type":"array","items":{"type":"string"},"description":"Tags to put back to the analysis's own word."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: |c| tag::run(c),
        mcp: Some(TAG_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "stack.set",
        label: "Edit stack",
        bindings: &[],
        params: STACK_SET_PARAMS,
        enabled: always,
        run: |c| stack::handle(c.cat, c.msg, &crate::commands::read_stacks).map(Run::Done),
        mcp: Some(STACK_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "stack.name.set",
        label: "Name stack",
        bindings: &[],
        params: STACK_NAME_PARAMS,
        enabled: always,
        run: |c| name::run(c.msg),
        mcp: Some(NAME_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "stack.order.set",
        label: "Reorder",
        bindings: &[],
        params: STACK_ORDER_PARAMS,
        enabled: always,
        run: |c| order::run(c.msg),
        mcp: Some(ORDER_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "stack.reset",
        label: "Reset to drafts",
        bindings: &[],
        params: STACK_RESET_PARAMS,
        enabled: stack::reset_enabled,
        run: |c| stack::handle_reset(c.bus, c.cat, c.msg, &crate::commands::scan).map(Run::Done),
        mcp: Some(RESET_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "stack.cover.set",
        label: "Set collection cover",
        bindings: &[Binding { action: "cover", label: "Set as collection cover", keys: &["c"], params: "{}" }],
        params: COVER_PARAMS,
        enabled: always,
        run: |c| cover::run(c.msg),
        mcp: Some(COVER_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "collection.privacy.set",
        label: "Archive or mark a collection Sensitive",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"archived":{"type":"boolean"},"sensitive":{"type":"boolean"},"actor":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: |c| collection_privacy::run(c),
        mcp: None,
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "collection.status.set",
        label: "Set a collection's status",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"status":{"type":["integer","string","null"],"description":"A status's id or name; null clears it."},"actor":{"type":"string"}},"required":["path","status"]}"#,
        enabled: always,
        run: |c| collection_status::run(c),
        mcp: Some(COLLECTION_STATUS_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "collection.statuses.list",
        label: "The collection statuses",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: |c| collection_status::list(c),
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "collection.statuses.set",
        label: "Edit the collection statuses",
        bindings: &[],
        params: r#"{"type":"object","properties":{"edits":{"type":"array","description":"The whole list in its new order: each {id (null for a new status), name, color}."},"on_removed":{"type":["integer","null"],"description":"Where the collections of a removed status go: a status that stays, or null for none."}},"required":["edits"]}"#,
        enabled: always,
        run: |c| collection_status::set_list(c),
        mcp: None,
        // a setting, no history step: the list; a removed status moves its collections in the same transaction (#922)
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.set",
        label: "Develop edit",
        bindings: &[],
        params: DEVELOP_PARAMS,
        enabled: always,
        run: develop::run,
        mcp: Some(DEVELOP_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.rotate.run",
        label: "Rotate",
        bindings: &[],
        params: ROTATE_PARAMS,
        enabled: always,
        run: develop::rotate,
        mcp: Some(ROTATE_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.wb.eyedropper.run",
        label: "White balance from a spot",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"x":{"type":"number","description":"Across, 0 to 1 of the developed frame."},"y":{"type":"number","description":"Down, 0 to 1."},"actor":{"type":"string"}},"required":["path","x","y"]}"#,
        enabled: always,
        run: develop::wb_eyedropper_run,
        mcp: Some(WB_EYEDROPPER_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.auto.run",
        label: "Auto",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos."},"pooled":{"type":"boolean","description":"Give every photo the same values (a stack): the middle photo's."},"strength":{"type":"number","description":"0 to 100: the percent of Auto's proposal to put on the sliders (100 when left out). The whole proposal is kept, so it can be raised later."},"dry_run":{"type":"boolean","description":"Report the values per photo, write nothing."},"parts":{"type":"object","description":"Which parts of Auto to run: { exposure, tone, colour } of booleans, each on when left out. Tone is Contrast, Highlights, Shadows, Whites and Blacks; Colour is Vibrance and Saturation. A part that is off leaves its sliders exactly as they are. `texture` is its own switch.","properties":{"exposure":{"type":"boolean"},"tone":{"type":"boolean"},"colour":{"type":"boolean"}}},"texture":{"type":"boolean","description":"Also put an Auto Texture mask on each photo (default off)."},"source":{"type":"string","description":"Where Auto was asked from, for the record: button, drawer, utilities or tool (the default is button, or tool when Claude asks)."},"actor":{"type":"string"}},"required":["paths"]}"#,
        enabled: always,
        run: auto::run,
        mcp: Some(AUTO_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "auto.runs.list",
        label: "Stored Auto runs",
        bindings: &[],
        params: r#"{"type":"object","properties":{"limit":{"type":"integer","description":"How many of the newest runs to list (default 50, at most 1000; 0 gives the count alone)."},"path":{"type":"string","description":"Only this photo's runs."}}}"#,
        enabled: always,
        run: auto::runs_list,
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    // The photos of a folder, read without stacking (#1044 step 2): answers at once, the folder is read off the command lane and arrives as `library/listing`.
    CommandSpec {
        id: "library.listing.get",
        label: "List a folder's photos",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."}},"required":["path"]}"#,
        enabled: always,
        run: listing::get,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "flight.timeline.get",
        label: "Live timeline data",
        bindings: &[],
        params: r#"{"type":"object","properties":{"seconds":{"type":"number","description":"How far back to read (default 30, at most 120)."},"after_us":{"type":"integer","description":"Only what ended or happened after this moment of the recorder's clock (the last answer's now_us)."}}}"#,
        enabled: always,
        run: timeline::get,
        mcp: None,
        effects: Effects { reads: &[Store::Logs], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "auto.runs.remove",
        label: "Delete stored Auto runs",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: auto::runs_remove,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.auto.strength.set",
        label: "Auto strength",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"The photos; each must have an Auto proposal."},"strength":{"type":"number","description":"0 to 100: the percent of Auto's proposal to put on the eight sliders."},"actor":{"type":"string"},"seq":{"type":"string"}},"required":["paths","strength"]}"#,
        enabled: always,
        run: auto::strength,
        mcp: None,
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "models.list",
        label: "List models",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: models::list,
        mcp: Some(MODELS_LIST_AGENT),
        effects: Effects { reads: &[Store::Models], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "problem.report.run",
        label: "Save a problem report",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"Where to save the report: a new .zip file in a folder outside your photos. Leave it out to only see what the report would hold (nothing is written)."}}}"#,
        enabled: always,
        // OFF the lane: it reads the logs and writes one file. Reads the settings (the catalog) and the logs; writes a file outside the catalog and the photos. Nothing is sent.
        run: super::problem_report::save,
        mcp: Some(PROBLEM_REPORT_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::Logs], writes: &[Store::Outside], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.load.check.run",
        label: "Check how a photo loads",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"A JPEG, TIFF or PNG photo."}},"required":["path"]}"#,
        enabled: always,
        // OFF the lane: it decodes the photo and waits for graphics devices of its own. Writes log lines only (#1158).
        run: super::load_check::run,
        mcp: None,
        effects: Effects { reads: &[Store::PhotoFiles], writes: &[Store::Logs], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "update.notice.get",
        label: "Read the update notice",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: super::update_check::get,
        mcp: Some(UPDATE_GET_AGENT),
        effects: Effects { reads: &[], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "update.notice.close",
        label: "Not now (update notice)",
        bindings: &[],
        params: r#"{"type":"object","properties":{"version":{"type":"string","description":"The version the notice names."}},"required":["version"]}"#,
        enabled: always,
        run: super::update_check::not_now,
        mcp: Some(UPDATE_CLOSE_AGENT),
        effects: Effects { reads: &[], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "models.download.run",
        label: "Download model",
        bindings: &[],
        params: MODELS_DOWNLOAD_PARAMS,
        enabled: always,
        run: models::download,
        mcp: Some(MODELS_DOWNLOAD_AGENT),
        effects: Effects { reads: &[], writes: &[Store::Models, Store::Tasks], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.hue.get",
        label: "Read a hue",
        bindings: &[],
        params: HUE_GET_PARAMS,
        enabled: always,
        run: develop::hue_get_run,
        mcp: Some(HUE_GET_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.mask.add",
        label: "Add AI mask",
        bindings: &[],
        params: MASK_ADD_PARAMS,
        enabled: always,
        run: mask::add,
        mcp: Some(MASK_ADD_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.backdrop.smooth.run",
        label: "Smooth backdrop",
        bindings: &[],
        params: BACKDROP_SMOOTH_PARAMS,
        enabled: always,
        run: backdrop::run,
        mcp: Some(BACKDROP_SMOOTH_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        // #913 slice 3a: records the photo's spots; not offered to Claude (`mcp: None`) until the fills are drawn, or it would say done and show nothing.
        id: "develop.remove.run",
        label: "Remove spots",
        bindings: &[],
        params: REMOVE_PARAMS,
        enabled: always,
        run: crate::commands::remove::run,
        mcp: Some(REMOVE_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.mask.sky.set",
        label: "Sky mask choices",
        bindings: &[],
        params: MASK_SKY_PARAMS,
        enabled: always,
        run: mask::sky,
        mcp: Some(MASK_SKY_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.vibe.set",
        label: "Copy vibe",
        bindings: &[],
        params: VIBE_SAVE_PARAMS,
        enabled: always,
        run: vibe::save,
        mcp: Some(VIBE_SAVE_AGENT),
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.artfilter.run",
        label: "Apply art filter",
        bindings: &[],
        params: ART_FILTER_PARAMS,
        enabled: always,
        run: art_filter::run,
        mcp: Some(ART_FILTER_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.artfilter.list",
        label: "List art filters",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: art_filter::list,
        mcp: Some(ART_FILTER_LIST_AGENT),
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "develop.vibe.run",
        label: "Apply vibe",
        bindings: &[],
        params: VIBE_APPLY_PARAMS,
        enabled: always,
        run: vibe::apply,
        mcp: Some(VIBE_APPLY_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.look.run",
        label: "Match look",
        bindings: &[],
        params: LOOK_MATCH_PARAMS,
        enabled: always,
        run: look_match::run,
        mcp: Some(LOOK_MATCH_AGENT),
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.wb.match.run",
        label: "Match white balance",
        bindings: &[],
        params: WB_MATCH_PARAMS,
        enabled: always,
        run: wb_match::run,
        mcp: Some(WB_MATCH_AGENT), // reached by command_run for now; its named tool and the agents' unit for places come with #1093
        effects: Effects::EDIT_STEP,
    },
    CommandSpec {
        id: "develop.vibe.list",
        label: "List vibes",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: vibe::list,
        mcp: Some(VIBE_LIST_AGENT),
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "develop.vibe.remove",
        label: "Delete vibe",
        bindings: &[],
        params: VIBE_NAME_PARAMS,
        enabled: always,
        run: vibe::delete,
        mcp: Some(VIBE_REMOVE_AGENT),
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "settings.open",
        label: "Open Settings",
        bindings: &[Binding { action: "openSettings", label: "Open Settings", keys: &["ctrl+,"], params: "{}" }],
        params: r#"{"type":"object","properties":{"section":{"type":"string","description":"The section to show (import, organize, culling, develop, export, keyboard, integrations, advanced)."}}}"#,
        enabled: always,
        // the Settings tab is a screen: the command asks the screen to show it, at the section named if any
        run: |c| {
            crate::bus_bridge::publish("settings.requested", json!({ "section": c.msg.payload.get("section").cloned().unwrap_or(Value::Null) }));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: "diag.freeze.add",
        label: "Mark a freeze in the log",
        bindings: &[Binding { action: "markFreeze", label: "Mark a freeze in the log", keys: &["ctrl+shift+f12"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // what is on screen is the page's to say (#1099): the command asks it to write the mark; it does so in developer mode only
        run: |_| {
            crate::bus_bridge::publish("diag.freeze.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects { reads: &[], writes: &[Store::Logs], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "trace.run",
        label: "Write a trace now",
        bindings: &[],
        params: r#"{"type":"object","properties":{"reveal":{"type":"boolean"}}}"#,
        enabled: always,
        // the flight recorder (#763) runs in every build: this writes the last 30 s of what ran, shows the file (unless `reveal` is false: the
        // Efficiency tab has its own Show file button), and says its name
        run: |c| {
            let path = crate::flight_trace::write_now()?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if super::reveal_wanted(&c.msg.payload) {
                let _ = crate::ingest_cmds::ingest_reveal(path.to_string_lossy().into_owned());
            }
            Ok(Run::Done(json!({ "path": path.to_string_lossy(), "name": name })))
        },
        mcp: None,
        effects: Effects { reads: &[Store::Logs], writes: &[Store::Logs], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.copy.open",
        label: "Copy settings",
        bindings: &[Binding { action: "copySettings", label: "Copy settings", keys: &["ctrl+shift+c"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the copied settings live on the screen (what the sliders show): the command asks the screen to open its card
        run: |_| {
            crate::bus_bridge::publish("develop.copy.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: "develop.crop.toggle",
        label: "Crop tool",
        bindings: &[Binding { action: "crop", label: "Crop tool", keys: &["r"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the crop tool is the screen's: the command asks the Develop screen to open or close it
        run: |_| {
            crate::bus_bridge::publish("develop.crop.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: "develop.before.toggle",
        label: "Show before / Show after",
        bindings: &[Binding { action: "developBefore", label: "Show before / Show after", keys: &["\\"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the whole-photo Before is the screen's own view state (#1092): the command asks the Develop screen to flip it
        run: |_| {
            crate::bus_bridge::publish("develop.before.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: "develop.eyedropper.toggle",
        label: "White balance eyedropper",
        bindings: &[Binding { action: "eyedropper", label: "White balance eyedropper", keys: &["i"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // the eyedropper waits for a click on the photo: the command asks the Develop screen to arm or disarm it
        run: |_| {
            crate::bus_bridge::publish("develop.eyedropper.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: "develop.paste.run",
        label: "Paste settings",
        bindings: &[Binding { action: "pasteSettings", label: "Paste settings", keys: &["ctrl+shift+v"], params: "{}" }],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        // paste what was copied onto the photo open in Develop, or the stacks or photos selected (Claude: develop_set with copy_from)
        run: |_| {
            crate::bus_bridge::publish("develop.paste.requested", json!({}));
            Ok(Run::Done(json!({ "requested": true })))
        },
        mcp: None,
        effects: Effects::WINDOW_ONLY,
    },
    CommandSpec {
        id: crate::ui_writes::KEYMAP_SET,
        label: "Save the key bindings",
        bindings: &[],
        params: r#"{"type":"object","properties":{"json":{"type":"string","description":"The key bindings, as the page keeps them (JSON text)."}},"required":["json"]}"#,
        enabled: always,
        run: |c| crate::ui_writes::keymap_set(c.cat, c.msg).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: crate::ui_writes::INGEST_SETTINGS_SET,
        label: "Save the settings",
        bindings: &[],
        params: r#"{"type":"object","properties":{"settings":{"type":"object","description":"The settings. A value that is out of range is refused by field name and the settings in force stay."}},"required":["settings"]}"#,
        enabled: always,
        // runs OFF the command lane like stack.reset: it checks the folders (disk reads, an offline drive can take the OS timeout), then sends the lane the write
        // (ingest.settings.write); a new library root is walked in the background (a task)
        run: |c| crate::ui_writes::ingest_settings_set(c.cat, c.bus, c.msg).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::Tasks], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: crate::ui_writes::INGEST_NAME_SET,
        label: "Name an event",
        bindings: &[],
        params: r#"{"type":"object","properties":{"key":{"type":"string","description":"The event's key."},"name":{"type":"string","description":"Its name; empty clears it."}},"required":["key","name"]}"#,
        enabled: always,
        run: |c| crate::ui_writes::ingest_name_set(c.cat, c.msg).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "collection.lock.set",
        label: "Lock a collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"token":{"type":"string","description":"The one-use token the lock step answered."}},"required":["path","token"]}"#,
        enabled: always,
        run: |c| crate::privacy::lock_set_run(c.cat, c.msg).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog, Store::Window], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "collection.lock.remove",
        label: "Take the lock off a collection",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The collection's folder."},"token":{"type":"string","description":"The one-use token the unlock step answered."}},"required":["path","token"]}"#,
        enabled: always,
        run: |c| crate::privacy::lock_remove_run(c.cat, c.msg).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog, Store::Window], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.mask.flatten.run",
        label: "Flatten a mask",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."},"masks":{"type":"array","description":"The photo's masks as the Develop screen has them."},"id":{"type":"string","description":"The mask to bake into one raster."},"aspect":{"type":"number","description":"The picture's width over its height (oriented, uncropped)."}},"required":["path","masks","id"]}"#,
        enabled: always,
        run: |c| mask::flatten_row(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "catalog.damage.close",
        label: "Dismiss the damaged catalog notice",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: |c| super::saves::damage_dismiss(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "library.verify.remove",
        label: "Dismiss a failed-copy badge",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"The photo."}},"required":["path"]}"#,
        enabled: always,
        run: |c| super::saves::verify_dismiss(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "dev.settings.set",
        label: "Save the dev settings",
        bindings: &[],
        params: r#"{"type":"object","properties":{"settings":{"type":"object","description":"Dev mode's settings."}},"required":["settings"]}"#,
        enabled: always,
        // OFF the command lane: it looks the repository up (git) and writes the dev store's file; the catalog write goes to the lane as one step
        run: |c| super::saves::dev_settings_save(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::Logs], writes: &[Store::Catalog, Store::Logs], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "app.link.open",
        label: "Open a page in the browser",
        bindings: &[],
        params: r#"{"type":"object","properties":{"url":{"type":"string","description":"One of the pages the app lists (an exact https address)."}},"required":["url"]}"#,
        enabled: always,
        // OFF the lane: it starts a process. Effects none: nothing of the catalog, the photos or the settings is read or changed.
        run: |c| super::saves::link_open(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "app.background.set",
        label: "Set the background colour",
        bindings: &[],
        params: r##"{"type":"object","properties":{"color":{"type":["string","null"],"description":"#RRGGBB or #RGB: what shows behind the photos in the Library; the other surfaces follow. null: the app's own colours. A colour too light to read the text on is refused."}},"required":["color"]}"##,
        enabled: always,
        run: |c| crate::commands::saves::background_set(c.cat, &c.msg.payload).map(Run::Done),
        mcp: Some(BACKGROUND_AGENT),
        effects: Effects { reads: &[Store::Catalog], writes: &[Store::Catalog, Store::Window], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "describe.words.set",
        label: "Save the tag words",
        bindings: &[],
        params: r#"{"type":"object","properties":{"words":{"type":"array","description":"The tag-word list, each {word, cut, phrases}."}},"required":["words"]}"#,
        enabled: always,
        // OFF the command lane: it checks the model's files, then sends the lane the catalog write (`describe.words.write`); the tags are written again in a background task.
        // Undo::Not: a library undo must never revert the words (FPA 4316); Reset to the defaults is the way back.
        run: |c| super::saves::describe_words_set(c).map(Run::Done),
        mcp: None,
        effects: Effects { reads: &[Store::Models], writes: &[Store::Logs, Store::Tasks, Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "history.undo",
        label: "Undo",
        bindings: &[],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, false).map(Run::Done),
        mcp: Some(UNDO_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "history.redo",
        label: "Redo",
        bindings: &[],
        params: HISTORY_PARAMS,
        enabled: always,
        run: |c| history::handle(c.cat, c.msg, true).map(Run::Done),
        mcp: Some(REDO_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "library.sync.run",
        label: "Synchronize",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string","description":"One listed folder to synchronize; none: every listed folder."}}}"#,
        enabled: sync::enabled,
        run: sync::run,
        mcp: Some(SYNC_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::Tasks], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.merge.run",
        label: "HDR merge",
        bindings: &[],
        params: HDR_MERGE_PARAMS,
        enabled: hdr::enabled,
        run: hdr::run,
        mcp: Some(HDR_MERGE_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog, Store::PhotoFiles, Store::Cache, Store::Tasks], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "hdr.preview.run",
        label: "HDR merge preview",
        bindings: &[],
        params: HDR_MERGE_PARAMS,
        enabled: always,
        run: hdr::preview_run,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Cache, Store::Tasks], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.merge.get",
        label: "HDR merge result",
        bindings: &[],
        params: r#"{"type":"object","properties":{"by":{"type":"string","description":"The id hdr.merge.run answered with."}},"required":["by"]}"#,
        enabled: always,
        run: |c| hdr::get(c.msg),
        mcp: None,
        effects: Effects { reads: &[Store::Cache], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.output.render",
        label: "Make an HDR merge's picture again under its choices",
        bindings: &[],
        params: HDR_MOSAIC_PARAMS,
        enabled: always,
        run: hdr::render,
        mcp: Some(HDR_RENDER_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles, Store::Cache], writes: &[Store::PhotoFiles, Store::Cache, Store::Tasks], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.mosaic.open",
        label: "Open an HDR merge's Draft",
        bindings: &[],
        params: HDR_FIND_PARAMS,
        enabled: always,
        run: hdr_mosaic::open,
        mcp: Some(HDR_OPEN_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles, Store::Cache], writes: &[Store::Cache, Store::Tasks], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.mosaic.get",
        label: "HDR merge's regions",
        bindings: &[],
        params: HDR_FIND_PARAMS,
        enabled: always,
        run: hdr_mosaic::get,
        mcp: Some(HDR_MOSAIC_AGENT),
        effects: Effects { reads: &[Store::Catalog, Store::Cache], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.mosaic.render",
        label: "Render an HDR merge's Draft",
        bindings: &[],
        params: r#"{"type":"object","properties":{"merge":{"type":"string","description":"The merge's id."},"selected":{"type":"integer","description":"A region to outline."}},"required":["merge"]}"#,
        enabled: always,
        run: hdr_mosaic::render,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::Cache], writes: &[Store::Cache], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "hdr.region.set",
        label: "HDR region",
        bindings: &[],
        params: HDR_REGION_PARAMS,
        enabled: always,
        run: |c| hdr_region::run(c.msg),
        mcp: Some(HDR_REGION_AGENT),
        effects: Effects::CATALOG_STEP,
    },
    CommandSpec {
        id: "task.cancel",
        label: "Cancel task",
        bindings: &[],
        params: TASK_CANCEL_PARAMS,
        enabled: always,
        run: |c| {
            let id = c.msg.payload.get("task").and_then(Value::as_u64).ok_or("task (the task's id) is required")?;
            if crate::commands::actor_of(&c.msg.payload) == Actor::Assistant && !crate::tasks::started_by_assistant(id) {
                return Err(format!("Task {id} was not started by Claude; only the user can cancel it."));
            }
            Ok(Run::Done(json!({ "cancelled": crate::tasks::cancel(id) })))
        },
        mcp: Some(TASK_CANCEL_AGENT),
        effects: Effects { reads: &[Store::Tasks], writes: &[Store::Tasks], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.caption.get",
        label: "A photo's caption",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: queries::caption_get,
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "photo.tags.list",
        label: "Tags of photos",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}}},"required":["paths"]}"#,
        enabled: always,
        run: queries::tags_list,
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "photo.path.shown.get",
        label: "Paths as the platform writes them",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}}},"required":["paths"]}"#,
        enabled: always,
        run: queries::path_shown_get,
        mcp: None,
        effects: Effects { reads: &[], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "import.template.example.get",
        label: "Example import folder",
        bindings: &[],
        params: r#"{"type":"object","properties":{"template":{"type":"string"},"root":{"type":"string"}},"required":["template","root"]}"#,
        enabled: always,
        run: queries::template_preview_get,
        mcp: None,
        effects: Effects { reads: &[], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "tag.vocabulary.list",
        label: "Tag words",
        bindings: &[],
        params: r#"{"type":"object","properties":{}}"#,
        enabled: always,
        run: queries::vocabulary_list,
        mcp: None,
        effects: Effects { reads: &[], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "crop.hints.get",
        label: "Where the eyes and faces are",
        bindings: &[],
        params: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}}},"required":["paths"]}"#,
        enabled: always,
        run: queries::crop_hints_get,
        mcp: None,
        effects: Effects { reads: &[Store::Cache], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.edit.get",
        label: "A photo's stored edit",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: queries::edit_get,
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "photo.shot.get",
        label: "How a shot was taken",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: queries::shot_get,
        mcp: None,
        effects: Effects { reads: &[Store::PhotoFiles], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.pending.list",
        label: "What is still to do for a photo",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
        enabled: always,
        run: queries::pending_list,
        mcp: None,
        effects: Effects { reads: &[Store::Tasks], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.export.clashes.get",
        label: "Export names already taken",
        bindings: &[],
        params: r#"{"type":"object","properties":{"dir":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}}},"required":["dir","paths"]}"#,
        enabled: always,
        run: queries::export_clashes_get,
        mcp: None,
        effects: Effects { reads: &[Store::PhotoFiles, Store::Catalog], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "photo.export.items.get",
        label: "What an export writes",
        bindings: &[],
        params: r#"{"type":"object","properties":{"lists":{"type":"object","additionalProperties":{"type":"array","items":{"type":"string"}}}},"required":["lists"]}"#,
        enabled: always,
        run: queries::export_items_get,
        mcp: None,
        effects: Effects { reads: &[Store::PhotoFiles, Store::Catalog], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "develop.wb.eyedropper.get",
        label: "White balance of a spot",
        bindings: &[],
        params: r#"{"type":"object","properties":{"path":{"type":"string"},"x":{"type":"number"},"y":{"type":"number"}},"required":["path","x","y"]}"#,
        enabled: always,
        run: queries::wb_eyedropper_get,
        mcp: None,
        effects: Effects { reads: &[Store::Window], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
    CommandSpec {
        id: "ingest.event.merge.run",
        label: "Merge events",
        bindings: &[],
        params: r#"{"type":"object","properties":{"root":{"type":"string","description":"The card."},"volume_id":{"type":"string"},"keys":{"type":"array","items":{"type":"string"},"description":"The events to merge."}},"required":["root","volume_id","keys"]}"#,
        enabled: always,
        run: event_edits::merge_run,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "ingest.event.split.run",
        label: "Split an event",
        bindings: &[],
        params: r#"{"type":"object","properties":{"root":{"type":"string","description":"The card."},"volume_id":{"type":"string"},"key":{"type":"string"},"filename":{"type":"string","description":"The first frame of the new event."}},"required":["root","volume_id","key","filename"]}"#,
        enabled: always,
        run: event_edits::split_run,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "ingest.card.delete.run", // the scrape that checks the page's topics reads this literal; card_delete::ID is the same string (a test pins it)
        label: "Delete the copied photos from the card",
        bindings: &[],
        params: r#"{"type":"object","properties":{"key":{"type":"string","description":"The event (its import record)."},"shots":{"type":"array","description":"The card files of the event."},"partial":{"type":"boolean","description":"The person's word that an import not verified as a whole may still delete the files that have an identical copy."}},"required":["key","shots"]}"#,
        enabled: always,
        run: super::card_delete::run,
        mcp: None,
        effects: Effects { reads: &[Store::PhotoFiles, Store::Catalog], writes: &[Store::PhotoFiles], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "ingest.event.step.get",
        label: "The newest Import step for a card",
        bindings: &[],
        params: r#"{"type":"object","properties":{"volume_id":{"type":"string","description":"The card or folder."},"redo":{"type":"boolean"}},"required":["volume_id"]}"#,
        enabled: always,
        run: event_edits::step_get,
        mcp: None,
        effects: Effects::CATALOG_QUERY,
    },
    CommandSpec {
        id: "ingest.event.edits.reset",
        label: "Reset an event",
        bindings: &[],
        params: r#"{"type":"object","properties":{"root":{"type":"string","description":"The card."},"volume_id":{"type":"string"},"key":{"type":"string"}},"required":["root","volume_id","key"]}"#,
        enabled: always,
        run: event_edits::edits_reset,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Undoable },
    },
    CommandSpec {
        id: "ingest.event.folder.set",
        label: "Point an import at its moved folder",
        bindings: &[],
        params: r#"{"type":"object","properties":{"key":{"type":"string"},"new_path":{"type":"string"}},"required":["key","new_path"]}"#,
        enabled: always,
        run: event_edits::folder_set,
        mcp: None,
        effects: Effects { reads: &[Store::Catalog, Store::PhotoFiles], writes: &[Store::Catalog], kept: Kept::Decision, undo: Undo::Not },
    },
    CommandSpec {
        id: "camera.profiles.list",
        label: "Colour profiles of a camera",
        bindings: &[],
        params: r#"{"type":"object","properties":{"model":{"type":"string"}},"required":["model"]}"#,
        enabled: always,
        run: queries::profiles_list,
        mcp: None,
        effects: Effects { reads: &[Store::Cache], writes: &[], kept: Kept::Recomputable, undo: Undo::Not },
    },
];

/// The row for an id.
pub fn find(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.id == id)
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

/// The commands that run OFF the lane, each on its own thread (its requests in the order sent): they read the disk or take seconds, and a read never runs on the
/// lane (#1048): the gold dot's `photo.pending.list` reads the photo's stored record. Each sends the lane the quick steps that write the catalog.
pub const OFF_LANE: &[&str] = &[
    // the card delete reads every card file and its copy (minutes): the person's own row, on its own thread (#1048 step 6)
    super::card_delete::ID,
    "stack.reset", crate::ui_writes::INGEST_SETTINGS_SET, "dev.settings.set", "describe.words.set", "app.link.open", "develop.mask.flatten.run", "photo.pending.list",    // the page's reads (#1048 4a): each on its own thread, so a read never waits behind a write and a slow one (a raw's header, the white-balance spot) holds nothing
    "photo.caption.get", "photo.tags.list", "photo.path.shown.get", "import.template.example.get", "tag.vocabulary.list", "crop.hints.get", "develop.edit.get", "photo.shot.get", "camera.profiles.list",
    "photo.export.clashes.get", "photo.export.items.get", "develop.wb.eyedropper.get", "collection.statuses.list",
    // #1025: Auto on up to 3 photos reads them (a second or more) on its own thread and sends the lane one apply step
    "develop.auto.run", "develop.look.run", "develop.vibe.run", "develop.wb.match.run",
    // the Import screen's choices (#1048 4d): they scan the card or check a folder, so they run off the lane and send it the write as one step
    "ingest.event.merge.run", "ingest.event.split.run", "ingest.event.edits.reset", "ingest.event.folder.set",
    // the export: the folder and room checks read the disk (#1048 4c)
    "photo.export.run",
    // the Color Mixer's shares are one read of the render thread, waited for here and not on the lane (#1081)
    "develop.colormix.shares.get",
    // the problem report reads the logs and writes one file (#1089)
    "problem.report.run",
    "photo.load.check.run",
    // the Import screen's own Ctrl+Z asks which step is its card's (#1057)
    "ingest.event.step.get",
    // the import (#1074): the room on the volume and the folder are disk work; it sends the lane its writes as one step (IMPORT_BEGIN)
    crate::ingest_cmds::IMPORT_RUN,
];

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
    let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).filter(|id| !OFF_LANE.contains(id)).collect();
    // `develop.set` carries both the gesture and the page's debounced save (`step: false`, #1074): one row, so the two are served
    // in the order the page sent them (#1048: on two lanes a gesture queued behind a slow row was stored over a newer save). So are the other saves of what the
    // person chose (`keymap.set`, `ingest.settings.set`, `ingest.name.set`).
    ids.extend([stack::RESET_BEGIN, stack::RESET_FINISH, hdr::FINISH, crate::ui_writes::INGEST_SETTINGS_WRITE, super::saves::DEV_SETTINGS_WRITE, super::saves::DESCRIBE_WORDS_WRITE, mask::WRITE, super::event_edits::EDITS_WRITE, super::event_edits::RELINK_WRITE, super::photo_export::REMEMBER, crate::ingest_cmds::IMPORT_BEGIN]);
    super::remember_arc(&cat);
    hdr::init(cat.clone());
    photo_export::init(cat.clone());
    sync::init(cat.clone());
    crate::exif_queue::init(cat.clone());
    crate::exif_queue::seed_from_catalog(); // #724: collections nobody opens still get their camera info
    crate::tag_index::init(cat.clone());
    let lane_cat = cat.clone();
    let mut receivers = bus.receive_lane(&ids, move |m| match m.topic.as_str() {
        stack::RESET_BEGIN => stack::reset_begin(&lane_cat, m),
        stack::RESET_FINISH => stack::reset_finish(&lane_cat, m),
        hdr::FINISH => hdr::finish(&lane_cat, m),
        crate::ui_writes::INGEST_SETTINGS_WRITE => crate::ui_writes::ingest_settings_write(&lane_cat, m),
        super::saves::DEV_SETTINGS_WRITE => super::saves::dev_settings_write(&lane_cat, m),
        super::saves::DESCRIBE_WORDS_WRITE => super::saves::describe_words_write(&lane_cat, m),
        mask::WRITE => mask::write(&lane_cat, m),
        super::event_edits::EDITS_WRITE => super::event_edits::edits_write(&lane_cat, m),
        super::event_edits::RELINK_WRITE => super::event_edits::relink_write(&lane_cat, m),
        super::photo_export::REMEMBER => super::photo_export::remember(&lane_cat, m),
        crate::ingest_cmds::IMPORT_BEGIN => crate::ingest_cmds::import_begin(&lane_cat, m),
        topic => match find(topic) {
            Some(spec) => execute(spec, &lane_cat, bus, m),
            None => Err(format!("{topic} is not a command")),
        },
    });
    receivers.push(crate::stacking::init(bus, cat.clone()));
    for id in OFF_LANE {
        let spec = find(id).unwrap_or_else(|| panic!("{id} is a command"));
        let off_cat = cat.clone();
        receivers.push(bus.receive(spec.id, move |m| execute(spec, &off_cat, bus, m)));
    }
    receivers
}


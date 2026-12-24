//! `hdr.merge.run` — merge one exposure bracket into a float DNG next to its sources, as a task
//! the user can cancel (docs/design/hdr-merge-plan.md WP4 4b, #588).
//!
//! Request payload: `{ "collection": <path>, "bracket": <bracket id>, "files": [<path>..],
//! "base": <path>, "actor"?: "user" }`. The reply is `{ "task": <id> }` at once; the merge runs
//! as the task (an Action: the user is waiting, so the health throttle never holds it), and the
//! screen follows `task/progress` and `task/done` (or `task/error` with the detail `cancelled`),
//! whose detail is the new file's path. Cancel it with `task.cancel`.
//!
//! The merge works in memory and writes the DNG only when it has finished, so a cancelled or
//! failed merge leaves nothing behind. When it has written the file the job registers it in
//! the collection (the collection scan finds a new file like any other), and one step on the
//! command lane ([`FINISH`], which is not a command: the same shape as `stack.reset`'s steps)
//! puts it in the stack the bracket's Base is in and records ONE library history entry,
//! "HDR merge" (the stack's `stack.*` facts are the proof for any screen showing it). A Base that
//! is in no stack records no entry, so that merge cannot be undone: its file stays.
//!
//! One merge at a time: three frames of 45 MP are about a gigabyte, and a second request while
//! one runs is refused.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Op, StackSnap};
use storylight_pipeline::hdr::{self, Src};
use storylight_pipeline::hdr_regions;
use storylight_pipeline::CancelFlag;

use super::{history, stack};
use crate::commands::Run;
use crate::tasks;

pub const TOPIC: &str = "hdr.merge.run";
/// The quick step that follows the merge, on the command lane (not a command).
pub const FINISH: &str = "hdr.merge.finish";
/// Make the saved picture again under the regions' choices (#626 4c): `hdr.output.render { merge }`.
pub const RENDER: &str = "hdr.output.render";

/// How long the job waits for its turn on the lane after the merge: the step is quick, but a
/// long command may be ahead of it.
const LANE_TURN: std::time::Duration = std::time::Duration::from_secs(300);

/// A merge is running (see the module doc).
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The catalog the job needs after the request has been answered (it registers the new file),
/// handed over once at startup by `commands::init_on`.
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

/// What the request asks for, parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub collection: String,
    pub bracket: String,
    pub files: Vec<PathBuf>,
    pub base: PathBuf,
    pub actor: Actor,
}

pub fn parse(payload: &Value) -> Result<Request, String> {
    let text = |k: &str| payload.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(format!("{k} is required"));
    let files: Vec<PathBuf> = payload
        .get("files")
        .and_then(Value::as_array)
        .ok_or("files is required")?
        .iter()
        .filter_map(|v| v.as_str().map(PathBuf::from))
        .collect();
    let base = PathBuf::from(text("base")?);
    if files.len() < 2 {
        return Err("a merge needs at least two frames".into());
    }
    if !files.iter().any(|f| same_file(f, &base)) {
        return Err("base is not one of the files".into());
    }
    Ok(Request {
        collection: text("collection")?.to_string(),
        bracket: text("bracket")?.to_string(),
        files,
        base,
        actor: super::actor_of(payload),
    })
}

pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    pathkey::canon(&a.to_string_lossy()) == pathkey::canon(&b.to_string_lossy())
}

/// Refuse a second merge while one runs.
pub fn enabled(_: &crate::commands::Ctx) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        Err("A merge is already running".into())
    } else {
        Ok(())
    }
}

/// Check the request against the catalog's own bracket detection, so the screen cannot ask for
/// anything the library does not call a mergeable raw of that bracket: every file is a Base or
/// Wing of `bracket`, and `base` is the Base.
pub fn check(req: &Request, tags: &std::collections::BTreeMap<String, storylight_library::brackets::BracketTag>) -> Result<(), String> {
    use storylight_library::brackets::Role;
    for f in &req.files {
        let key = pathkey::canon(&f.to_string_lossy());
        let tag = tags.get(&key).ok_or_else(|| format!("{} is not in a bracket", f.display()))?;
        if tag.id != req.bracket {
            return Err(format!("{} is in another bracket", f.display()));
        }
        if !tag.mergeable() {
            return Err(format!("{} is not a raw a merge can read", f.display()));
        }
        if same_file(f, &req.base) && tag.role != Role::Base {
            return Err("base is not the Base of the bracket".into());
        }
    }
    Ok(())
}

/// Refuse a frame the camera blended from several exposures (#716): its white balance is already in its data, so it is
/// not one exposure of a bracket, and detection never offers it. A hand-started merge naming one is told why.
pub fn refuse_blended(files: &[PathBuf]) -> Result<(), String> {
    match files.iter().find(|f| storylight_ingest::multiexp::marker(&f.to_string_lossy()).is_some()) {
        Some(f) => Err(format!(
            "{} is a multiple exposure the camera blended itself, not one exposure of a bracket, so a merge cannot use it",
            base_name(f)
        )),
        None => Ok(()),
    }
}

pub fn run(ctx: &crate::commands::Ctx) -> Result<Run, String> {
    let req = parse(&ctx.msg.payload)?;
    // the merged DNG is written beside the Base: not into a folder that is read in place (#870)
    storylight_catalog::refuse_read_only_write(&ctx.cat.settings(), &req.collection)?;
    refuse_blended(&req.files)?;
    let tags = crate::library_cmds::brackets_of(ctx.cat, &req.collection).map_err(|e| e.to_string())?;
    check(&req, &tags)?;
    refuse_unundoable(ctx.cat, &req)?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A merge is already running".into());
    }
    let by = ctx.msg.id.clone();
    let spec = tasks::Spec {
        kind: "hdr-merge",
        label: format!("HDR merge {}", base_name(&req.base)),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: req.files.len() + STEPS,
        writes_disk: false,
    };
    let id = tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        job(task, &req, &by, Mode::Record)
    });
    Ok(Run::Done(json!({ "task": id, "by": ctx.msg.id })))
}

// ------------------------------------------------------------------------------------- the preview

/// Make the lower-resolution merge the screen shows on opening (#723 step 6): `hdr.preview.run`, the same request as the
/// merge. Every other Bayer quad of every frame (a quarter of the pixels), merged, drawn as the merge's half-size picture,
/// turned upright and kept as a JPEG; nothing is registered or recorded. A chore, so it waits its turn under the throttle.
/// Answers `{ task }`; the task is done with the picture's path.
pub const PREVIEW: &str = "hdr.preview.run";

/// Every `PREVIEW_K`th quad: measured on a 45 MP bracket of three at 1.4 s against 5.6 s for the full merge (0.4 s at 4).
const PREVIEW_K: usize = 2;

static PREVIEWING: AtomicBool = AtomicBool::new(false);

/// The preview picture on disk now: the next one replaces it.
static PREVIEW_FILE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

pub fn preview_run(ctx: &crate::commands::Ctx) -> Result<Run, String> {
    let req = parse(&ctx.msg.payload)?;
    refuse_blended(&req.files)?;
    let tags = crate::library_cmds::brackets_of(ctx.cat, &req.collection).map_err(|e| e.to_string())?;
    check(&req, &tags)?;
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A merge is already running".into());
    }
    if PREVIEWING.swap(true, Ordering::SeqCst) {
        return Err("A preview is already being made".into());
    }
    let spec = tasks::Spec {
        kind: "hdr-preview",
        label: format!("HDR preview {}", base_name(&req.base)),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Chore,
        total: req.files.len() + 2,
        writes_disk: false,
    };
    let id = tasks::spawn_job_task(spec, move |task| {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                PREVIEWING.store(false, Ordering::SeqCst);
            }
        }
        let _done = Done;
        preview_job(task, &req)
    });
    Ok(Run::Done(json!({ "task": id })))
}

fn preview_job(task: u64, req: &Request) -> anyhow::Result<String> {
    let cancel = CancelFlag::default();
    tasks::register_cancel(task, cancel.clone());
    let mut done = 0usize;
    let mut frames = Vec::new();
    for f in &req.files {
        cancel.check()?;
        let src = load(f)?.0;
        frames.push(src.reduced(PREVIEW_K).ok_or_else(|| anyhow::anyhow!("{}: not a raw the preview can reduce", src.name))?);
        done += 1;
        tasks::progress(task, done);
    }
    let base = req.files.iter().position(|f| same_file(f, &req.base)).expect("parse checked that the base is a file");
    let mut run = hdr::merge_set(frames, base, false, &cancel, &mut |_, _| {})?;
    cancel.check()?;
    let samples = std::mem::take(&mut run.merged.e);
    let merged_raw = hdr::merged_raw(&run.frames[base].raw, samples);
    let picture = super::hdr_orient::orient_image(hdr::preview(&merged_raw, 0.0)?, super::hdr_orient::of_base(&req.base));
    tasks::progress(task, req.files.len() + 1);
    let dir = recipe_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("preview-{}.jpg", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())));
    picture.save(&path)?;
    if let Some(old) = PREVIEW_FILE.lock().unwrap_or_else(|e| e.into_inner()).replace(path.clone()) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path.to_string_lossy().into_owned())
}

/// A merge Claude starts must be undoable (#55: a write Claude cannot undo is not exposed to it), and only a merge whose Base
/// is in a stack records a history step (see the module doc). The user's own merge of a loose bracket stays allowed.
pub fn refuse_unundoable(cat: &Catalog, req: &Request) -> Result<(), String> {
    if req.actor != Actor::Assistant {
        return Ok(());
    }
    let coll = pathkey::canon_keep_case(&req.collection);
    let base = base_name(&req.base);
    let stacked = cat
        .transaction(|tx| {
            let row = tx.collection_row(&coll)?;
            Ok(!tx.stacks_holding(row, &[base.clone()])?.is_empty())
        })
        .map_err(|e| e.to_string())?;
    if stacked {
        Ok(())
    } else {
        Err(format!("{base} is in no stack, so the merge could not be undone (history_undo): group the bracket into a stack first"))
    }
}

/// Clears [`RUNNING`] when the job ends, however it ends.
struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn base_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What the job does when the file is made: record the merge as a new history entry, or redo the
/// entry of an earlier one that was undone.
#[derive(Debug, Clone)]
enum Mode {
    Record,
    Redo { scope: String },
}

/// Progress steps after the frames are loaded: the engine's eight, the preview and the write.
const STEPS: usize = 10;

/// One frame, read: its pixels and what the merge needs of its header.
pub(super) fn load(path: &Path) -> anyhow::Result<(Src, rawler::decoders::RawMetadata)> {
    use anyhow::Context;
    let name = base_name(path);
    // a damaged header makes rawler read bogus sizes and try a multi-GB allocation that aborts the process: the one guard every decode uses (#127, #1040 d)
    if !storylight_ingest::looks_like_raw(path) {
        anyhow::bail!("{name}: not a recognizable raw file (its header is damaged)");
    }
    let facts = storylight_ingest::capture::read_exif(path).with_context(|| format!("{name}: no header facts"))?;
    if facts.multi_exposure {
        anyhow::bail!("{name}: a multiple exposure the camera blended itself is not one exposure of a bracket");
    }
    let ev = storylight_library::rawcheck::ev100(&facts).with_context(|| format!("{name}: no exposure in the header"))?;
    let raw = rawler::decode_file(path).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    if raw.cpp != 1 {
        anyhow::bail!("{name}: not a Bayer mosaic");
    }
    let source = rawler::rawsource::RawSource::new(path).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    let decoder = rawler::get_decoder(&source).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    let meta = decoder.raw_metadata(&source, &Default::default()).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = merge_white(&raw.camera.make, &raw.camera.model, raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32));
    Ok((Src { name, raw, ev, black, white }, meta))
}

/// The white a frame is merged against: where the body's data really tops out when it is linear above the white level the file states (the R5, #1000),
/// else the stated white. The same table every other decode reads.
pub(super) fn merge_white(make: &str, model: &str, stated: u32) -> f32 {
    storylight_ingest::rawwhite::real_top(make, model, stated).unwrap_or(stated) as f32
}

/// Write the file next to its name as `<name>.part`, then rename it into place, so a crash or a
/// failed write leaves no half-written DNG for the collection scan to register.
fn write_beside_then_rename(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let done = write(&part).and_then(|()| std::fs::rename(&part, path).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// The merged DNG: written by rawler (32-bit float, uncompressed), then packed to half float in Deflate tiles
/// (#628: about a third of the size). A file that cannot be packed stays as rawler wrote it, and the log says so.
fn write_merged(part: &Path, raw: &rawler::RawImage, meta: &rawler::decoders::RawMetadata, preview: &image::RgbImage, note: &str, baseline: (i32, i32)) -> Result<(), String> {
    hdr::write_dng(part, raw, meta, preview, note, Some(baseline))?;
    match storylight_pipeline::dngpack::pack_in_place(part) {
        Ok(p) => crate::applog::proc(&format!("hdr merge: packed {} to {:.0} MB (was {:.0} MB)", part.display(), p.after as f64 / 1e6, p.before as f64 / 1e6)),
        Err(e) => crate::applog::warn("proc", &format!("hdr merge: {} stays 32-bit float, uncompressed ({e})", part.display())),
    }
    Ok(())
}

/// The merge as the task runs it: read, merge, write the file, register it, put it in the stack.
/// Returns the new file's path (the task's `done` detail). A redo makes the same file again and
/// ends by redoing the history entry instead of recording a new one.
fn job(task: u64, req: &Request, by: &str, mode: Mode) -> anyhow::Result<String> {
    let cancel = CancelFlag::default();
    tasks::register_cancel(task, cancel.clone());
    let mut done = 0usize;
    let mut step = |n: usize| {
        done += n;
        tasks::progress(task, done);
    };

    let mut loaded = Vec::new();
    for f in &req.files {
        cancel.check()?;
        loaded.push(load(f)?);
        step(1);
    }
    let base = req.files.iter().position(|f| same_file(f, &req.base)).expect("parse checked that the base is a file");
    let metas: Vec<rawler::decoders::RawMetadata> = loaded.iter().map(|(_, m)| m.clone()).collect();
    let frames: Vec<Src> = loaded.into_iter().map(|(s, _)| s).collect();

    let run = hdr::merge_set(frames, base, false, &cancel, &mut |_, _| step(1))?;
    cancel.check()?;
    let mut run = run;
    // The merge as a raw, and from it the mosaic the Eligibility tab edits (#626 4c): made once, here,
    // and never made again silently. A merge whose mosaic cannot be made is still a merge.
    let samples = std::mem::take(&mut run.merged.e);
    let mut merged_raw = hdr::merged_raw(&run.frames[base].raw, samples);
    let mosaic = match hdr_regions::mosaic_of(&run, &merged_raw) {
        Ok(m) => Some(m),
        Err(e) => {
            crate::applog::warn("proc", &format!("hdr merge: no mosaic for {by} ({e}): the Eligibility tab has nothing to edit"));
            None
        }
    };
    let hdr::Run { frames, scales, gains, merged, ghosts, noise_match, .. } = run;
    let names: Vec<String> = frames.iter().map(|f| f.name.clone()).collect();
    let size = (frames[base].raw.width, frames[base].raw.height);
    let picture = hdr::preview(&merged_raw, 0.0)?;
    // The Problems view: the picture with what no frame held and what moved tinted over it.
    let problems = hdr::problems_layers(&merged.dominant, &ghosts, size, &picture);
    step(1);
    cancel.check()?;

    // The file's white is the merge's ceiling and BaselineExposure says by how much (E5).
    let hdr_samples = match &mut merged_raw.data {
        rawler::RawImageData::Float(v) => v,
        _ => anyhow::bail!("the merge is float"),
    };
    let ceiling = hdr::ceiling(&scales, &gains, hdr_samples);
    let baseline = hdr::baseline_exposure(ceiling);
    hdr::scale_to_ceiling(hdr_samples, ceiling);
    let out_dir = req.base.parent().ok_or_else(|| anyhow::anyhow!("the Base has no folder"))?;
    let path = hdr::unique_dng_path(out_dir, &base_name(&req.base));
    let note = format!(
        "Storylight HDR merge of {}. Scaled to the merge's ceiling ({ceiling:.3}x the Base's white); BaselineExposure {:+.3}.",
        names.join(", "),
        baseline.0 as f32 / baseline.1 as f32
    );
    cancel.check()?; // the last place to stop: after this a file exists
    write_beside_then_rename(&path, |part| write_merged(part, &merged_raw, &metas[base], &picture, &note, baseline)).map_err(anyhow::Error::msg)?;
    step(1);

    // What undo and redo need, kept apart from the catalog: the request, and the file it made; and the
    // Problems picture the screen shows.
    write_recipe(by, req, &path, Some(&problems), Some(&noise_match));
    if let (Some(m), Some(cat)) = (&mosaic, CATALOG.get()) {
        if let Err(e) = cat.hdr_mosaic_put(by, &m.meta_json(), &m.regions_json(), &m.label_bytes()) {
            crate::applog::warn("proc", &format!("hdr merge: could not keep the mosaic of {by} ({e})"));
        }
        // the merge was made with the choices the mosaic starts with (all Auto)
        write_applied(by, &m.regions_json());
    }

    // Register the new file like any other in the collection, then put it in the Base's stack.
    let cat = CATALOG.get().ok_or_else(|| anyhow::anyhow!("the catalog is not ready"))?;
    let registered = crate::library_cmds::scan_now(cat, &req.collection, None).map(|_| ());
    let stacked = registered.map_err(anyhow::Error::msg).and_then(|()| {
        let mut payload = json!({ "collection": req.collection, "base": base_name(&req.base), "file": base_name(&path), "by": by, "actor": super::actor_name(req.actor) });
        if let Mode::Redo { scope } = &mode {
            payload["redo"] = json!(true);
            payload["scope"] = json!(scope);
        }
        storylight_bus::bus()
            .call(
                Message::backend(FINISH, payload),
                LANE_TURN,
            )
            .map_err(anyhow::Error::msg)
    });
    if let Err(e) = stacked {
        // The file is there and good; the stack just did not take it.
        crate::applog::warn("proc", &format!("hdr merge: {} was written but not put in its stack: {e}", path.display()));
    }
    Ok(path.to_string_lossy().into_owned())
}

// -------------------------------------------------------------- the saved picture under the choices
//
// The Eligibility tab's choices change the Draft at once; the saved DNG follows when the user asks
// (`hdr.output.render`): the frames are read again, the merge runs with the stored mosaic's decisions
// (never a new segmentation) and the file is written over the old one. The regions the file was made
// with are kept beside the recipe, so the tab can say the file is behind the choices.

fn applied_path(by: &str) -> PathBuf {
    recipe_path(by).with_extension("applied.json")
}

fn write_applied(by: &str, regions_json: &str) {
    if let Err(e) = std::fs::write(applied_path(by), regions_json) {
        crate::applog::warn("proc", &format!("hdr merge: could not note what the file of {by} was made with ({e})"));
    }
}

/// Whether the saved file of merge `by` was made with other choices than the mosaic holds now. A merge
/// that has no note (made before this existed) is not called behind.
pub(super) fn behind(by: &str, regions_json: &str) -> bool {
    std::fs::read_to_string(applied_path(by)).map_or(false, |applied| applied != regions_json)
}

/// `hdr.output.render { merge }`: make the saved picture again under the regions' choices, as a task.
pub fn render(ctx: &crate::commands::Ctx) -> Result<Run, String> {
    let by = ctx.msg.payload.get("merge").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("merge is required")?.to_string();
    let (req, file) = read_recipe(&by).ok_or("this merge's recipe is gone, so its picture cannot be made again")?;
    let row = ctx.cat.hdr_mosaic_get(&by).map_err(|e| e.to_string())?.ok_or("this merge has no regions to apply")?;
    let mosaic = hdr_regions::Mosaic::from_parts(&row.meta, &row.regions, &row.label)?;
    if !file.exists() {
        return Err("the merge's file is not there".into());
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A merge is already running".into());
    }
    let spec = tasks::Spec {
        kind: "hdr-render",
        label: format!("HDR picture {}", base_name(&req.base)),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: req.files.len() + STEPS,
        writes_disk: false,
    };
    let id = tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        job_render(task, &req, &by, &file, &mosaic)
    });
    Ok(Run::Done(json!({ "task": id })))
}

fn job_render(task: u64, req: &Request, by: &str, file: &Path, mosaic: &hdr_regions::Mosaic) -> anyhow::Result<String> {
    let cancel = CancelFlag::default();
    tasks::register_cancel(task, cancel.clone());
    let mut done = 0usize;
    let mut step = |n: usize| {
        done += n;
        tasks::progress(task, done);
    };
    let mut loaded = Vec::new();
    for f in &req.files {
        cancel.check()?;
        loaded.push(load(f)?);
        step(1);
    }
    let base = req.files.iter().position(|f| same_file(f, &req.base)).expect("parse checked that the base is a file");
    let metas: Vec<rawler::decoders::RawMetadata> = loaded.iter().map(|(_, m)| m.clone()).collect();
    let frames: Vec<Src> = loaded.into_iter().map(|(s, _)| s).collect();
    let (hw, hh) = (frames[base].raw.width / 2, frames[base].raw.height / 2);
    let decisions = mosaic.decisions(hw, hh);
    let mut run = hdr::merge_set_with(frames, base, false, Some(&decisions), &cancel, &mut |_, _| step(1))?;
    cancel.check()?;
    let samples = std::mem::take(&mut run.merged.e);
    let mut merged_raw = hdr::merged_raw(&run.frames[base].raw, samples);
    let hdr::Run { frames, scales, gains, merged, ghosts, noise_match, .. } = run;
    let names: Vec<String> = frames.iter().map(|f| f.name.clone()).collect();
    let size = (frames[base].raw.width, frames[base].raw.height);
    let picture = hdr::preview(&merged_raw, 0.0)?;
    let problems = hdr::problems_layers(&merged.dominant, &ghosts, size, &picture);
    step(1);
    cancel.check()?;
    let hdr_samples = match &mut merged_raw.data {
        rawler::RawImageData::Float(v) => v,
        _ => anyhow::bail!("the merge is float"),
    };
    let ceiling = hdr::ceiling(&scales, &gains, hdr_samples);
    let baseline = hdr::baseline_exposure(ceiling);
    hdr::scale_to_ceiling(hdr_samples, ceiling);
    let note = format!(
        "Storylight HDR merge of {}, under the Eligibility choices. Scaled to the merge's ceiling ({ceiling:.3}x the Base's white); BaselineExposure {:+.3}.",
        names.join(", "),
        baseline.0 as f32 / baseline.1 as f32
    );
    cancel.check()?;
    write_beside_then_rename(file, |part| write_merged(part, &merged_raw, &metas[base], &picture, &note, baseline)).map_err(anyhow::Error::msg)?;
    step(1);
    write_recipe(by, req, file, Some(&problems), Some(&noise_match));
    write_applied(by, &mosaic.regions_json());
    // The file changed in place, in the same stack and under the same name: no scan (a re-grouping would
    // touch the stack the history entry belongs to); its caches are keyed by size and time and go stale themselves.
    Ok(file.to_string_lossy().into_owned())
}

// ------------------------------------------------------------------ undo and redo (D1)
//
// An HDR merge makes a file, so its history entry is more than a stack edit (hdr-merge-plan.md D1):
// undo takes the file out of the stack and sends it to the Recycle Bin (nothing a person can see is
// deleted for good, #55), after "Are you sure?" (the history handler asks first, see `history::handle`), and
// redo makes the merge again from its recipe. The recipe is a small JSON file in the app's local
// data (keyed by the entry's message id), not a catalog row: it holds what the request held.

/// Where the recipes (and what is kept beside them) live.
pub(crate) fn recipe_dir() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join("hdr-recipes")
}

/// A message id as a file name.
pub(crate) fn safe_name(by: &str) -> String {
    by.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

fn recipe_path(by: &str) -> PathBuf {
    recipe_dir().join(format!("{}.json", safe_name(by)))
}

/// The recipe of the merge `by` as it is kept: what the request held, the file, the engine.
pub(crate) fn recipe_json(by: &str) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(recipe_path(by)).ok()?).ok()
}

/// The newest merge with a mosaic that made the file at `path`, else the newest that was made from it (#1075). The catalog's mosaics are the list of
/// merges; each one's recipe says which files were its.
pub(crate) fn merge_for_path(cat: &Catalog, path: &str) -> Option<String> {
    let key = pathkey::canon(path);
    let is = |v: &Value| v.as_str().is_some_and(|s| pathkey::canon(s) == key);
    let merges: Vec<(String, Value)> = cat.hdr_mosaic_ids().ok()?.into_iter().filter_map(|id| recipe_json(&id).map(|r| (id, r))).collect();
    merges.iter().find(|(_, r)| is(&r["file"])).or_else(|| merges.iter().find(|(_, r)| r["files"].as_array().is_some_and(|f| f.iter().any(is)))).map(|(id, _)| id.clone())
}

/// Where the Problems picture of the merge `by` is kept, beside its recipe.
fn problems_path(by: &str) -> PathBuf {
    recipe_path(by).with_extension("problems.jpg")
}

/// Where the tint alone (the Problems layer, transparent elsewhere) of the merge `by` is kept.
fn problems_layer_path(by: &str) -> PathBuf {
    recipe_path(by).with_extension("problems.png")
}

/// Remember the merge of history entry `by`: its request, the file it made, the engine that made it
/// and what its noise matching did (#629), and (when there is one) how much of the picture the Problems
/// view marks; the Problems picture itself goes beside it.
fn write_recipe(by: &str, req: &Request, file: &Path, problems: Option<&(image::RgbImage, image::RgbaImage, hdr::ProblemStats)>, noise: Option<&hdr::NoiseMatch>) {
    let mut json = json!({
        "collection": req.collection, "bracket": req.bracket, "base": req.base, "files": req.files,
        "file": file, "actor": super::actor_name(req.actor),
        "engine": format!("{:016x}", hdr::ENGINE_ID),
    });
    if let Some(m) = noise {
        json["noise_match"] = json!({
            "base_only_quads": m.quads,
            "edge_crispness": m.crispness(),
            "levels": m.bins.iter().map(|b| json!({
                "stop": b.stop, "band": b.band, "samples": b.samples,
                "ratio_before": b.ratio_before, "ratio_after": b.ratio_after, "alpha": b.alpha,
            })).collect::<Vec<_>>(),
        });
    }
    let path = recipe_path(by);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Some((picture, layer, stats)) = problems {
        let at = problems_path(by);
        // upright, like the photo beside it (#723 step 1): the merge works in sensor orientation
        let upright = super::hdr_orient::orient_image(picture.clone(), super::hdr_orient::of_base(&req.base));
        if upright.save(&at).is_ok() {
            json["problems"] = json!({
                "image": at, "clipped": stats.clipped, "crushed": stats.crushed, "moved": stats.moved, "other": stats.other,
            });
            // the tint on its own, turned the same way, so the screen can lay it over the merged photo
            let (w, h) = (layer.width() as usize, layer.height() as usize);
            let (raw, dw, dh) = super::hdr_orient::orient_grid(&layer.pixels().map(|p| p.0).collect::<Vec<_>>(), w, h, super::hdr_orient::of_base(&req.base));
            if let Some(turned) = image::RgbaImage::from_raw(dw as u32, dh as u32, raw.into_iter().flatten().collect()) {
                let on = problems_layer_path(by);
                if turned.save(&on).is_ok() {
                    json["problems"]["layer"] = json!(on);
                }
            }
        }
    }
    if let Err(e) = std::fs::write(&path, serde_json::to_vec_pretty(&json).unwrap_or_default()) {
        crate::applog::warn("proc", &format!("hdr merge: could not keep the recipe of {by} ({e}): undo cannot delete its file and redo cannot repeat it"));
    }
}

/// The request and the output file the recipe of entry `by` holds.
pub(super) fn read_recipe(by: &str) -> Option<(Request, PathBuf)> {
    let v: Value = serde_json::from_slice(&std::fs::read(recipe_path(by)).ok()?).ok()?;
    let req = parse(&v).ok()?;
    let file = PathBuf::from(v.get("file")?.as_str()?);
    Some((req, file))
}

/// `hdr.merge.get`: what the screen asks for after a merge: the file it made and its Problems
/// picture with the share each kind of problem covers. Request payload: `{ "by": <the request id
/// `hdr.merge.run` answered with> }`.
pub fn get(msg: &Message) -> Result<Run, String> {
    let by = msg.payload.get("by").and_then(Value::as_str).ok_or("by is required")?;
    let v: Value = serde_json::from_slice(&std::fs::read(recipe_path(by)).map_err(|_| "no such merge".to_string())?).map_err(|e| e.to_string())?;
    Ok(Run::Done(answer_of(&v)))
}

/// The answer `hdr.merge.get` gives for a stored recipe: the file, its name (`file_leaf`, so the screen never splits the path to show it, #1070 A3) and the
/// Problems picture.
fn answer_of(v: &Value) -> Value {
    let mut problems = v.get("problems").cloned();
    // the tint layer travels as a data address: the picture address the screen uses for photos draws JPEGs, which have no
    // see-through
    if let Some(p) = problems.as_mut().filter(|p| p.is_object()) {
        if let Some(bytes) = p.get("layer").and_then(Value::as_str).and_then(|f| std::fs::read(f).ok()) {
            use base64::Engine;
            p["layer"] = json!(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)));
        } else {
            p.as_object_mut().map(|o| o.remove("layer"));
        }
    }
    let file_leaf = v.get("file").and_then(Value::as_str).and_then(storylight_ingest::place::Place::file_text).map(|p| p.leaf);
    json!({ "file": v.get("file"), "file_leaf": file_leaf, "problems": problems })
}

/// The file the merge of history entry `by` made, if its recipe is there.
pub fn output_of(by: &str) -> Option<PathBuf> {
    read_recipe(by).map(|(_, f)| f)
}

/// After an undo of the merge `by`: send its file to the Recycle Bin and forget its catalog row. A file that is already
/// gone is nothing to recycle. A file the bin will not take (a drive with none, a file in use) stays where it is, with its
/// row, and the undo says so. Returns the path and whether the file is gone.
pub fn recycle_output(cat: &Catalog, by: &str) -> Option<(PathBuf, bool)> {
    let file = output_of(by)?;
    if file.exists() {
        if let Err(e) = super::photo_export::bin(&file) {
            crate::applog::warn("proc", &format!("hdr merge undo: could not recycle {} ({e}); it stays where it is", file.display()));
            return Some((file, false));
        }
    }
    if let Err(e) = storylight_ingest::location::File::parse(&pathkey::from_path(&file)).map_err(anyhow::Error::from).and_then(|f| cat.photo_forget(&f)) {
        crate::applog::warn("proc", &format!("hdr merge undo: could not forget {} ({e})", file.display()));
    }
    // its mosaic goes with it (redo makes the merge, and so the mosaic, again)
    if let Err(e) = cat.hdr_mosaic_delete(by) {
        crate::applog::warn("proc", &format!("hdr merge undo: could not forget the mosaic of {by} ({e})"));
    }
    Some((file, true))
}

/// Redo of the merge `by` (the history asks for it): make its file again from the recipe, as a
/// task. The entry itself is redone by the step after the merge, on the lane (`finish`), once the
/// file and its row exist again: redoing the stack edit first would put a member in a stack whose
/// row is gone. Returns the task's id, or why not.
pub fn redo_start(by: &str, scope: &str, actor: Actor, label: &str) -> Result<u64, String> {
    let (req, _) = read_recipe(by).ok_or("this merge's recipe is gone, so it cannot be repeated")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A merge is already running".into());
    }
    let (by, scope) = (by.to_string(), scope.to_string());
    let req = Request { actor, ..req };
    let _ = label;
    let spec = tasks::Spec {
        kind: "hdr-merge",
        label: format!("HDR merge {}", base_name(&req.base)),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: req.files.len() + STEPS,
        writes_disk: false,
    };
    Ok(tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        job(task, &req, &by, Mode::Redo { scope })
    }))
}

/// The step on the lane: the new file joins the stack the Base is in (if it is in one), and the
/// whole merge is recorded as one library history entry.
pub fn finish(cat: &Catalog, msg: &Message) -> Result<Value, String> {
    let get = |k: &str| msg.payload.get(k).and_then(Value::as_str).ok_or(format!("{k} is required"));
    let (collection, base, file, by) = (get("collection")?, get("base")?, get("file")?, get("by")?);
    let actor = super::actor_of(&msg.payload);
    let coll = pathkey::canon_keep_case(collection);
    if msg.payload.get("redo").and_then(Value::as_bool).unwrap_or(false) {
        return redo_entry(cat, msg, &coll, base, file, actor);
    }
    // #1113: a new merge is part of its bracket's photo, so it takes that photo's flag, in the merge's own step.
    let raws = unit_raws(cat, &coll, base)?;
    let mut flagged = None;
    let kinds = super::record_change(cat, TOPIC, by, history::LIBRARY, actor, |tx| {
            let row = tx.collection_row(&coll)?;
            // the merge's new file is an explicit creation: a path that was once removed from Storylight is registered again (#859)
            tx.clear_exclusion(row, file)?;
            let Some(uuid) = tx.stacks_holding(row, &[base.to_string()])?.into_iter().next() else {
                return Ok((None, None));
            };
            let mut now: StackSnap = stack::snaps(tx, &[uuid.clone()])?.into_iter().next().ok_or_else(|| anyhow::anyhow!("the stack is gone"))?;
            // The collection scan that registered the file usually grouped it with its own bracket
            // already (same capture time); if not, put it in.
            let mut ungrouped = Vec::new();
            let was_in = now.files.iter().any(|f| f == file);
            if !was_in {
                let mut images = now.files.clone();
                images.push(file.to_string());
                ungrouped = tx.without_entry(row, &[file.to_string()])?;
                tx.update_stack(Some(&uuid), Some(&images), actor, Some(&coll))?;
                now = stack::snaps(tx, &[uuid.clone()])?.into_iter().next().ok_or_else(|| anyhow::anyhow!("the stack is gone"))?;
            }
            // The merge is ONE step whichever way the file got into the stack: undo takes it out
            // (and, in the history's own handler, deletes the file); the step before is the same
            // stack without it.
            let mut before = now.clone();
            before.files.retain(|f| f != file);
            let (before, after) = (vec![before], vec![now]);
            let kinds = stack::kinds_of(&before, &after);
            let (mut forward, mut inverse) = stack::ops_of(&coll, &before, &after, ungrouped);
            let flag = merged_flag(tx, &raws)?;
            let path = pathkey::canon(&format!("{coll}/{file}"));
            let had = match storylight_ingest::location::File::parse(&path) {
                Ok(f) => tx.flag_of(&f)?,
                Err(_) => 0,
            };
            if flag != had {
                tx.set_flag(&storylight_ingest::location::File::parse(&path)?, flag, actor, storylight_catalog::SeqId::next())?;
                forward = Op::batch(vec![forward, Op::SetFlag { path: path.clone(), flag }]);
                inverse = Op::batch(vec![inverse, Op::SetFlag { path: path.clone(), flag: had }]);
                flagged = Some(crate::commands::flag::Change { path, before: had, after: flag });
            }
            let label = if actor == Actor::Assistant { "Claude: HDR merge" } else { "HDR merge" };
            Ok((Some(kinds), Some(super::Recorded { forward, inverse, label: label.into() })))
        })
        .map_err(|e| e.to_string())?;
    if let Some(kinds) = kinds {
        stack::publish(collection, by, "update", &kinds);
    }
    if let Some(change) = flagged {
        crate::commands::flag::publish_changed(&[change], by, actor);
    }
    Ok(Value::Null)
}

/// The raws of the bracket `base` belongs to, as canonical paths; just the Base when its exposure data is not in the catalog.
fn unit_raws(cat: &Catalog, coll: &str, base: &str) -> Result<Vec<String>, String> {
    use storylight_library::brackets::Role;
    let base = pathkey::canon(&format!("{coll}/{base}"));
    let tags = crate::library_cmds::brackets_of(cat, &pathkey::canon(coll)).map_err(|e| e.to_string())?;
    let mut raws: Vec<String> = match tags.get(&base) {
        Some(tag) => tags.iter().filter(|(_, t)| t.id == tag.id && matches!(t.role, Role::Base | Role::Wing)).map(|(p, _)| p.clone()).collect(),
        None => Vec::new(),
    };
    if !raws.contains(&base) {
        raws.push(base);
    }
    Ok(raws)
}

fn merged_flag(tx: &storylight_catalog::CatalogTx, raws: &[String]) -> anyhow::Result<i8> {
    let mut flags = Vec::new();
    for path in raws {
        flags.push(tx.flag_of(&storylight_ingest::location::File::parse(path)?)?);
    }
    Ok(crate::commands::flag::unit_flag(&flags))
}

/// The end of a redo (on the lane): the file and its row exist again. The collection scan that
/// registered the file has usually grouped it with its bracket already (same capture time); then
/// the stack is as the entry left it and the entry is only marked done again. If not, the history
/// redoes the stack edit as recorded.
fn redo_entry(cat: &Catalog, msg: &Message, coll: &str, base: &str, file: &str, actor: Actor) -> Result<Value, String> {
    let scope = msg.payload.get("scope").and_then(Value::as_str).unwrap_or(history::LIBRARY);
    let by = msg.payload.get("by").and_then(Value::as_str).unwrap_or_default();
    let raws = unit_raws(cat, coll, base)?;
    let marked = cat
        .transaction(|tx| {
            let row = tx.collection_row(coll)?;
            let Some(uuid) = tx.stacks_holding(row, &[base.to_string()])?.into_iter().next() else { return Ok(None) };
            let grouped = stack::snaps(tx, &[uuid.clone()])?.first().is_some_and(|p| p.files.iter().any(|f| f == file));
            if !grouped {
                return Ok(None);
            }
            let Some(entry) = tx.history_redo_next(scope)?.filter(|e| e.msg_id == by) else { return Ok(None) };
            // What `history::step` does after it applies an entry, for a stack that already is as the entry left it.
            for p in &entry.prev {
                tx.set_last_change(&p.key, &p.field, &entry.msg_id)?;
            }
            let flag = merged_flag(tx, &raws)?;
            if flag != 0 {
                let path = storylight_ingest::location::File::parse(&pathkey::canon(&format!("{coll}/{file}")))?;
                tx.set_flag(&path, flag, actor, storylight_catalog::SeqId::next())?;
            }
            tx.history_set_state(entry.id, false)?;
            Ok(Some(uuid))
        })
        .map_err(|e| e.to_string())?;
    if let Some(uuid) = marked {
        stack::publish(&pathkey::canon_keep_case(coll), by, "redo", &storylight_catalog::StackKinds { changed: vec![uuid], ..Default::default() });
        return Ok(json!({ "status": "applied" }));
    }
    match history::step(cat, scope, true, actor).map_err(|e| e.to_string())? {
        history::Outcome::Applied { facts, .. } => {
            crate::commands::publish_facts(&facts, by, actor, "redo");
            Ok(json!({ "status": "applied" }))
        }
        history::Outcome::Conflict { paths, .. } => Err(format!("the merge was made again but its stack changed meanwhile ({})", paths.join(", "))),
        history::Outcome::Nothing => Ok(json!({ "status": "nothing" })),
    }
}

#[cfg(test)]
mod tests {
    /// #1040 (d): a frame whose header is damaged is refused by the shared guard before rawler is asked to decode it (rawler would try a huge allocation).
    #[test]
    fn a_frame_with_a_damaged_header_is_refused_before_rawler_reads_it() {
        let dir = std::env::temp_dir().join(format!("sl-hdr1040-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let bad = dir.join("zeroed.cr3");
        std::fs::write(&bad, [0u8; 4096]).unwrap();
        let err = load(&bad).err().expect("refused").to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("not a recognizable raw file"), "the guard's sentence, not rawler's or the header reader's: {err}");
    }

    /// #1040 (d): the merge's white is the real top for a body that has one (an R5), as every other decode has it, and the stated white otherwise.
    #[test]
    fn the_merge_white_is_the_real_top_where_the_body_has_one() {
        assert_eq!(merge_white("Canon", "EOS R5", 14008), 15000.0);
        assert_eq!(merge_white("Canon", "Canon EOS R5", 14888), 16000.0);
        assert_eq!(merge_white("Canon", "EOS R5", 12000), 12000.0, "an R5 white we did not measure stays as stated");
        assert_eq!(merge_white("Sony", "ILCE-7M4", 16383), 16383.0);
    }

    use super::*;
    use storylight_library::brackets::{BracketTag, Role};

    fn payload(files: &[&str], base: &str) -> Value {
        json!({ "collection": "E:/shoot", "bracket": "a.cr3", "files": files, "base": base })
    }

    /// #1070 A3: hdr.merge.get names the file it made, from a stored recipe (no merge needed).
    #[test]
    fn the_merge_answer_names_its_file() {
        let v = json!({ "file": "D:\\Shoots\\A\\IMG_1-SL-HDR.dng", "problems": { "clipped": 0.1 } });
        let a = answer_of(&v);
        assert_eq!(a["file_leaf"], json!("IMG_1-SL-HDR.dng"), "{a}");
        assert_eq!(a["file"], v["file"]);
        assert_eq!(a["problems"]["clipped"], json!(0.1));
        assert_eq!(answer_of(&json!({}))["file_leaf"], Value::Null, "no file, no name");
    }


    /// #716: a merge started by hand on a frame the camera blended is refused, with the reason and the frame's name.
    #[test]
    fn a_merge_refuses_a_multiple_exposure_the_camera_blended() {
        let blended = PathBuf::from("E:/sl-hdr-refuse/_T1A1177.CR3");
        let normal = PathBuf::from("E:/sl-hdr-refuse/_T1A1176.CR3");
        assert!(refuse_blended(&[normal.clone(), blended.clone()]).is_ok(), "nothing is marked yet");
        storylight_ingest::multiexp::mark([blended.to_string_lossy()]);
        let e = refuse_blended(&[normal.clone(), blended]).unwrap_err();
        assert!(e.contains("_T1A1177.CR3") && e.contains("blended"), "{e}");
        assert!(refuse_blended(&[normal]).is_ok(), "its neighbour is not refused");
    }

    #[test]
    fn a_request_needs_two_frames_a_collection_and_a_base_among_them() {
        let ok = parse(&payload(&["E:/shoot/a.cr3", "E:/shoot/b.cr3"], "E:/shoot/A.CR3")).unwrap();
        assert_eq!(ok.files.len(), 2);
        assert!(parse(&payload(&["E:/shoot/a.cr3"], "E:/shoot/a.cr3")).unwrap_err().contains("two frames"));
        assert!(parse(&payload(&["E:/shoot/a.cr3", "E:/shoot/b.cr3"], "E:/shoot/c.cr3")).unwrap_err().contains("base"));
        assert!(parse(&json!({ "bracket": "a", "files": ["a", "b"], "base": "a" })).unwrap_err().contains("collection"));
    }

    fn tag(id: &str, role: Role) -> BracketTag {
        BracketTag { id: id.into(), role, size: 4, ev: Some(8.0), unit: String::new() }
    }

    /// The screen cannot ask for a merge of anything the library does not call a mergeable raw of
    /// that bracket: a JPG result, a frame of another bracket, a stray file, or a wrong Base.
    #[test]
    fn a_request_is_checked_against_the_librarys_own_brackets() {
        let tags: std::collections::BTreeMap<String, BracketTag> = [
            ("e:/shoot/a.cr3", tag("a.cr3", Role::Base)),
            ("e:/shoot/b.cr3", tag("a.cr3", Role::Wing)),
            ("e:/shoot/c.jpg", tag("a.cr3", Role::Result)),
            ("e:/shoot/z.cr3", tag("z.cr3", Role::Base)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let req = |files: &[&str], base: &str| parse(&payload(files, base)).unwrap();
        assert!(check(&req(&["E:/shoot/a.cr3", "E:/shoot/b.cr3"], "E:/shoot/a.cr3"), &tags).is_ok());
        assert!(check(&req(&["E:/shoot/a.cr3", "E:/shoot/c.jpg"], "E:/shoot/a.cr3"), &tags).unwrap_err().contains("not a raw"));
        assert!(check(&req(&["E:/shoot/a.cr3", "E:/shoot/z.cr3"], "E:/shoot/a.cr3"), &tags).unwrap_err().contains("another bracket"));
        assert!(check(&req(&["E:/shoot/a.cr3", "E:/shoot/q.cr3"], "E:/shoot/a.cr3"), &tags).unwrap_err().contains("not in a bracket"));
        assert!(check(&req(&["E:/shoot/a.cr3", "E:/shoot/b.cr3"], "E:/shoot/b.cr3"), &tags).unwrap_err().contains("Base"));
    }

    fn cat(tag: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-hdr-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    const COLL: &str = "e:/photography/shoot";

    fn finish_msg(file: &str) -> Message {
        Message::backend(FINISH, json!({ "collection": COLL, "base": "b.cr3", "file": file, "by": "m-hdr-1" }))
    }

    fn stack_files(c: &Catalog) -> Vec<String> {
        c.stacks_of(COLL).unwrap().into_iter().find(|p| p.files.iter().any(|f| f == "b.cr3")).map(|p| p.files).unwrap_or_default()
    }

    /// The step after the merge: the new file joins the stack its Base is in (when the scan has not
    /// already put it there) and the merge is ONE library history entry, "HDR merge", whichever way it
    /// got in; undoing it takes the file out of the stack, redo puts it back.
    #[test]
    fn the_merge_is_one_history_entry_and_undo_takes_the_file_out_of_the_stack() {
        for already_grouped in [false, true] {
            let c = cat(if already_grouped { "grouped" } else { "ungrouped" });
            c.collection_add(COLL, "Shoot", "registered").unwrap();
            let mut files = vec!["a.cr3".to_string(), "b.cr3".to_string(), "c.cr3".to_string()];
            if already_grouped {
                files.push("b-SL-HDR.dng".into()); // the collection scan grouped it by capture time
            }
            c.replace_draft_stacks(COLL, &[storylight_catalog::NewDraftStack { name: None, files }]).unwrap();
            assert_eq!(finish(&c, &finish_msg("b-SL-HDR.dng")).unwrap(), Value::Null);
            assert!(stack_files(&c).iter().any(|f| f == "b-SL-HDR.dng"), "in the Base's stack: {:?}", stack_files(&c));
            let entries = c.history_list("library", 10).unwrap();
            assert_eq!(entries.iter().map(|e| (e.label.as_str(), e.topic.as_str())).collect::<Vec<_>>(), vec![("HDR merge", TOPIC)], "one entry, {already_grouped}");

            let undone = history::step(&c, history::LIBRARY, false, Actor::User).unwrap();
            assert!(matches!(undone, history::Outcome::Applied { ref label, .. } if label == "HDR merge"), "{undone:?}");
            // The step says which entry it stepped, so the caller deleting that entry's file can check.
            assert!(matches!(&undone, history::Outcome::Applied { msg_id, .. } if *msg_id == entries[0].msg_id), "{undone:?}");
            assert!(!stack_files(&c).iter().any(|f| f == "b-SL-HDR.dng"), "undo takes it out of the stack");
            assert_eq!(stack_files(&c).len(), 3, "and leaves the exposures where they were");
            let redone = history::step(&c, history::LIBRARY, true, Actor::User).unwrap();
            assert!(matches!(redone, history::Outcome::Applied { .. }), "{redone:?}");
            assert!(stack_files(&c).iter().any(|f| f == "b-SL-HDR.dng"), "redo puts it back");
        }
    }

    /// #55: a merge Claude starts is refused unless its Base is in a stack (so the history can undo it), and its history step says
    /// it is Claude's. The user's merge is not refused.
    #[test]
    fn a_merge_claude_starts_needs_a_stack_and_is_labelled_as_claudes() {
        let c = cat("claude-merge");
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        let dir = PathBuf::from(COLL);
        let req = |actor| Request {
            collection: COLL.into(),
            bracket: "a.cr3".into(),
            files: ["a.cr3", "b.cr3", "c.cr3"].iter().map(|n| dir.join(n)).collect(),
            base: dir.join("b.cr3"),
            actor,
        };
        assert!(refuse_unundoable(&c, &req(Actor::User)).is_ok(), "the user may merge a loose bracket");
        assert!(refuse_unundoable(&c, &req(Actor::Assistant)).unwrap_err().contains("in no stack"));
        c.replace_draft_stacks(COLL, &[storylight_catalog::NewDraftStack { name: None, files: vec!["a.cr3".into(), "b.cr3".into(), "c.cr3".into()] }]).unwrap();
        assert!(refuse_unundoable(&c, &req(Actor::Assistant)).is_ok());
        let msg = Message::backend(FINISH, json!({ "collection": COLL, "base": "b.cr3", "file": "b-SL-HDR.dng", "by": "m-hdr-claude", "actor": "assistant" }));
        finish(&c, &msg).unwrap();
        let e = &c.history_list("library", 10).unwrap()[0];
        assert_eq!((e.label.as_str(), e.actor.as_str(), e.topic.as_str()), ("Claude: HDR merge", "assistant", TOPIC));
    }

    /// The file is written beside its name and renamed into place: a write that fails halfway
    /// leaves neither the file nor the part.
    #[test]
    fn a_failed_write_leaves_no_half_file() {
        let dir = std::env::temp_dir().join(format!("sl-hdr-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (bad, good) = (dir.join("bad-SL-HDR.dng"), dir.join("good-SL-HDR.dng"));
        let r = write_beside_then_rename(&bad, |part| {
            std::fs::write(part, b"half").unwrap();
            Err("disk full".into())
        });
        assert!(r.is_err());
        assert!(!bad.exists(), "no DNG under its name");
        assert!(!dir.join("bad-SL-HDR.dng.part").exists(), "no part left behind");
        write_beside_then_rename(&good, |part| std::fs::write(part, b"whole").map_err(|e| e.to_string())).unwrap();
        assert_eq!(std::fs::read(&good).unwrap(), b"whole");
        assert!(!dir.join("good-SL-HDR.dng.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1113: merging a rejected bracket gives the new file the flag in the same step, and undo takes it back.
    #[test]
    fn a_new_merge_takes_its_brackets_flag() {
        let c = cat("flagged");
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        c.replace_draft_stacks(COLL, &[storylight_catalog::NewDraftStack { name: None, files: ["a.cr3", "b.cr3", "c.cr3"].map(String::from).to_vec() }]).unwrap();
        let file = |n: &str| storylight_ingest::location::File::parse(&format!("{COLL}/{n}")).unwrap();
        let flag = |n: &str| c.transaction(|tx| tx.flag_of(&file(n))).unwrap();
        c.set_flag(&file("b.cr3"), -1, Actor::User, storylight_catalog::SeqId::next()).unwrap();
        finish(&c, &finish_msg("b-SL-HDR.dng")).unwrap();
        assert_eq!(flag("b-SL-HDR.dng"), -1);
        crate::commands::history::step(&c, "library", false, Actor::User).unwrap();
        assert_eq!(flag("b-SL-HDR.dng"), 0);
    }

    /// A Base that is in no stack leaves nothing to record: the step is quiet, not an error.
    #[test]
    fn a_base_in_no_stack_records_nothing() {
        let c = cat("nostack");
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        assert_eq!(finish(&c, &finish_msg("b-SL-HDR.dng")).unwrap(), Value::Null);
        assert!(c.history_list("library", 10).unwrap().is_empty());
    }

    /// A merge in a scratch collection: its stack, the file it made, its recipe and its history
    /// entry, as the job leaves them. Holds the local-data redirect (recipes go there).
    struct Merged {
        c: Catalog,
        dng: PathBuf,
        _cache: storylight_ingest::localdata::LocalDataRedirect,
        root: PathBuf,
    }

    fn merged(tag: &str) -> Merged {
        let root = std::env::temp_dir().join(format!("storylight-hdr-d1-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("shoot");
        std::fs::create_dir_all(&dir).unwrap();
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let c = Catalog::open_at(&root.join("catalog.slcat"), None).unwrap().0;
        let coll = dir.to_string_lossy().replace('\\', "/");
        c.collection_add(&coll, "Shoot", "registered").unwrap();
        c.replace_draft_stacks(
            &coll,
            &[storylight_catalog::NewDraftStack { name: None, files: ["a.cr3", "b.cr3", "c.cr3"].map(String::from).to_vec() }],
        )
        .unwrap();
        let dng = dir.join("b-SL-HDR.dng");
        std::fs::write(&dng, b"a merged picture").unwrap();
        // The row the collection scan would have made for it.
        c.set_flag(&storylight_ingest::location::File::parse(&pathkey::from_path(&dng)).unwrap(), 1, Actor::User, storylight_catalog::SeqId::next()).unwrap();
        let req = Request {
            collection: coll.clone(),
            bracket: "a.cr3".into(),
            files: ["a.cr3", "b.cr3", "c.cr3"].iter().map(|n| dir.join(n)).collect(),
            base: dir.join("b.cr3"),
            actor: Actor::User,
        };
        write_recipe("m-hdr-d1", &req, &dng, None, None);
        c.hdr_mosaic_put("m-hdr-d1", "{}", "{}", &[0, 0]).unwrap();
        let msg = Message::backend(FINISH, json!({ "collection": coll, "base": "b.cr3", "file": "b-SL-HDR.dng", "by": "m-hdr-d1" }));
        finish(&c, &msg).unwrap();
        Merged { c, dng, _cache, root }
    }

    /// #629: the recipe names the engine that made the merge and what its noise matching did, so a merge
    /// made by another engine can be told from one made by this.
    /// #1075: a merge is found by the path of the file it made, or of a raw it was made from (the newest one then), as long as it still has a mosaic.
    #[test]
    fn a_merge_is_found_by_the_path_of_its_output_or_of_a_raw() {
        let root = std::env::temp_dir().join(format!("storylight-hdr-bypath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let c = cat("bypath");
        let req = Request { collection: "C:/shoot".into(), bracket: "a.cr3".into(), files: vec!["C:/shoot/a.cr3".into(), "C:/shoot/b.cr3".into()], base: "C:/shoot/b.cr3".into(), actor: Actor::User };
        for (by, out) in [("ui:1", "C:/shoot/b-SL-HDR.dng"), ("ui:2", "C:/shoot/b-SL-HDR-2.dng")] {
            write_recipe(by, &req, Path::new(out), None, None);
            c.hdr_mosaic_put(by, "{}", "[]", &[]).unwrap();
        }
        assert_eq!(merge_for_path(&c, "C:\\shoot\\b-SL-HDR.dng").as_deref(), Some("ui:1"), "the output, however it is spelled");
        assert_eq!(merge_for_path(&c, "C:/shoot/b-SL-HDR-2.dng").as_deref(), Some("ui:2"));
        assert_eq!(merge_for_path(&c, "C:/shoot/a.cr3").as_deref(), Some("ui:2"), "a raw: the newest merge of it");
        assert_eq!(merge_for_path(&c, "C:/shoot/other.cr3"), None);
        c.hdr_mosaic_delete("ui:2").unwrap();
        assert_eq!(merge_for_path(&c, "C:/shoot/a.cr3").as_deref(), Some("ui:1"), "an undone merge is not found");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_recipe_records_the_engine_and_the_noise_matching() {
        let root = std::env::temp_dir().join(format!("storylight-hdr-recipe-noise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let req = Request { collection: "C:/shoot".into(), bracket: "a.cr3".into(), files: vec!["a.cr3".into(), "b.cr3".into()], base: "b.cr3".into(), actor: Actor::User };
        let noise = hdr::NoiseMatch {
            quads: 1234,
            bins: vec![hdr::BinMatch { stop: -8, band: 0, samples: 500, ratio_before: 2.8, ratio_after: 1.2, alpha: 0.6 }],
            edge_before: 1.0,
            edge_after: 0.99,
        };
        write_recipe("m-recipe-noise", &req, Path::new("C:/shoot/b-SL-HDR.dng"), None, Some(&noise));
        let v: Value = serde_json::from_slice(&std::fs::read(recipe_path("m-recipe-noise")).unwrap()).unwrap();
        assert_eq!(v["engine"], json!(format!("{:016x}", hdr::ENGINE_ID)));
        assert_eq!(v["noise_match"]["base_only_quads"], json!(1234));
        assert_eq!(v["noise_match"]["levels"][0]["stop"], json!(-8));
        assert!((v["noise_match"]["edge_crispness"].as_f64().unwrap() - 0.99).abs() < 1e-6);
        // a merge with nothing to say about it still names its engine
        write_recipe("m-recipe-plain", &req, Path::new("C:/shoot/b-SL-HDR.dng"), None, None);
        let v: Value = serde_json::from_slice(&std::fs::read(recipe_path("m-recipe-plain")).unwrap()).unwrap();
        assert!(v.get("engine").is_some() && v.get("noise_match").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The files of the stack the merge's Base is in.
    fn stack(m: &Merged) -> Vec<String> {
        let coll = m.dng.parent().unwrap().to_string_lossy().replace('\\', "/");
        m.c.stacks_of(&coll).unwrap().into_iter().find(|p| p.files.iter().any(|f| f == "b.cr3")).map(|p| p.files).unwrap_or_default()
    }

    fn undo_msg(confirmed: Option<bool>) -> Message {
        let mut p = json!({ "scope": "library" });
        if let Some(c) = confirmed {
            p["confirmed"] = json!(c);
        }
        Message::backend(history::UNDO, p)
    }

    /// D1: undoing a merge sends its file to the Recycle Bin, so the history asks first; nothing is touched
    /// until the answer is yes, and a yes recycles the file (never deletes it for good, #55) and forgets its row.
    #[test]
    fn undo_asks_before_it_takes_the_merged_file_and_a_yes_sends_it_to_the_bin() {
        let m = merged("undo");
        let asked = history::handle(&m.c, &undo_msg(None), false).unwrap();
        assert_eq!(asked["status"], "confirm", "{asked}");
        assert_eq!(asked["label"], "HDR merge");
        assert_eq!(asked["file"], "b-SL-HDR.dng", "the dialog can name what it deletes");
        assert!(m.dng.exists(), "asking changes nothing");
        assert!(m.c.hdr_mosaic_get("m-hdr-d1").unwrap().is_some(), "asking does not take the mosaic either");
        assert!(stack(&m).iter().any(|f| f == "b-SL-HDR.dng"));
        assert!(m.c.photo_exists(&storylight_ingest::location::File::parse(&pathkey::from_path(&m.dng)).unwrap()).unwrap());
        assert_eq!(m.c.history_list("library", 10).unwrap().len(), 1);

        let declined = history::handle(&m.c, &undo_msg(Some(false)), false).unwrap();
        assert_eq!(declined["status"], "confirm", "a sender that says no is asked again, not obeyed");
        assert!(m.dng.exists());

        let done = history::handle(&m.c, &undo_msg(Some(true)), false).unwrap();
        assert_eq!(done["status"], "applied", "{done}");
        assert_eq!(done["recycled"], m.dng.to_string_lossy().as_ref());
        assert!(!m.dng.exists(), "gone from the collection");
        let in_bin = std::env::temp_dir().join("sl-test-bin").join(format!("{}-b-SL-HDR.dng", std::process::id()));
        assert!(in_bin.is_file(), "it went to the bin (the test's), not out of existence");
        let _ = std::fs::remove_file(&in_bin);
        assert!(!m.c.photo_exists(&storylight_ingest::location::File::parse(&pathkey::from_path(&m.dng)).unwrap()).unwrap(), "its row is gone");
        assert!(m.c.hdr_mosaic_get("m-hdr-d1").unwrap().is_none(), "and so is its mosaic: the merge is gone, there is nothing to edit");
        assert!(!stack(&m).iter().any(|f| f == "b-SL-HDR.dng"), "and it left the stack");
        let _ = std::fs::remove_dir_all(&m.root);
    }

    /// Undoing anything else is not asked about.
    #[test]
    fn undoing_something_else_is_not_asked_about() {
        let c = cat("other");
        c.collection_add(COLL, "Shoot", "registered").unwrap();
        crate::commands::flag::set(&c, "m1", &["e:/photography/shoot/a.cr3".to_string()], 1, Actor::User, storylight_catalog::SeqId::next()).unwrap();
        let r = history::handle(&c, &undo_msg(None), false).unwrap();
        assert_eq!(r["status"], "applied", "{r}");
    }

    /// The conflict the plan asks for (mirroring the dissolve one): if the merged file was moved out
    /// of its collection since, the undo is a conflict, not a ghost; nothing is deleted.
    #[test]
    fn undoing_a_merge_after_its_file_moved_is_a_conflict_and_deletes_nothing() {
        let m = merged("moved");
        let coll = m.dng.parent().unwrap().to_string_lossy().replace('\\', "/");
        m.c.collection_adopt_files(&coll, &format!("{coll}-moved"), "Moved", &["b-SL-HDR.dng".to_string()]).unwrap();
        let r = history::handle(&m.c, &undo_msg(Some(true)), false).unwrap();
        assert_eq!(r["status"], "conflict", "{r}");
        assert!(m.dng.exists(), "a conflict deletes nothing");
        let _ = std::fs::remove_dir_all(&m.root);
    }

    /// Redo makes the merge again from its recipe, as a task, and the step after it redoes the
    /// entry once the file and its row exist again (the stack edit first would name a member whose
    /// row is gone). The fixture's frames are not raws, so the task ends as an error: what is
    /// checked is that redo starts a task and lets go of the one-merge-at-a-time lock, and that the
    /// closing step redoes the entry however the scan grouped the new file.
    #[test]
    fn redo_makes_the_merge_again_and_the_step_after_it_redoes_the_entry() {
        for scan_grouped_it in [false, true] {
            let m = merged(if scan_grouped_it { "redo-grouped" } else { "redo-loose" });
            let coll = m.dng.parent().unwrap().to_string_lossy().replace('\\', "/");
            assert_eq!(history::handle(&m.c, &undo_msg(Some(true)), false).unwrap()["status"], "applied");
            let redo = Message::backend(history::REDO, json!({ "scope": "library" }));
            let r = history::handle(&m.c, &redo, true).unwrap();
            assert_eq!(r["status"], "working", "{r}");
            assert!(!stack(&m).iter().any(|f| f == "b-SL-HDR.dng"), "not back in the stack until the file is");
            let task = r["task"].as_u64().expect("a task that repeats the merge");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while tasks::list().iter().any(|t| t.id == task && t.state == "running") {
                assert!(std::time::Instant::now() < deadline, "the task did not end");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(!RUNNING.load(Ordering::SeqCst), "the lock is released when the task ends");

            // What the job leaves when it succeeds: the file, its row (the scan's), maybe the scan's grouping.
            std::fs::write(&m.dng, b"a merged picture, again").unwrap();
            m.c.set_flag(&storylight_ingest::location::File::parse(&pathkey::from_path(&m.dng)).unwrap(), 1, Actor::User, storylight_catalog::SeqId::next()).unwrap();
            if scan_grouped_it {
                let uuid = m.c.stacks_of(&coll).unwrap().into_iter().find(|p| p.files.iter().any(|f| f == "b.cr3")).unwrap().uuid;
                let mut images = stack(&m);
                images.push("b-SL-HDR.dng".into());
                m.c.transaction(|tx| tx.update_stack(Some(&uuid), Some(&images), Actor::Algorithm, Some(&coll)).map(|_| ())).unwrap();
            }
            let end = Message::backend(
                FINISH,
                json!({ "collection": coll, "base": "b.cr3", "file": "b-SL-HDR.dng", "by": "m-hdr-d1", "redo": true, "scope": "library" }),
            );
            assert_eq!(finish(&m.c, &end).unwrap()["status"], "applied");
            assert!(stack(&m).iter().any(|f| f == "b-SL-HDR.dng"), "back in its stack");
            assert_eq!(m.c.transaction(|tx| tx.history_undo_next("library")).unwrap().map(|e| e.label), Some("HDR merge".to_string()), "the entry is applied again, so undo finds it");
            let _ = std::fs::remove_dir_all(&m.root);
        }
    }

    /// The whole merge on real raws, through the task body and the lane step: three frames of
    /// a real bracket (the folder in `STORYLIGHT_HDR_SET_DIR`), copied to a scratch folder; run by hand with
    /// `cargo test -p storylight -- --ignored a_real_bracket`. It is not in the default run (it
    /// needs the files, about 15 s and 600 MB of disk).
    /// #723 step 6, the measure: how long a merge of the bracket takes at full size and with every `k`th Bayer quad kept
    /// in each direction (a preview-sized merge), and where the time goes. By hand: `--ignored --nocapture`.
    #[test]
    #[ignore = "needs a real bracket in STORYLIGHT_HDR_PROBE_DIR; run by hand"]
    fn probe_how_long_a_preview_merge_takes() {
        let Some(dir) = std::env::var_os("STORYLIGHT_HDR_PROBE_DIR").map(PathBuf::from) else {
            eprintln!("set STORYLIGHT_HDR_PROBE_DIR to the bracket's folder; nothing to run");
            return;
        };
        let files: Vec<PathBuf> = ["_T1A8101.CR3", "_T1A8102.CR3", "_T1A8103.CR3"].iter().map(|n| dir.join(n)).collect();
        if !files.iter().all(|f| f.exists()) {
            eprintln!("the bracket is not on this machine; nothing to run");
            return;
        }
        let t = std::time::Instant::now();
        let loaded: Vec<Src> = files.iter().map(|f| load(f).unwrap().0).collect();
        eprintln!("PROBE6 load three raws: {:.2} s ({}x{})", t.elapsed().as_secs_f64(), loaded[0].raw.width, loaded[0].raw.height);
        for k in [1usize, 2, 4] {
            let frames: Vec<Src> = loaded.iter().map(|s| s.reduced(k).unwrap()).collect();
            let (w, h) = (frames[0].raw.width, frames[0].raw.height);
            let t = std::time::Instant::now();
            let mut last = std::time::Instant::now();
            let run = hdr::merge_set(frames, 0, false, &CancelFlag::default(), &mut |stage, _| {
                eprintln!("PROBE6   k={k} stage {stage}: {:.2} s", last.elapsed().as_secs_f64());
                last = std::time::Instant::now();
            })
            .unwrap();
            let total = t.elapsed().as_secs_f64();
            let t2 = std::time::Instant::now();
            let mut run = run;
            let samples = std::mem::take(&mut run.merged.e);
            let merged_raw = hdr::merged_raw(&run.frames[0].raw, samples);
            let _ = hdr::preview(&merged_raw, 0.0).unwrap();
            eprintln!("PROBE6 k={k} ({w}x{h}): merge_set {total:.2} s, merged raw + preview picture {:.2} s", t2.elapsed().as_secs_f64());
        }
    }

    /// #723 step 8, the measure: which of the merged picture's routes is soft? Mean gradient (Sobel, luma, whole picture)
    /// of the same view at 1024 px from: the merged DNG's thumbnail route (what the HDR screen shows), the Base CR3's
    /// thumbnail route, and the merge's own half-size picture of each (`hdr::preview`, where a soft merge shows). Writes
    /// the 100% crops beside. By hand: `SL_PROBE_OUT=<folder>`.
    #[test]
    #[ignore = "needs a real bracket in STORYLIGHT_HDR_PROBE_DIR; run by hand"]
    fn probe_which_picture_of_the_merge_is_soft() {
        let Some(dir) = std::env::var_os("STORYLIGHT_HDR_PROBE_DIR").map(PathBuf::from) else {
            eprintln!("set STORYLIGHT_HDR_PROBE_DIR to the bracket's folder; nothing to run");
            return;
        };
        let (dng, base) = (dir.join("_t1a8101-SL-HDR.dng"), dir.join("_T1A8101.CR3"));
        if !dng.exists() || !base.exists() {
            eprintln!("the bracket is not on this machine; nothing to run");
            return;
        }
        let out = PathBuf::from(std::env::var("SL_PROBE_OUT").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
        std::fs::create_dir_all(&out).unwrap();
        let grad = |img: &image::RgbImage| -> f64 {
            let g = image::imageops::grayscale(img);
            let (w, h) = (g.width() as i32, g.height() as i32);
            let at = |x: i32, y: i32| g.get_pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32).0[0] as f64;
            let mut sum = 0.0;
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x - 1, y) - at(x - 1, y + 1);
                    let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1);
                    sum += (gx * gx + gy * gy).sqrt();
                }
            }
            sum / ((w - 2) * (h - 2)) as f64
        };
        let means = |img: &image::RgbImage| -> [f64; 3] {
            let mut m = [0.0; 3];
            for p in img.pixels() {
                for c in 0..3 {
                    m[c] += p.0[c] as f64;
                }
            }
            let n = (img.width() * img.height()) as f64;
            [m[0] / n, m[1] / n, m[2] / n]
        };
        let to_1024 = |img: image::RgbImage| -> image::RgbImage {
            let long = img.width().max(img.height()) as f32;
            let k = 1024.0 / long;
            image::imageops::resize(&img, (img.width() as f32 * k) as u32, (img.height() as f32 * k) as u32, image::imageops::FilterType::Lanczos3)
        };
        let mut report = |name: &str, img: &image::RgbImage| {
            let m = means(img);
            eprintln!("PROBE {name:<28} {}x{}  gradient {:.2}  mean RGB {:.0},{:.0},{:.0}", img.width(), img.height(), grad(img), m[0], m[1], m[2]);
            img.save(out.join(format!("probe_{name}.jpg"))).unwrap();
        };
        for (name, path) in [("merged_thumb_route", &dng), ("base_thumb_route", &base)] {
            let jpeg = storylight_ingest::thumbnail_jpeg(&path.to_string_lossy(), 1024).expect("thumbnail");
            let pic = image::load_from_memory(&jpeg).unwrap().to_rgb8();
            report(name, &pic);
            // the screen asks for 1024: a picture of 1024 on its long edge, not a 120 px thumbnail scaled up (#723)
            assert!(pic.width().max(pic.height()) >= 1000, "{name}: {}x{}", pic.width(), pic.height());
        }
        // Develop's own render of each (the app's render path, in a scratch catalog and cache)
        {
            let root = std::env::temp_dir().join(format!("sl-probe723-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
            let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
            for (name, path) in [("merged_develop_render", &dng), ("base_develop_render", &base)] {
                match crate::rendered::render(&cat, &pathkey::from_path(path), 1024) {
                    Ok((bytes, _)) => report(name, &image::load_from_memory(&bytes).unwrap().to_rgb8()),
                    Err(e) => eprintln!("PROBE {name}: render failed: {e}"),
                }
            }
            let _ = std::fs::remove_dir_all(&root);
        }
        for (name, path) in [("merged_half_preview", &dng), ("base_half_preview", &base)] {
            // decoded as Develop decodes it: a float raw's BaselineExposure stays on the decode, and Develop applies it
            let (raw, _) = storylight_pipeline::rawread::decode_chunked(path, &CancelFlag::default()).expect("decode");
            let stops = raw.dng_tags.get(&50730).and_then(|v| v.get_f32(0).ok().flatten()).filter(|_| matches!(raw.data, rawler::RawImageData::Float(_))).unwrap_or(0.0);
            eprintln!("PROBE {name}: BaselineExposure {stops:+.3} stops");
            let pic = hdr::preview(&raw, stops).expect("preview");
            report(&format!("{name}_full"), &pic);
            report(name, &to_1024(pic));
        }
    }

    #[test]
    #[ignore = "needs real raws in STORYLIGHT_HDR_SET_DIR; run by hand"]
    fn a_real_bracket_merges_registers_and_is_one_history_entry() {
        let Some(src) = std::env::var_os("STORYLIGHT_HDR_SET_DIR").map(PathBuf::from) else {
            eprintln!("set STORYLIGHT_HDR_SET_DIR to the bracket's folder; nothing to run");
            return;
        };
        let names = ["_T1A9034.CR3", "_T1A9035.CR3", "_T1A9036.CR3"];
        if !names.iter().all(|n| src.join(n).exists()) {
            eprintln!("the set is not in that folder; nothing to run");
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-hdrmerge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("shoot");
        std::fs::create_dir_all(&dir).unwrap();
        for n in names {
            std::fs::copy(src.join(n), dir.join(n)).unwrap();
        }
        // Everything the merge keeps in the app's local data (the recipe, the thumbnails) goes to the scratch folder.
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let (cat, _) = Catalog::open_at(&root.join("catalog.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let collection = dir.to_string_lossy().replace('\\', "/");
        cat.collection_add(&collection, "shoot", "registered").unwrap();
        crate::library_cmds::scan_now(&cat, &collection, None).unwrap();
        let _turn = crate::commands::GLOBAL_BUS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _receivers = crate::commands::init_on(storylight_bus::bus(), cat.clone());

        let files: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
        let req = Request { collection: collection.clone(), bracket: names[0].into(), files: files.clone(), base: files[0].clone(), actor: Actor::User };
        let task = tasks::spawn_job_task(
            tasks::Spec { kind: "hdr-merge", label: "test".into(), resource: tasks::Resource::IndexCpu, class: tasks::Class::Action, total: 13, writes_disk: false, },
            move |task| job(task, &req, "test-merge-1", Mode::Record),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        let detail = loop {
            let t = tasks::list().into_iter().find(|t| t.id == task).expect("the task is registered");
            if t.state != "running" {
                assert_eq!(t.state, "done", "{}", t.detail);
                break t.detail;
            }
            assert!(std::time::Instant::now() < deadline, "the merge did not finish");
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let dng = PathBuf::from(&detail);
        {
            // packed (#628): the file is far smaller than the 32-bit float plane (8192 x 5464 x 4 bytes) and rawler reads it
            let size = std::fs::metadata(&dng).unwrap().len();
            let raw = rawler::decode_file(&dng).expect("rawler reads the packed merge");
            let plane = (raw.width * raw.height * 4) as u64;
            eprintln!("PACKED FILE {size} bytes, a 32-bit plane would be {plane}");
            assert!(size * 2 < plane, "packed: {size} against {plane}");
            let rawler::RawImageData::Float(samples) = &raw.data else { panic!("a float raster") };
            // rawler's Develop-path decode and our own read of the tiles agree on every sample
            let (w, h, ours) = storylight_pipeline::dngpack::read_packed(&std::fs::read(&dng).unwrap()).expect("a packed plane");
            assert_eq!((w, h), (raw.width, raw.height));
            assert!(samples.iter().zip(&ours).all(|(a, b)| a == b), "rawler reads what was written");
        }
        assert_eq!(dng.file_name().unwrap().to_string_lossy(), "_T1A9034-SL-HDR.dng", "named after the Base, next to the sources");
        assert!(dng.exists() && dng.parent() == Some(dir.as_path()));
        let back = rawler::decode_file(&dng).expect("rawler reads the file back");
        let rawler::RawImageData::Float(samples) = &back.data else { panic!("float") };
        let max = samples.iter().copied().fold(f32::MIN, f32::max);
        assert!((max - 1.0).abs() < 1e-3, "scaled to the merge's ceiling: {max}");
        // The library can draw it: the thumbnail path reads the picture embedded in the DNG, so the
        // screen's picture and the grid's tile are the merge's own preview, not black.
        let jpeg = storylight_ingest::thumbnail_cached(&pathkey::from_path(&dng), 420).expect("a thumbnail of the merged DNG");
        let tile = image::load_from_memory(&jpeg).expect("a JPEG").to_luma8();
        let mean = tile.pixels().map(|p| p.0[0] as f64).sum::<f64>() / tile.pixels().len() as f64;
        assert!(tile.width() > 100 && mean > 20.0, "a picture, not black: {}x{} mean {mean}", tile.width(), tile.height());
        // What the screen asks for afterwards: the file and its Problems picture, with the shares.
        let got = match get(&Message::backend("hdr.merge.get", json!({ "by": "test-merge-1" }))).unwrap() {
            Run::Done(v) => v,
            _ => panic!("hdr.merge.get answers at once"),
        };
        assert_eq!(got["file_leaf"], json!(dng.file_name().unwrap().to_string_lossy()), "the reply names the file it made");
        let problems = &got["problems"];
        let image = PathBuf::from(problems["image"].as_str().expect("a Problems picture"));
        assert!(image.exists());
        eprintln!("PROBLEMS clipped {} crushed {} moved {} other {}", problems["clipped"], problems["crushed"], problems["moved"], problems["other"]);
        if let Ok(keep) = std::env::var("STORYLIGHT_KEEP_PROBLEMS") {
            let _ = std::fs::copy(&image, keep);
        }
        // The merge made its mosaic (#626 4c): regions to edit, kept under the merge's id.
        let row = cat.hdr_mosaic_get("test-merge-1").unwrap().expect("the merge kept a mosaic");
        let mosaic = storylight_pipeline::hdr_regions::Mosaic::from_parts(&row.meta, &row.regions, &row.label).expect("the stored mosaic reads back");
        let active = mosaic.active().count();
        eprintln!("MOSAIC {} tiles, {active} regions, {} bytes of meta, {} of regions, {} of label map", mosaic.tiles, row.meta.len(), row.regions.len(), row.label.len());
        assert!((1..=40).contains(&active) && mosaic.sources == 3, "{active} regions, {} exposures", mosaic.sources);
        // The Eligibility tab's reads (#626 4c-3): open the Draft (a task), render it, edit a choice, render again.
        {
            use crate::commands::hdr_mosaic as tab;
            let ask = |topic: &str, payload: Value| Message::backend(topic, payload);
            let bus = storylight_bus::bus();
            let call = |run: fn(&crate::commands::Ctx) -> Result<Run, String>, msg: &Message| -> Value {
                match run(&crate::commands::Ctx { cat: &cat, msg, bus }).expect("the read answers") {
                    Run::Done(v) => v,
                    _ => panic!("a read answers at once"),
                }
            };
            let opened = call(tab::open, &ask(tab::OPEN, json!({ "merge": "test-merge-1" })));
            let draft_task = opened["task"].as_u64().expect("the Draft is made by a task");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
            loop {
                let t = tasks::list().into_iter().find(|t| t.id == draft_task).expect("the Draft task is registered");
                if t.state != "running" {
                    assert_eq!(t.state, "done", "{}", t.detail);
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "the Draft did not finish");
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            assert_eq!(call(tab::open, &ask(tab::OPEN, json!({ "merge": "test-merge-1" })))["ready"], json!(true), "opened again at once");
            let got = call(tab::get, &ask(tab::GET, json!({ "merge": "test-merge-1" })));
            assert_eq!((got["ready"].clone(), got["sources"].clone()), (json!(true), json!(3)));
            let first = call(tab::render, &ask(tab::RENDER, json!({ "merge": "test-merge-1" })));
            let first_path = PathBuf::from(first["image"].as_str().expect("a picture"));
            let first_bytes = std::fs::read(&first_path).unwrap();
            eprintln!("DRAFT {}x{}, {} bytes", first["width"], first["height"], first_bytes.len());
            assert!(first_bytes.len() > 20_000, "a picture, not a stub");
            // exclude an exposure where another still counts: the Draft changes, and the old picture is replaced
            let edit = mosaic.active().find_map(|r| (1..mosaic.sources).find(|&s| mosaic.region_usable(r, s) && mosaic.region_usable(r, 0)).map(|s| (r.id, s)));
            if let Some((region, source)) = edit {
                let change = crate::commands::hdr_region::change("test-merge-1".into(), crate::commands::hdr_region::Edit::Choice { region, source, choice: storylight_pipeline::hdr_regions::Choice::Exclude }, Actor::User);
                crate::commands::apply_change(&cat, crate::commands::hdr_region::TOPIC, "test-edit-1", change).expect("the edit is made");
                let second = call(tab::render, &ask(tab::RENDER, json!({ "merge": "test-merge-1", "selected": region })));
                let second_path = PathBuf::from(second["image"].as_str().unwrap());
                assert_ne!(std::fs::read(&second_path).unwrap(), first_bytes, "excluding an exposure changes the Draft (and outlines the region)");
                assert!(!first_path.exists(), "the picture before it is gone");
                // the clean crop of the region (no outline): a smaller picture than the Draft, a file
                let crop = call(tab::render, &ask(tab::RENDER, json!({ "merge": "test-merge-1", "selected": region, "crop": true })));
                let crop_path = PathBuf::from(crop["image"].as_str().expect("a crop"));
                assert!(crop_path.exists() && crop["width"].as_u64().unwrap() >= 120, "{crop}");
                assert!(crop["width"].as_u64().unwrap() * crop["height"].as_u64().unwrap() <= second["width"].as_u64().unwrap() * second["height"].as_u64().unwrap(), "no bigger than the Draft: {crop}");
                // #1075: an agent finds this merge, which it did not make, by the saved file's path or a raw's
                for path in [dng.to_string_lossy().into_owned(), files[1].to_string_lossy().into_owned()] {
                    let found = call(tab::get, &ask(tab::GET, json!({ "path": path, "actor": "assistant" })));
                    assert_eq!(found["merge"], json!("test-merge-1"), "{path}: {found}");
                }
                // The saved picture follows the choice when asked (#626 4c): behind, made again, no longer behind.
                let behind = |cat: &Catalog| call(tab::get, &ask(tab::GET, json!({ "merge": "test-merge-1" })))["behind"].clone();
                assert_eq!(behind(&cat), json!(true), "the file was made before the Exclude");
                let saved_before = std::fs::read(&dng).unwrap();
                let queued = call(super::render, &ask(super::RENDER, json!({ "merge": "test-merge-1" })));
                let render_task = queued["task"].as_u64().expect("the picture is made by a task");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
                loop {
                    let t = tasks::list().into_iter().find(|t| t.id == render_task).expect("the task is registered");
                    if t.state != "running" {
                        assert_eq!(t.state, "done", "{}", t.detail);
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline, "the picture was not made in time");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                assert_ne!(std::fs::read(&dng).unwrap(), saved_before, "the saved DNG changed: the exposure is out of that region");
                assert_eq!(behind(&cat), json!(false), "the file now matches the choices");
                let back = crate::commands::hdr_region::change("test-merge-1".into(), crate::commands::hdr_region::Edit::Choice { region, source, choice: storylight_pipeline::hdr_regions::Choice::Auto }, Actor::User);
                crate::commands::apply_change(&cat, crate::commands::hdr_region::TOPIC, "test-edit-2", back).expect("the edit is made");
                assert_eq!(behind(&cat), json!(true), "back to Auto leaves the file behind again");
                // Contribution (4d): a bias on the Base in that region moves its typical share up, the file is behind again
                let share = |cat: &Catalog| {
                    let got = call(tab::get, &ask(tab::GET, json!({ "merge": "test-merge-1" })));
                    let at = got["regions"].as_array().unwrap().iter().position(|r| r["id"] == json!(region)).unwrap();
                    got["weights"][at][0].as_f64().expect("the Draft is open, so the typical weights are there")
                };
                let before = share(&cat);
                let weighted = crate::commands::hdr_region::change("test-merge-1".into(), crate::commands::hdr_region::Edit::Bias { region, source: 0, bias: 4.0 }, Actor::User);
                crate::commands::apply_change(&cat, crate::commands::hdr_region::TOPIC, "test-edit-3", weighted).expect("the bias is set");
                let after = share(&cat);
                assert!(after > before, "x4 on the Base raises its typical share in the region: {before} -> {after}");
                let reset = crate::commands::hdr_region::change("test-merge-1".into(), crate::commands::hdr_region::Edit::ResetBias { region: None }, Actor::User);
                crate::commands::apply_change(&cat, crate::commands::hdr_region::TOPIC, "test-edit-4", reset).expect("reset");
                assert!((share(&cat) - before).abs() < 1e-9, "reset all puts the shares back");
            }
        }
        // One history entry, "HDR merge", and the file is in the stack its Base is in.
        let entries = cat.history_list("library", 10).unwrap();
        assert!(entries.iter().any(|e| e.label == "HDR merge"), "{:?}", entries.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
        let stacks = cat.stacks_of(&collection).unwrap();
        let mine = stacks.iter().find(|p| p.files.iter().any(|f| f == names[0])).expect("the Base is in a stack");
        assert!(mine.files.iter().any(|f| f == "_T1A9034-SL-HDR.dng"), "{:?}", mine.files);

        // The four region edits above are the newest entries: undoing them is plain (nothing is deleted), and the merge is next.
        for _ in 0..4 {
            assert_eq!(history::handle(&cat, &Message::backend(history::UNDO, json!({ "scope": "library", "confirmed": false })), false).unwrap()["status"], "applied", "a region edit undoes without asking: {}", history::handle(&cat, &Message::backend(history::UNDO, json!({ "scope": "library", "confirmed": false })), false).map_or_else(|e| e, |v| v.to_string()));
        }
        assert!(dng.exists(), "the merge's file stays");

        // Undo (asked, then confirmed): the file goes to the bin and leaves the stack; redo makes it
        // again from the recipe, and the entry is back.
        let undo = |confirmed| Message::backend(history::UNDO, json!({ "scope": "library", "confirmed": confirmed }));
        assert_eq!(history::handle(&cat, &undo(false), false).unwrap()["status"], "confirm");
        assert!(dng.exists());
        let undone = history::handle(&cat, &undo(true), false).unwrap();
        assert_eq!(undone["status"], "applied", "{undone}");
        assert!(!dng.exists(), "recycled");
        let r = history::handle(&cat, &Message::backend(history::REDO, json!({ "scope": "library" })), true).unwrap();
        assert_eq!(r["status"], "working", "{r}");
        let redo_task = r["task"].as_u64().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            let t = tasks::list().into_iter().find(|t| t.id == redo_task).unwrap();
            if t.state != "running" {
                assert_eq!(t.state, "done", "{}", t.detail);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the second merge did not finish");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(dng.exists(), "made again");
        let again = cat.stacks_of(&collection).unwrap().into_iter().find(|p| p.files.iter().any(|f| f == names[0])).unwrap();
        assert!(again.files.iter().any(|f| f == "_T1A9034-SL-HDR.dng"), "back in its stack: {:?}", again.files);
        assert_eq!(cat.transaction(|tx| tx.history_undo_next("library")).unwrap().map(|e| e.label), Some("HDR merge".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }
}

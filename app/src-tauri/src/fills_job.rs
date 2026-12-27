//! Remove's fills (#913 3b-2b): the job that turns the open photo's list of spots into fills and hands them to the render thread.
//!
//! The spots are stored on the photo's edit (`DevelopEdit::removals`, commands/remove.rs). When the list changes on the photo that is
//! open in Develop, or a photo opens with a list, [`sync`] starts one job task. The job asks the render thread for the working image's
//! frame, then for each model window it needs (`Msg::Crop`: the picture as developed, before any fill and before any slider), runs
//! the removal model (`Remover` keeps each spot's fill between runs, so a list that grew by one spot runs the model once), and sends the
//! finished patches back (`Msg::Fills`). The picture shows unfilled until they arrive. A newer list or another photo supersedes a job
//! that is still running: its result is dropped.
//!
//! The job works in the UPRIGHT picture, as the spots are stored, at the working image's own resolution (a Bayer raw's working image is
//! half the sensor's size): the fill is made once per spot there and drawn at 100 % and in export from the same patch.

use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{anyhow, bail, Result};
use image::RgbImage;
use serde_json::Value;
use sha2::{Digest, Sha256};
use storylight_pipeline::fills::{self, FillPatch};
use storylight_vision::provider::{OpenOptions, Want};
use storylight_vision::removals::{FillStore, Remover, Spot};
use storylight_vision::remove::{Filled, Lama, Window};
use tauri::Manager;

use crate::render::Msg;

/// The removal model as the app reads it: the registry's id for it, and the version a cached fill is tied to (a different model or a
/// changed window plan makes different fills, so it is part of every key).
pub const MODEL_ID: &str = "remove";
pub const MODEL_VERSION: &str = "lama-big-1";

/// The file the model is read from: the DirectML rewrite if there is one, else Carve's own file (CPU).
const DML_FILE: &str = "lama_dml.onnx";
const CPU_FILE: &str = "lama_fp32.onnx";

#[derive(Default)]
struct State {
    /// The photo whose list `key` names, and which job is the newest for it.
    photo: String,
    key: u64,
    gen: u64,
    /// The fills this photo's last runs made (per photo: another photo starts empty).
    remover: Option<(String, Remover)>,
    /// A list of fills is on the render thread's picture, so an empty list must take them back.
    drawn: bool,
    /// How many spots the list `key` names has (an empty list on a photo with none is nothing to compare).
    count: usize,
    /// The list `key` names, kept so that a new base (the deep-denoised picture arriving, #933) can start it again.
    list: Vec<Value>,
}

static STATE: Mutex<State> = Mutex::new(State { photo: String::new(), key: 0, gen: 0, remover: None, drawn: false, count: 0, list: Vec::new() });

/// One model session for the app, as the region models have: `Lama::run` takes `&mut self`, so the jobs of any photos take turns.
static LAMA: Mutex<Option<(bool, Lama)>> = Mutex::new(None);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is the removal model there? `Ok` or the reason, in the words the screen shows.
pub fn availability() -> Result<(), String> {
    let answer = availability_in(&storylight_library::subjects::model_dirs());
    if answer.is_err() {
        storylight_library::subjects::missing_model("the removal model");
    }
    answer
}

pub fn availability_in(dirs: &[std::path::PathBuf]) -> Result<(), String> {
    if dirs.iter().any(|d| d.join(DML_FILE).is_file() || d.join(CPU_FILE).is_file()) {
        Ok(())
    } else {
        let mb = storylight_vision::models::find("remove").map_or(0, |m| m.total_bytes()) as f64 / 1e6;
        Err(format!("Remove needs the removal model, a {mb:.0} MB download (models_download_run with id remove)."))
    }
}

/// [`availability_in`] for a call's `spots`: an empty list (which with mode set takes every spot away) needs no model, so it is never refused.
pub fn availability_for(spots: Option<&serde_json::Value>, dirs: &[std::path::PathBuf]) -> Result<(), String> {
    if spots.and_then(|s| s.as_array()).is_some_and(|a| a.is_empty()) {
        return Ok(());
    }
    availability_in(dirs)
}

fn model_file() -> Option<(std::path::PathBuf, bool)> {
    let dirs = storylight_library::subjects::model_dirs();
    dirs.iter().find(|d| d.join(DML_FILE).is_file()).map(|d| (d.join(DML_FILE), true)).or_else(|| dirs.iter().find(|d| d.join(CPU_FILE).is_file()).map(|d| (d.join(CPU_FILE), false)))
}

/// The key of a list on a photo: the photo, the model's version and every spot as stored.
pub fn list_key(photo: &str, removals: &[Value]) -> u64 {
    let mut h = Sha256::new();
    h.update(storylight_catalog::pathkey::canon(photo).as_bytes());
    h.update(MODEL_VERSION.as_bytes());
    for r in removals {
        h.update(r.to_string().as_bytes());
        h.update([0]);
    }
    let d = h.finalize();
    u64::from_le_bytes(d[..8].try_into().expect("eight bytes"))
}

/// A photo has just been loaded into the viewport: its picture has no fills on it (a load clears them), so whatever was made for the
/// last list is not there to compare with. The list its stored edit holds is started afresh.
pub fn opened(photo: &str, removals: &[Value]) {
    reset_for_open();
    sync(photo, removals);
}

/// The part of [`opened`] that is the state's: nothing compared yet, nothing drawn, and every job that was running superseded.
fn reset_for_open() {
    let mut s = state();
    s.key = 0;
    s.drawn = false;
    s.count = usize::MAX; // not yet compared
    s.gen += 1;
}

/// A slider edit arrived for the photo that is open: compare its list with the last one. An empty list on a photo that has none (nearly
/// every edit) returns at once.
pub fn sync_open(removals: &[Value]) {
    let photo = {
        let s = state();
        if s.photo.is_empty() || (removals.is_empty() && s.count == 0) {
            return;
        }
        s.photo.clone()
    };
    sync(&photo, removals);
}

/// Called for the photo that is open in Develop with the list its edit has now. Cheap when nothing changed: a slider move costs a compare.
pub fn sync(photo: &str, removals: &[Value]) {
    let key = list_key(photo, removals);
    let (gen, had) = {
        let mut s = state();
        if s.photo == photo && s.key == key {
            return;
        }
        if s.photo != photo {
            s.remover = None; // another photo: its fills are not this one's
        }
        s.photo = photo.to_string();
        s.key = key;
        s.list = removals.to_vec();
        s.count = removals.len();
        s.gen += 1;
        (s.gen, s.drawn)
    };
    let Some(app) = crate::viewport_app() else { return };
    let st = app.state::<crate::AppState>();
    if removals.is_empty() {
        if had {
            // the list was emptied: take the fills back at once
            let (tx, _rx) = tokio::sync::oneshot::channel();
            st.render.send(Msg::Fills { key, patches: Vec::new(), reply: tx });
            state().drawn = false;
        }
        return;
    }
    let (photo, list) = (photo.to_string(), removals.to_vec());
    let spec = crate::tasks::Spec {
        kind: "remove-fill",
        label: format!("Filling {} spot{}", list.len(), if list.len() == 1 { "" } else { "s" }),
        resource: crate::tasks::Resource::IndexCpu,
        class: crate::tasks::Class::Action,
        total: list.len(),
        writes_disk: false,
    };
    crate::tasks::spawn_job_task(spec, move |task| {
        crate::tasks::progress(task, 0);
        let said = run(&photo, &list, key, gen)?;
        crate::tasks::progress(task, list.len());
        Ok(said)
    });
}

/// The working image has just become the deep-denoised one (#933, the Tech Lead's 3699): the spots are filled again ONCE, from the denoised
/// picture, so a patch does not carry the noisy context's grain into a clean surrounding. Called from the render thread, which only spawns:
/// the work waits for Develop to be quiet and runs on the blocking pool. The fills of the noisy base stay in the disk cache (the remover's key
/// names the source pixels), so a photo taken back to the original draws them again with no model run.
pub fn base_changed() {
    tauri::async_runtime::spawn_blocking(|| {
        if has_list() && crate::develop_input::wait_for_quiet(&|| false) {
            redo_for_new_base();
        }
    });
}

fn has_list() -> bool {
    !state().list.is_empty()
}

/// Start the stored list again as if it were new (its key forgotten): the job reads the working image as it is now. Nothing for a photo with
/// no spots.
fn redo_for_new_base() {
    let (photo, list) = {
        let mut s = state();
        if s.photo.is_empty() || s.list.is_empty() {
            return;
        }
        s.key = 0;
        (s.photo.clone(), s.list.clone())
    };
    sync(&photo, &list);
}

fn current(gen: u64) -> bool {
    state().gen == gen
}

/// Hand the finished fills over only if this job is still the newest: an older list that finishes after a newer one never overwrites
/// it (the check and the send are under one hold of the state, so a newer list cannot slip in between). `send` is not called when
/// superseded. Answers whether it was.
fn finish(gen: u64, send: impl FnOnce()) -> bool {
    let s = state();
    if s.gen != gen {
        return false;
    }
    send();
    drop(s);
    true
}

fn app_state() -> Result<tauri::AppHandle> {
    crate::viewport_app().cloned().ok_or_else(|| anyhow!("the app is not ready"))
}

/// Runs the remover over a list with a model: the real one in the app, a stand-in in a test.
type ModelRun<'a> = dyn FnMut(&mut Remover, u32, u32, &[Spot], &mut dyn FnMut(Window) -> Result<RgbImage>) -> Result<Vec<Option<Arc<Filled>>>> + 'a;

/// The real model, through the app's one session.
fn real_model(remover: &mut Remover, w: u32, h: u32, spots: &[Spot], source: &mut dyn FnMut(Window) -> Result<RgbImage>) -> Result<Vec<Option<Arc<Filled>>>> {
    with_lama(|lama| remover.run(lama, w, h, spots, source))
}

/// The patches for `spots` on a photo whose working image is `frame` = (width, height, EXIF orientation, photosites a pixel): the model is
/// shown each window as `crop` gives it (stored pixels, linear, as developed before any fill), and `alive` going false ends the job at
/// the next window. The app's job and the export both come through here, so a spot is filled the same way in both.
fn patches_for(
    photo: &str,
    spots: &[Spot],
    frame: (u32, u32, u32, f32),
    crop: &mut dyn FnMut([u32; 4]) -> Result<(u32, u32, Vec<f32>)>,
    alive: &dyn Fn() -> bool,
    remover: &mut Remover,
    model: &mut ModelRun,
) -> Result<Vec<fills::FillPatch>> {
    let (sw, sh, orientation, _site) = frame;
    let (uw, uh) = if matches!(orientation, 5..=8) { (sh, sw) } else { (sw, sh) };
    // the windows the model was shown, so each patch can be put back into linear light with its own clip scale
    let scales: Mutex<Vec<((u32, u32, u32), f32)>> = Mutex::new(Vec::new());
    let mut source = |win: Window| -> Result<RgbImage> {
        if !alive() {
            bail!("superseded");
        }
        let upright = [win.x, win.y, win.size, win.size];
        let rect = fills::stored_rect(orientation, sw, sh, upright).ok_or_else(|| anyhow!("the window is outside the picture"))?;
        let (cw, ch, rgb) = crop(rect)?;
        let (tw, th, turned) = fills::turn_upright(orientation, cw, ch, &rgb);
        if (tw, th) != (win.size, win.size) {
            bail!("the crop is {tw} x {th}, not the window's {} square", win.size);
        }
        let (img, scale) = encode_window(tw, th, &turned);
        scales.lock().unwrap_or_else(|e| e.into_inner()).push(((win.x, win.y, win.size), scale));
        Ok(img)
    };
    let filled = model(remover, uw, uh, spots, &mut source)?;
    let scales = scales.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut patches = Vec::new();
    for (i, f) in filled.iter().enumerate() {
        let Some(f) = f else { continue };
        let w = f.window;
        let scale = scales.iter().rev().find(|(k, _)| *k == (w.x, w.y, w.size)).map_or(1.0, |(_, s)| *s);
        patches.push(patch_of(photo, &spots[i], f, scale, (uw, uh)));
    }
    Ok(patches)
}

/// An export's engine, loaded and edited, gets the photo's fills before it draws: the same model, windows and patches the app uses (and the
/// same disk cache, so a spot the app already filled costs a read). No spots: nothing happens. A missing model is an error, not an
/// export without the fills the user asked for.
pub fn apply_to_export(photo: &str, removals: &[Value], vp: &mut storylight_pipeline::Viewport) -> Result<()> {
    if removals.is_empty() {
        return Ok(());
    }
    availability().map_err(|e| anyhow!(e))?;
    let spots: Vec<Spot> = removals.iter().enumerate().map(|(i, v)| Spot::from_json(v).map_err(|e| anyhow!("spot {}: {e}", i + 1))).collect::<Result<_>>()?;
    let frame = vp.working_frame().ok_or_else(|| anyhow!("no picture is loaded"))?;
    let mut crop = |rect: [u32; 4]| -> Result<(u32, u32, Vec<f32>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        vp.crop_unedited(rect, move |r| {
            let _ = tx.send(r);
        })
        .ok_or_else(|| anyhow!("the window is outside the picture"))?;
        rx.recv().map_err(|_| anyhow!("the crop was dropped"))?
    };
    let mut remover = new_remover();
    let patches = patches_for(photo, &spots, frame, &mut crop, &|| true, &mut remover, &mut real_model)?;
    vp.set_fills(list_key(photo, removals), patches);
    Ok(())
}

/// The job: fill `list` on `photo` and send the patches. `gen` says which job is newest; a superseded one ends quietly.
fn run(photo: &str, list: &[Value], key: u64, gen: u64) -> Result<String> {
    availability().map_err(|e| anyhow!(e))?;
    let spots: Vec<Spot> = list.iter().enumerate().map(|(i, v)| Spot::from_json(v).map_err(|e| anyhow!("spot {}: {e}", i + 1))).collect::<Result<_>>()?;
    let app = app_state()?;
    let st = app.state::<crate::AppState>();
    let render = &st.render;
    let (tx, rx) = tokio::sync::oneshot::channel();
    render.send(Msg::Frame(tx));
    let frame = rx.blocking_recv().map_err(|_| anyhow!("the render thread went away"))?.map_err(|e| anyhow!(e))?;
    let mut crop = |rect: [u32; 4]| -> Result<(u32, u32, Vec<f32>)> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        render.send(Msg::Crop { rect, reply: tx });
        rx.blocking_recv().map_err(|_| anyhow!("the render thread did not answer the crop"))?.map_err(|e| anyhow!(e))
    };
    let patches = {
        let mut remover = {
            let mut s = state();
            match s.remover.take() {
                Some((p, r)) if p == photo => r,
                _ => new_remover(),
            }
        };
        let result = patches_for(photo, &spots, frame, &mut crop, &|| current(gen), &mut remover, &mut real_model);
        if current(gen) {
            state().remover = Some((photo.to_string(), remover));
        }
        result?
    };
    let n = patches.len();
    let mut sent = None;
    let applied = finish(gen, || {
        let (tx, rx) = tokio::sync::oneshot::channel();
        render.send(Msg::Fills { key, patches, reply: tx });
        sent = Some(rx);
    });
    if !applied {
        return Ok("superseded by a newer list".into());
    }
    if let Some(rx) = sent {
        rx.blocking_recv().map_err(|_| anyhow!("the render thread went away"))?.map_err(|e| anyhow!(e))?;
    }
    state().drawn = n > 0;
    sweep(&DiskStore::new().dir, CACHE_MAX_BYTES);
    Ok(format!("{n} spot{} filled", if n == 1 { "" } else { "s" }))
}

/// The fills kept on disk, in their own folder under the app's local data: one file a fill, named by the remover's key (which names the
/// source pixels, the spot, the window, the earlier fills and the model), so a changed photo or model is a miss and never a stale fill.
struct DiskStore {
    dir: std::path::PathBuf,
}

impl DiskStore {
    fn new() -> Self {
        DiskStore { dir: storylight_ingest::deepcache::folder(&storylight_ingest::localdata::local_data_dir()).join(CACHE_FOLDER) }
    }

    fn file(&self, key: &[u8; 32]) -> std::path::PathBuf {
        self.dir.join(format!("{}{CACHE_EXT}", storylight_vision::models::hex(key)))
    }
}

impl FillStore for DiskStore {
    fn get(&self, key: &[u8; 32]) -> Option<Option<Filled>> {
        storylight_vision::remove::fill_from_bytes(&std::fs::read(self.file(key)).ok()?)
    }

    fn put(&self, key: &[u8; 32], fill: &Option<Filled>) {
        // a cache: a failed write only costs the next session a model run
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let (to, tmp) = (self.file(key), self.dir.join(format!("{}.tmp", storylight_vision::models::hex(key))));
        if std::fs::write(&tmp, storylight_vision::remove::fill_to_bytes(fill)).is_ok() && std::fs::rename(&tmp, &to).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// The folder's name (a subfolder of the deep-denoise cache folder, #933), its files' ending, and how much the folder may hold.
const CACHE_FOLDER: &str = "fills";
const CACHE_EXT: &str = ".fill";
const CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Is `name` one of this cache's own files: 64 hex digits and the ending, nothing else?
fn is_cache_file(name: &str) -> bool {
    name.strip_suffix(CACHE_EXT).is_some_and(|stem| stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Trim the folder to `max_bytes`, oldest first, to 80 % of the cap. ONLY files that match [`is_cache_file`] are ever removed: a file
/// anyone else put in the folder (or the folder being pointed at the wrong place) is never touched. Returns (files removed, bytes freed).
fn sweep(dir: &std::path::Path, max_bytes: u64) -> (usize, u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 0) };
    let mut ours: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_str().is_some_and(is_cache_file))
        .filter_map(|e| {
            let md = e.metadata().ok().filter(|m| m.is_file())?;
            Some((md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), e.path()))
        })
        .collect();
    let total: u64 = ours.iter().map(|(_, n, _)| n).sum();
    if total <= max_bytes {
        return (0, 0);
    }
    ours.sort_by_key(|(t, _, _)| *t);
    let (mut left, target) = (total, max_bytes / 5 * 4);
    let (mut files, mut freed) = (0, 0);
    for (_, n, path) in ours {
        if left <= target {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            left -= n;
            files += 1;
            freed += n;
        }
    }
    (files, freed)
}

/// A remover for the removal model as it is now, with the on-disk store behind it.
fn new_remover() -> Remover {
    let mut r = Remover::with_model(MODEL_VERSION);
    r.set_store(Box::new(DiskStore::new()));
    r
}

/// Run `f` with the one model session, opening it on first use.
fn with_lama<R>(f: impl FnOnce(&mut Lama) -> Result<R>) -> Result<R> {
    let mut slot = LAMA.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let (path, dml) = model_file().ok_or_else(|| anyhow!("the removal model is not installed"))?;
        let want = if dml { Want::from_env() } else { Want::Cpu };
        let lama = std::panic::catch_unwind(|| Lama::open(&path, want, OpenOptions::default())).map_err(|_| anyhow!("the removal model crashed while opening"))??;
        *slot = Some((dml, lama));
    }
    let (_, lama) = slot.as_mut().expect("opened above");
    f(lama)
}

/// The sRGB byte the model is given for a linear value, and back.
fn srgb_encode(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn srgb_decode(b: u8) -> f32 {
    let s = f32::from(b) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// A window of linear floats as the model's 8-bit picture. A window with values above 1 (the working image is not clamped) is divided
/// by its largest value first, so highlights keep their shape instead of clipping flat; the divisor comes back to scale the fill up again.
/// (A dust spot inside a clipped area is the weak case: the model sees the clipped plateau, and the fill follows it.)
pub fn encode_window(w: u32, h: u32, rgb: &[f32]) -> (RgbImage, f32) {
    let max = rgb.iter().copied().fold(0.0f32, f32::max);
    let scale = if max.is_finite() && max > 1.0 { max } else { 1.0 };
    let mut img = RgbImage::new(w, h);
    for (i, p) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            p.0[c] = srgb_encode(rgb[i * 3 + c] / scale);
        }
    }
    (img, scale)
}

/// A fill as the render thread draws it: linear light again (times the window's clip scale), the box in the upright picture's fractions,
/// the grain seed from the photo and the spot's own bytes (shape, position, size, feather): another photo never shares grain, moving a spot
/// reseeds it, and a spot that did not change keeps its grain whatever happens to the others in the list.
fn patch_of(photo: &str, spot: &Spot, f: &Filled, scale: f32, (uw, uh): (u32, u32)) -> FillPatch {
    let w = f.window;
    let mut rgb = Vec::with_capacity((w.size * w.size * 3) as usize);
    for p in f.rgb.pixels() {
        rgb.extend(p.0.iter().map(|&b| srgb_decode(b) * scale));
    }
    let mut h = Sha256::new();
    h.update(storylight_catalog::pathkey::canon(photo).as_bytes());
    h.update(spot.key_bytes());
    let d = h.finalize();
    FillPatch {
        rect: [w.x as f32 / uw as f32, w.y as f32 / uh as f32, (w.x + w.size) as f32 / uw as f32, (w.y + w.size) as f32 / uh as f32],
        w: w.size,
        h: w.size,
        rgb,
        alpha: f.alpha.clone(),
        seed: u64::from_le_bytes(d[..8].try_into().expect("eight bytes")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state is the module's own and global: the tests that move it take turns.
    static TEST_LOCK: Mutex<()> = Mutex::new(());


    #[test]
    fn srgb_round_trips_to_a_byte() {
        for b in [0u8, 1, 10, 60, 128, 200, 255] {
            assert_eq!(srgb_encode(srgb_decode(b)), b, "byte {b}");
        }
    }

    /// The clip fix: a window with a value above 1 is divided by its largest before the encode, and the divisor is what the fill is
    /// multiplied by after: a bright plateau keeps its shape, an ordinary window is untouched.
    #[test]
    fn a_window_over_one_is_scaled_into_range_and_the_scale_comes_back() {
        let ordinary = vec![0.2f32; 4 * 4 * 3];
        let (img, scale) = encode_window(4, 4, &ordinary);
        assert_eq!(scale, 1.0);
        assert_eq!(img.get_pixel(0, 0).0[0], srgb_encode(0.2));
        let mut hot = ordinary.clone();
        hot[0] = 8.0;
        hot[3] = 4.0;
        let (img, scale) = encode_window(4, 4, &hot);
        assert_eq!(scale, 8.0);
        assert_eq!(img.get_pixel(0, 0).0[0], 255, "the brightest value is the top of the range, not clipped with the rest");
        assert!(img.get_pixel(1, 0).0[0] > 0 && img.get_pixel(1, 0).0[0] < 255);
        assert!(img.get_pixel(2, 0).0[0] < srgb_encode(0.2), "the ordinary values sit lower once the window is divided");
        let back = srgb_decode(img.get_pixel(0, 0).0[0]) * scale;
        assert!((back - 8.0).abs() < 1e-3, "{back}");
    }

    #[test]
    fn the_key_names_the_photo_the_model_and_every_spot() {
        let a = serde_json::json!({ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        let b = serde_json::json!({ "kind": "circle", "cx": 0.6, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        let k = list_key("C:/x/a.cr3", &[a.clone()]);
        assert_eq!(k, list_key("c:/x/a.cr3", &[a.clone()]), "the path is compared as the catalog does");
        assert_ne!(k, list_key("c:/x/b.cr3", &[a.clone()]), "another photo");
        assert_ne!(k, list_key("c:/x/a.cr3", &[b.clone()]), "another spot");
        assert_ne!(k, list_key("c:/x/a.cr3", &[a.clone(), b.clone()]), "one more spot");
        assert_ne!(list_key("c:/x/a.cr3", &[a.clone(), b.clone()]), list_key("c:/x/a.cr3", &[b, a]), "the order is the order they are filled in");
    }

    #[test]
    fn the_model_is_found_in_a_folder_or_said_to_be_missing() {
        let dir = std::env::temp_dir().join("sl-fills-job-models");
        let _ = std::fs::create_dir_all(&dir);
        assert!(availability_in(&[dir.clone()]).is_err() || dir.join(DML_FILE).exists() || dir.join(CPU_FILE).exists());
        let why = availability_in(&[std::path::PathBuf::from("c:/no-such-models-folder")]).unwrap_err();
        assert!(why.contains("removal model") && why.contains("models_download_run"), "{why}");
    }

    /// #913 3b-2b: a job that was superseded (a newer list or another photo opened) never applies its fills: an older list finishing
    /// after a newer one must not overwrite it, and the newest one does apply.
    #[test]
    fn a_superseded_job_never_applies_its_fills() {
        let _one_at_a_time = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let a = serde_json::json!({ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        let b = serde_json::json!({ "kind": "circle", "cx": 0.2, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        let old_gen = {
            let mut s = state();
            s.gen += 1; // the older list's job starts
            s.gen
        };
        {
            let mut s = state();
            s.gen += 1; // a newer list (as sync does) while the older still runs
            s.key = list_key("c:/x/a.cr3", &[a.clone(), b.clone()]);
        }
        let new_gen = state().gen;
        let mut applied = Vec::new();
        assert!(!finish(old_gen, || applied.push("old")), "the older job finished last and is dropped");
        assert!(finish(new_gen, || applied.push("new")), "the newest applies");
        assert_eq!(applied, ["new"]);
        assert!(!finish(old_gen, || applied.push("old again")));
        assert_eq!(applied, ["new"], "and an older one that comes after the newest is still dropped");
        // opening another photo supersedes whatever was running too
        let running = state().gen;
        reset_for_open();
        assert!(!finish(running, || applied.push("before the open")), "a job from before an open is dropped");
    }

    /// #933 (Tech Lead 3699): when the denoised working image arrives, the stored list is started again ONCE (a newer job; the key is the same list
    /// again), a photo with no spots starts nothing, and the same list sent again by an ordinary edit still does nothing.
    #[test]
    fn a_new_base_starts_the_stored_list_again_once() {
        let _one_at_a_time = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let a = serde_json::json!({ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        reset_for_open();
        sync("c:/x/newbase.cr3", &[a.clone()]);
        let (g0, key) = {
            let s = state();
            (s.gen, s.key)
        };
        sync("c:/x/newbase.cr3", &[a.clone()]);
        assert_eq!(state().gen, g0, "the same list again (any slider edit) does nothing");
        redo_for_new_base();
        let s = state();
        assert_eq!(s.gen, g0 + 1, "the denoised base starts the list again, once");
        assert_eq!(s.key, key, "it is the same list");
        drop(s);
        sync("c:/x/newbase.cr3", &[a.clone()]);
        assert_eq!(state().gen, g0 + 1, "and it has been done: the list is current again");
        // a photo with no spots: nothing to make again
        reset_for_open();
        sync("c:/x/nospots.cr3", &[]);
        let g1 = state().gen;
        redo_for_new_base();
        assert_eq!(state().gen, g1, "no spots, nothing started");
    }

    #[test]
    fn a_spot_keeps_its_grain_when_the_others_change_and_a_moved_spot_gets_new_grain() {
        let seed = |v: &serde_json::Value| {
            let spot = Spot::from_json(v).unwrap();
            let f = Filled { window: Window { x: 0, y: 0, size: 2 }, rgb: RgbImage::new(2, 2), alpha: vec![1.0; 4] };
            patch_of("c:/x/a.cr3", &spot, &f, 1.0, (100, 100)).seed
        };
        let a = serde_json::json!({ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        let moved = serde_json::json!({ "kind": "circle", "cx": 0.51, "cy": 0.5, "r": 0.01, "feather": 20.0 });
        assert_eq!(seed(&a), seed(&a.clone()), "the same spot, the same grain");
        assert_ne!(seed(&a), seed(&moved), "a moved spot is reseeded");
        let spot = Spot::from_json(&a).unwrap();
        let f = Filled { window: Window { x: 0, y: 0, size: 2 }, rgb: RgbImage::new(2, 2), alpha: vec![1.0; 4] };
        assert_ne!(patch_of("c:/x/a.cr3", &spot, &f, 1.0, (100, 100)).seed, patch_of("c:/x/b.cr3", &spot, &f, 1.0, (100, 100)).seed, "another photo, other grain");
    }

    /// #913 3b-2b-ii: the sweep takes only the cache's own files (64 hex digits and .fill), oldest first; anything else in the folder stays.
    #[test]
    fn the_sweep_only_ever_removes_files_with_the_caches_own_name() {
        let dir = std::env::temp_dir().join(format!("sl-fills-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ours = |n: u8| format!("{:064x}{CACHE_EXT}", n);
        let strangers = ["keep.txt".to_string(), "notes.fill".to_string(), format!("{:063x}{CACHE_EXT}", 1), format!("{:064X}{CACHE_EXT}", 0xABu8), format!("{:064x}.tmp", 3)];
        for name in strangers.iter().chain([ours(1), ours(2), ours(3)].iter()) {
            std::fs::write(dir.join(name), vec![7u8; 1000]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20)); // distinct mtimes: the sweep goes oldest first
        }
        assert!(is_cache_file(&ours(1)) && strangers.iter().all(|s| !is_cache_file(s)));
        let (n, freed) = sweep(&dir, 1500);
        assert_eq!((n, freed), (2, 2000), "the two oldest of ours went, to get under 80 % of the cap");
        assert!(dir.join(ours(3)).exists() && !dir.join(ours(1)).exists(), "the newest stays");
        assert_eq!(sweep(&dir, 1), (1, 1000), "a tiny cap takes the last of ours");
        for s in &strangers {
            assert!(dir.join(s).exists(), "{s} is not ours and stays");
        }
        assert_eq!(sweep(&dir, 1).0, 0, "with none of ours left there is nothing to take, whatever the cap");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fill_is_kept_on_disk_under_its_key_and_a_missing_or_torn_file_is_a_miss() {
        let dir = std::env::temp_dir().join(format!("sl-fills-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = DiskStore { dir: dir.clone() };
        let key = [9u8; 32];
        assert!(store.get(&key).is_none(), "nothing yet");
        let f = Filled { window: Window { x: 3, y: 4, size: 2 }, rgb: RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3])), alpha: vec![0.0, 0.5, 1.0, 0.25] };
        store.put(&key, &Some(f.clone()));
        assert_eq!(store.get(&key), Some(Some(f)));
        store.put(&[1u8; 32], &None);
        assert_eq!(store.get(&[1u8; 32]), Some(None));
        std::fs::write(store.file(&key), b"SLF1 torn").unwrap();
        assert!(store.get(&key).is_none(), "a torn file is a miss");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #933's cache and this one share a parent folder and each sweeps with a guard: neither ever takes the other's files.
    #[test]
    fn the_deep_denoise_cache_and_the_fills_sweep_never_touch_each_others_files() {
        let data = std::env::temp_dir().join(format!("sl-fills-both-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let parent = storylight_ingest::deepcache::folder(&data);
        let fills = parent.join(CACHE_FOLDER);
        std::fs::create_dir_all(&fills).unwrap();
        let fill = format!("{:064x}{CACHE_EXT}", 5);
        std::fs::write(fills.join(&fill), vec![1u8; 1000]).unwrap();
        std::fs::write(parent.join("aa-bb.sdn"), vec![2u8; 1000]).unwrap();
        std::fs::write(parent.join(&fill), vec![3u8; 1000]).unwrap(); // a fill-named file in the deep cache's own folder is not ours either
        // the deep-denoise cache, over its cap, and cleared: the fills subfolder and its file stay
        let deep = storylight_ingest::deepcache::DeepCache::new(parent.clone(), 1);
        deep.evict(&[]);
        deep.clear(&[]);
        assert!(fills.join(&fill).exists(), "the deep cache never takes a fill");
        assert!(parent.join(&fill).exists(), "nor a file that is not <key>.sdn");
        assert!(!parent.join("aa-bb.sdn").exists(), "it did take its own file");
        // the fills sweep, over its cap: the deep cache's files stay
        std::fs::write(parent.join("cc-dd.sdn"), vec![2u8; 1000]).unwrap();
        assert_eq!(sweep(&fills, 1), (1, 1000));
        assert!(parent.join("cc-dd.sdn").exists(), "the fills sweep never takes a deep-denoise file");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn taking_every_spot_away_needs_no_model_but_adding_one_does() {
        let none: Vec<std::path::PathBuf> = vec![];
        assert!(availability_for(Some(&serde_json::json!([])), &none).is_ok(), "an empty list needs no model");
        assert!(availability_for(Some(&serde_json::json!([{ "kind": "circle", "cx": 0.5, "cy": 0.5, "r": 0.01 }])), &none).is_err());
        assert!(availability_for(None, &none).is_err(), "no list given: the command will say so; the model is checked first");
    }

    struct PaintFill;
    impl storylight_vision::remove::Filler for PaintFill {
        fn fill_512(&mut self, image: &RgbImage, mask: &image::GrayImage) -> Result<RgbImage> {
            let mut o = image.clone();
            for (x, y, p) in mask.enumerate_pixels() {
                if p.0[0] > 127 {
                    o.put_pixel(x, y, image::Rgb([200, 100, 50]));
                }
            }
            Ok(o)
        }
    }

    /// 3b-3: the export and the app share `patches_for`. A turned (orientation 6) 1600 x 1000 stored picture is 1000 x 1600 upright: a spot
    /// at the upright picture's (0.5, 0.25) gives a patch whose rect is in upright fractions around it, whatever the stored size.
    #[test]
    fn a_patch_for_a_turned_photo_sits_where_the_spot_is_in_the_upright_picture() {
        let spot = Spot::from_json(&serde_json::json!({ "kind": "circle", "cx": 0.5, "cy": 0.25, "r": 0.01, "feather": 20 })).unwrap();
        let crops = std::cell::Cell::new(0);
        let mut crop = |rect: [u32; 4]| -> Result<(u32, u32, Vec<f32>)> {
            crops.set(crops.get() + 1);
            Ok((rect[2], rect[3], vec![0.3; (rect[2] * rect[3] * 3) as usize]))
        };
        let mut remover = Remover::with_model("test");
        let mut model = |r: &mut Remover, w: u32, h: u32, spots: &[Spot], src: &mut dyn FnMut(Window) -> Result<RgbImage>| r.run(&mut PaintFill, w, h, spots, src);
        let patches = patches_for("c:/x/y.cr3", &[spot], (1600, 1000, 6, 2.0), &mut crop, &|| true, &mut remover, &mut model).unwrap();
        assert_eq!(patches.len(), 1);
        let [x0, y0, x1, y1] = patches[0].rect;
        assert!(x0 < 0.5 && 0.5 < x1 && y0 < 0.25 && 0.25 < y1, "the patch {:?} covers the spot", patches[0].rect);
        assert!(crops.get() >= 1);
        // the picture is 1000 wide and 1600 tall upright, so a square window is a narrower fraction of the height than of the width
        assert!(x1 - x0 > y1 - y0, "the window is square in pixels, so wider than tall in fractions of a portrait picture: {:?}", patches[0].rect);
        assert!(((x1 - x0) * 1000.0 - (y1 - y0) * 1600.0).abs() < 2.0, "both sides are the same number of pixels: {:?}", patches[0].rect);
        assert!(patches[0].rgb.iter().any(|v| *v > 0.0));
        // a list nobody asked the model about, and an end to the job, stop it at the next window
        let spot2 = Spot::from_json(&serde_json::json!({ "kind": "circle", "cx": 0.2, "cy": 0.2, "r": 0.01 })).unwrap();
        let mut again = Remover::with_model("test");
        assert!(patches_for("c:/x/y.cr3", &[spot2], (1600, 1000, 6, 2.0), &mut crop, &|| false, &mut again, &mut model).is_err(), "superseded ends it");
    }
}

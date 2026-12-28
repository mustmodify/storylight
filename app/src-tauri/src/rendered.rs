//! Rendered pictures (#605): a photo as Develop draws it, at a fixed long edge, kept in the
//! rendered-preview cache (`storylight_ingest::rendered`) so full-view and the preview-view show an
//! edited photo without a raw decode on the way. The first view of a photo draws it (the raw
//! decode, the half-size working image, the same shaders as Develop and Export); every later one
//! reads the file. An edit is a new cache key, so there is nothing to invalidate.
//!
//! Served to the page over the `rendered://` scheme (`main.rs`, `rendered_response`).

use storylight_catalog::Catalog;
use storylight_ingest::export_file::{encode_jpeg, ExportMeta};
use storylight_ingest::rendered::{rendered_has, rendered_key, rendered_last_current, rendered_last_get, rendered_last_set, rendered_put, rendered_try};
use storylight_pipeline::CancelFlag;

/// The long edge full-view and the preview-view ask for (to be checked against the screen).
pub const LONG_EDGE: u32 = 2560;

/// JPEG quality of a rendered picture: it is looked at, not delivered.
const QUALITY: u8 = 88;

/// The thumbnail written beside every render (the other sizes are made from it on request).
const RENDER_THUMB_PX: u32 = 320;
/// JPEG quality of a thumbnail made from a render.
const THUMB_QUALITY: u8 = 82;

/// The key a render's thumbnail at `px` is kept under: the render's own, so an edit (a new key)
/// leaves the old thumbnail where it was and is never mistaken for it.
fn thumb_key(key: &str, px: u32) -> String {
    format!("{key}-t{px}")
}

/// `rgb` (w x h) shrunk so its long edge is `px` (never enlarged), as a JPEG.
fn thumb_jpeg(rgb: &[u8], w: u32, h: u32, px: u32) -> Option<Vec<u8>> {
    let src = image::RgbImage::from_raw(w, h, rgb.to_vec())?;
    let scale = px as f64 / w.max(h) as f64;
    if scale >= 1.0 {
        return encode_jpeg(src.as_raw(), w, h, THUMB_QUALITY, &ExportMeta::default()).ok();
    }
    let (nw, nh) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    let small = image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Lanczos3);
    encode_jpeg(small.as_raw(), nw, nh, THUMB_QUALITY, &ExportMeta::default()).ok()
}

/// Which source a photo's small picture comes from (#621, JW's names): `Generated` is Storylight's
/// own render as Develop shows it, edits included (this cache); `Embedded` is the camera's own JPEG
/// inside the file, in the camera's picture style, which never shows edits. A tile shows the best
/// there is: generated when a render of the photo as it is now exists, else embedded, marked as a
/// stand-in. The third source, `thumb_raw` (a CPU half-size decode), is internal (contact sheets,
/// measurement): slower than embedded and still not the edited look, so it is never a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbKind {
    Generated,
    Embedded,
}

impl ThumbKind {
    /// The name in tools and logs, JW's own spelling (the code identifiers stay snake_case).
    pub fn as_str(self) -> &'static str {
        match self {
            ThumbKind::Generated => "thumb-generated",
            ThumbKind::Embedded => "thumb-embedded",
        }
    }
}

/// The kind of picture a tile of `path` shows right now: [`ThumbKind::Generated`] when a render of
/// the photo as it is now exists, else [`ThumbKind::Embedded`]. The one place that decides it.
pub fn thumb_kind(cat: &Catalog, path: &str) -> ThumbKind {
    if has_current(cat, path) {
        ThumbKind::Generated
    } else {
        ThumbKind::Embedded
    }
}

/// Whether `path` has a render of its photo as it is now (its file and its stored edit).
pub fn has_current(cat: &Catalog, path: &str) -> bool {
    key_for(cat, path, LONG_EDGE).is_some_and(|k| rendered_has(&k))
}

/// The tile picture of `path` at long edge `px`, made from its render: Storylight's own look, not
/// the camera's JPEG (#645). The render of the photo as it is now, else the newest one drawn for
/// it, so a tile never goes back to the camera's picture while an edit's render is drawn. None
/// when no render exists yet (the caller shows the camera's picture as a stand-in).
pub fn thumb(cat: &Catalog, path: &str, px: u32) -> Option<Vec<u8>> {
    tile_from(cat, path, |key| {
        if let Some(bytes) = rendered_try(&thumb_key(key, px)) {
            return Some(bytes);
        }
        let Some(big) = rendered_try(key) else {
            // Only the tile Develop gave (#699) exists for this key: serve it at this size, and keep nothing,
            // so the render's own picture, when it lands, is not shadowed by a copy made from the tile.
            let tile = rendered_try(&thumb_key(key, RENDER_THUMB_PX))?;
            #[cfg(test)]
            let _counted = making::count(path);
            let img = image::load_from_memory(&tile).ok()?.to_rgb8();
            return thumb_jpeg(img.as_raw(), img.width(), img.height(), px);
        };
        #[cfg(test)]
        let _counted = making::count(path);
        let img = image::load_from_memory(&big).ok()?.to_rgb8();
        let small = thumb_jpeg(img.as_raw(), img.width(), img.height(), px)?;
        rendered_put(&thumb_key(key, px), &small);
        Some(small)
    })
}

/// What a tile request finds without making anything.
enum Kept {
    Ready(Vec<u8>),
    ToMake,
}

/// Whether [`thumb`] would answer from a kept tile or have to make one. Reads at most a small file.
fn thumb_kept(cat: &Catalog, path: &str, px: u32) -> Option<Kept> {
    tile_from(cat, path, |key| {
        if let Some(bytes) = rendered_try(&thumb_key(key, px)) {
            return Some(Kept::Ready(bytes));
        }
        (rendered_has(key) || rendered_has(&thumb_key(key, RENDER_THUMB_PX))).then_some(Kept::ToMake)
    })
}

/// [`thumb`] as the page asks for it (#1177): a kept tile is answered at once. Making one decodes and shrinks a whole 2560 px picture, so it
/// waits for a decode permit, on-screen photos first (#987): hundreds asked for at once would otherwise take the memory and the processor.
pub async fn thumb_asked(cat: std::sync::Arc<Catalog>, path: String, px: u32) -> Option<Vec<u8>> {
    let (c, p) = (cat.clone(), path.clone());
    if let Kept::Ready(bytes) = tauri::async_runtime::spawn_blocking(move || thumb_kept(&c, &p, px)).await.ok()?? {
        return Some(bytes);
    }
    let permit = crate::tasks::acquire_as(crate::tasks::Resource::GpuDecode, "thumb", Some(&path)).await;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit; // held by the thread that does the work, until it is done
        let _low = crate::splash::LowWhileSplash::new();
        thumb(&cat, &path, px) // looks for the kept tile again, so two requests for one tile mostly make it once
    })
    .await
    .ok()
    .flatten()
}

/// A tile from what is already stored, and nothing else (#1188: the export's carousel must not slow the export): the kept tile of the photo's
/// render at `px` or the next size down, else the camera's cached thumbnail the same way. Never decodes, draws or takes a permit.
pub async fn thumb_stored(cat: Option<std::sync::Arc<Catalog>>, path: String, px: u32) -> Option<Vec<u8>> {
    tauri::async_runtime::spawn_blocking(move || {
        let sizes = || storylight_ingest::thumbnail_sizes_down(px);
        cat.and_then(|cat| tile_from(&cat, &path, |key| sizes().find_map(|s| rendered_try(&thumb_key(key, s)))))
            .or_else(|| sizes().find_map(|s| storylight_ingest::thumbnail_cache_try(&path, s)))
    })
    .await
    .ok()
    .flatten()
}

/// Which picture a tile of `path` is made from, tried with `from` in turn: the render of the photo as it is now, then an older one.
fn tile_from<T>(cat: &Catalog, path: &str, from: impl Fn(&str) -> Option<T>) -> Option<T> {
    if crate::missing::is_gone_file(cat, path) {
        return None; // no old picture stands in for a file that has gone (#1157)
    }
    if let Some(bytes) = key_for(cat, path, LONG_EDGE).and_then(|k| from(&k)) {
        return Some(bytes);
    }
    // An older render version's picture stands in while the new one is on its way, not once it has failed to draw (#1157).
    if failed_draws().contains(&storylight_ingest::pathkey::canon(path)) && !rendered_last_current(path) {
        return None;
    }
    from(&rendered_last_get(path)?)
}

/// The photos whose newest draw failed, since launch.
fn failed_draws() -> std::sync::MutexGuard<'static, std::collections::HashSet<String>> {
    static FAILED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
    FAILED.lock().unwrap_or_else(|e| e.into_inner())
}

/// A draw of `path` was given up on (#1165): it failed, as one that returned an error did.
pub(crate) fn mark_failed(path: &str) {
    failed_draws().insert(storylight_ingest::pathkey::canon(path));
}

/// What a photo's picture says when its file has gone from a folder that is there.
pub(crate) fn gone_words(path: &str) -> String {
    let path = storylight_ingest::pathkey::canon_keep_case(path);
    let dir = storylight_ingest::pathkey::parent(&path).unwrap_or(&path);
    let folder = storylight_ingest::pathkey::file_name(dir);
    format!("This file isn't in {folder} any more.")
}

/// The tile picture of `path` at `px` as the photo IS NOW, for a tool that hands pictures to an agent (#1091): the current render's tile, and when the render is
/// missing or stale (an edit since) it is drawn here, now, and kept (so the grid gains it too). Never the camera's JPEG. The flag says a render was made
/// for it. A photo that can't be drawn is an Err with the reason, and no picture.
pub fn fresh_thumb(cat: &Catalog, path: &str, px: u32) -> Result<(Vec<u8>, bool), String> {
    let made = !has_current(cat, path);
    if made {
        render(cat, path, LONG_EDGE)?; // draws and keeps the render and its tile
    }
    thumb(cat, path, px).map(|b| (b, made)).ok_or_else(|| "the drawn picture could not be read back".to_string())
}

/// The tile picture of `path` at `px` as Storylight's own render of the raw with NO edits (#1091 `original: true`, and Develop's whole-photo Before, #1092):
/// an empty edit through the normal develop path (no crop, Auto, masks or removals), shrunk to `px`. Never cached: it is not "the photo now".
pub fn original_thumb(cat: &Catalog, path: &str, px: u32, cancel: &storylight_pipeline::CancelFlag) -> Result<Vec<u8>, String> {
    let d = crate::export::develop_photo_as(cat, path, Some(px), cancel, &mut |_, _| true, false).map_err(|f| f.message())?;
    thumb_jpeg(&d.image.rgb, d.image.w, d.image.h, px).ok_or_else(|| "the picture could not be encoded".to_string())
}

/// Keep the tile-size picture Develop read off its own viewport (#699) as `path`'s thumbnail as it is now, and say
/// so (`rendered/ready`), so its tiles pick it up. The 2560 px render replaces it when it lands. Whether the picture
/// is the photo with its stored edit is the caller's to know: it asks while Develop shows this photo, after the save.
pub fn put_develop_tile(cat: &Catalog, path: &str, tile: &crate::render::TilePixels) -> Result<(), String> {
    let key = key_for(cat, path, LONG_EDGE).ok_or_else(|| format!("could not read {path}"))?;
    let jpeg = thumb_jpeg(&tile.rgb, tile.w, tile.h, RENDER_THUMB_PX).ok_or("the tile could not be encoded")?;
    rendered_put(&thumb_key(&key, RENDER_THUMB_PX), &jpeg);
    Ok(())
}

/// Test helper: keep `jpeg` as the render of `path` as it is now.
#[cfg(test)]
pub(crate) fn put_current_for_test(cat: &Catalog, path: &str, jpeg: &[u8]) {
    let key = key_for(cat, path, LONG_EDGE).expect("a key");
    rendered_put(&key, jpeg);
    rendered_last_set(path, &key);
}

/// Whether the photo's Trained-denoise frame is in `cache` now: the render is drawn from it when it is, and without it when it is not
/// (`Use::IfReady`), so the picture differs with it (#1038, FPA item c).
fn deep_ready_in(cache: &storylight_ingest::deepcache::DeepCache, path: &str) -> bool {
    crate::deep_worker::key_for(std::path::Path::new(path)).map(|k| cache.has(&k)).unwrap_or(false)
}

/// What a picture is made with that is not in the file or the edit's JSON (#1038), as text the key hashes: a raw's lens correction (#688: an
/// unedited photo follows the setting), whether its Trained-denoise frame is ready when the edit asks for one, and, for a size past the fit
/// branch (which draws with the demosaic setting; the fit branch never chooses one), the demosaic setting in force.
fn look_context(lens: Option<bool>, deep: Option<bool>, rcd: Option<bool>) -> String {
    let mut out = String::new();
    if let Some(l) = lens {
        out += &format!("|lens={l}");
    }
    if let Some(d) = deep {
        out += &format!("|deep={}", if d { "ready" } else { "none" });
    }
    if let Some(r) = rcd {
        out += &format!("|rcd={r}");
    }
    out
}

/// Does the demosaic setting go in a picture's key? For a size past the fit branch (every draw there chooses a demosaic), and for a raw whose edit
/// crops, at a fit size too: the fit branch of a cropped photo reaches the full-size demosaic window and takes the setting (#1040 e). An uncropped photo at
/// a fit size is drawn from the working image and never reads it, so its key (and its cached pictures) stay as they are.
fn rcd_in_key(long_edge: u32, raw: bool, cropped: bool) -> bool {
    long_edge > crate::export::FIT_MAX || (raw && cropped)
}

/// The stored edit as the cache keys it: the Develop JSON as saved, or empty for none, and what the picture is made with beyond it
/// ([`look_context`]) for a picture `long_edge` pixels long.
fn stored_text(cat: &Catalog, path: &str, long_edge: u32) -> String {
    let json = cat.develop_get(path).ok().flatten().map(|(json, _)| json).unwrap_or_default();
    let raw = storylight_ingest::is_raw_path(std::path::Path::new(path));
    let edit = serde_json::from_str::<crate::DevelopEdit>(&json).ok();
    // Without a database a picture is drawn uncorrected: keyed so, it is drawn again once the database is there (#1109).
    let lens = raw.then(|| crate::lens::wanted(cat, edit.as_ref().and_then(|e| e.lens_correction)) && crate::lens::has_database(cat));
    let deep = (raw && edit.as_ref().is_some_and(|e| e.trained_denoise)).then(|| deep_ready_in(crate::deep_worker::cache(), path));
    let cropped = edit.as_ref().is_some_and(crate::export::fit_reaches_the_demosaic);
    let rcd = rcd_in_key(long_edge, raw, cropped).then(|| cat.settings().rcd_export);
    format!("{json}{}", look_context(lens, deep, rcd))
}

/// A rendered picture's key for `path` as it is now (its file, its stored edit and what it is made with).
fn key_for(cat: &Catalog, path: &str, long_edge: u32) -> Option<String> {
    rendered_key(path, &stored_text(cat, path, long_edge), long_edge)
}

/// The longest side of a window picture: past it the window is shrunk (a very large screen at
/// a low zoom). The GPU's texture side is the hard limit under it.
const WINDOW_MAX_EDGE: u32 = 4096;

/// `win=x,y,w,h` of a `rendered://` address: fractions of the frame, w and h above zero. None
/// when it is not four numbers or asks for nothing.
pub fn parse_window(text: &str) -> Option<[f32; 4]> {
    let v: Vec<f32> = text.split(',').map(|p| p.trim().parse::<f32>()).collect::<Result<_, _>>().ok()?;
    let w: [f32; 4] = v.try_into().ok()?;
    (w.iter().all(|x| x.is_finite()) && w[2] > 0.0 && w[3] > 0.0 && w[0] < 1.0 && w[1] < 1.0 && w[0] + w[2] > 0.0 && w[1] + w[3] > 0.0)
        .then_some([w[0].max(0.0), w[1].max(0.0), w[2], w[3]])
}

/// The full-resolution pixels of the window `win` of the photo (1:1, the stored edit on them),
/// as a PNG. Not kept: windows are many and cheap to ask for again (#636).
///
/// A PNG, not a JPEG: a 3600x2000 window takes 50 ms to encode as a PNG at the fastest setting
/// and about 235 ms as a JPEG at any quality (213 ms at 70, 275 at 92: the cost is the colour
/// transform and the transform coding, not the quality), the page decodes either in 50-70 ms,
/// and the window is the one picture meant to be looked at for sharpness: it is exact, where a
/// JPEG at 88 softens fine detail. It is bigger (16 MB, not 2.4), which only crosses this
/// process. Measured on a 45 MP R5 raw, `window_timing_on_a_real_raw`.
pub fn render_window(cat: &Catalog, path: &str, win: [f32; 4]) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let img = crate::export::develop_window(cat, path, win, WINDOW_MAX_EDGE, &CancelFlag::default()).map_err(|f| f.message())?;
    let mut png = Vec::with_capacity(img.rgb.len() / 2);
    image::codecs::png::PngEncoder::new_with_quality(&mut png, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Sub)
        .write_image(&img.rgb, img.w, img.h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("{e:#}"))?;
    Ok(png)
}

/// Trim the rendered-picture folder to `max_bytes` once, on its own low-priority thread (#605): a
/// chore by every measure, nobody waits on it, and it only touches our own disposable cache. Once
/// per launch is enough, as for the thumbnails (main.rs). The handle is for the test.
pub fn sweep_now(max_bytes: u64, started: std::time::SystemTime) -> (usize, u64) {
    // Nothing written since `started` (the moment of the launch) is taken, however late the chore runs or small the cap: the
    // render fill draws pictures this session, and a sweep that took them would have them drawn again at the next launch.
    let (n, bytes) = storylight_ingest::rendered::rendered_sweep(max_bytes, started);
    if n > 0 {
        crate::applog::sys(&format!("rendered-picture cache swept: {n} file(s), {} MB freed", bytes / (1024 * 1024)));
    }
    (n, bytes)
}

/// The picture if it is already drawn: a file read, no graphics device.
pub fn cached(cat: &Catalog, path: &str, long_edge: u32) -> Option<Vec<u8>> {
    rendered_try(&key_for(cat, path, long_edge)?)
}

/// The cached picture as pixels, for Develop to put on its viewport before the raw has decoded:
/// the photo as full-view showed it, edits included. None when nothing is drawn for it yet.
pub fn cached_rgba8(cat: &Catalog, path: &str, long_edge: u32) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(&cached(cat, path, long_edge)?).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// The picture of `path` at `long_edge`, and whether it came from the cache. Drawn, encoded and
/// kept when it is not there. An unreadable photo, or one that cannot be drawn, is an error with
/// the plain reason, and nothing is kept.
pub fn render(cat: &Catalog, path: &str, long_edge: u32) -> Result<(Vec<u8>, bool), String> {
    let drawn = draw(cat, path, long_edge);
    let key = storylight_ingest::pathkey::canon(path);
    match &drawn {
        Ok(_) => failed_draws().remove(&key),
        Err(_) => failed_draws().insert(key),
    };
    drawn
}

fn draw(cat: &Catalog, path: &str, long_edge: u32) -> Result<(Vec<u8>, bool), String> {
    let key = key_for(cat, path, long_edge).ok_or_else(|| if crate::missing::is_gone_file(cat, path) { gone_words(path) } else { format!("could not read {path}") })?;
    if let Some(bytes) = rendered_try(&key) {
        if long_edge == LONG_EDGE {
            rendered_last_set(path, &key);
        }
        return Ok((bytes, true));
    }
    let developed = crate::export::develop_photo(cat, path, Some(long_edge), &CancelFlag::default(), &mut |_, _| true)
        .map_err(|f| f.message())?;
    let img = developed.image;
    // the rendered picture the library shows: an entirely black one is the GPU not drawing, so it is not kept (#858)
    img.ensure_drawn().map_err(|e| format!("{e:#}"))?;
    let bytes = encode_jpeg(&img.rgb, img.w, img.h, QUALITY, &ExportMeta::default()).map_err(|e| format!("{e:#}"))?;
    rendered_put(&key, &bytes);
    if long_edge == LONG_EDGE {
        // One decode, both sizes: the thumbnail comes from the pixels in hand.
        if let Some(t) = thumb_jpeg(&img.rgb, img.w, img.h, RENDER_THUMB_PX) {
            rendered_put(&thumb_key(&key, RENDER_THUMB_PX), &t);
        }
        rendered_last_set(path, &key);
    }
    Ok((bytes, false))
}

/// How many of the burst test's tiles are being made now, and the most at once.
#[cfg(test)]
mod making {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    pub const SHRINK_PHOTO: &str = "shrink1177_";
    static NOW: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);

    pub struct Counted(bool);
    impl Drop for Counted {
        fn drop(&mut self) {
            if self.0 {
                NOW.fetch_sub(1, SeqCst);
            }
        }
    }

    pub fn count(path: &str) -> Counted {
        let ours = path.contains(SHRINK_PHOTO);
        if ours {
            PEAK.fetch_max(NOW.fetch_add(1, SeqCst) + 1, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(5)); // long enough that unbounded makers would pile up
        }
        Counted(ours)
    }

    pub fn reset() {
        PEAK.store(0, SeqCst);
    }

    pub fn peak() -> usize {
        PEAK.load(SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::making::SHRINK_PHOTO;
    use super::*;
    use std::sync::Arc;
    use storylight_ingest::pathkey;

    /// A catalog and a folder of small pictures to draw, in a temp folder of the test's own.
    fn fixture(name: &str) -> (std::path::PathBuf, Arc<Catalog>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-rendered-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        (root, cat, coll)
    }

    /// #1157: an older render version's picture stands in while a new one is on its way, not after the draw has failed.
    #[test]
    fn a_picture_from_an_older_render_version_is_not_served_once_a_new_draw_has_failed() {
        let _own = crate::export::engine_test_lock();
        let (root, cat, coll) = fixture("oldlook");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        render(&cat, &a, LONG_EDGE).unwrap();
        let old = rendered_last_get(&a).unwrap();
        std::fs::write(coll.join("a.png"), b"no longer a picture").unwrap();
        storylight_ingest::rendered::rendered_last_set_as(&a, &old, 1);
        assert!(thumb(&cat, &a, 256).is_some(), "while the new one is pending");
        assert!(render(&cat, &a, LONG_EDGE).is_err());
        assert!(thumb(&cat, &a, 256).is_none(), "it failed: the old look does not pass as the photo");
        rendered_last_set(&a, &old);
        assert!(thumb(&cat, &a, 256).is_some(), "a picture of this version still stands in");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1157: a file that has gone from its folder says so, and no old picture stands in.
    #[test]
    fn a_file_gone_from_its_folder_says_so() {
        let _own = crate::export::engine_test_lock();
        let (root, cat, coll) = fixture("gone");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        render(&cat, &a, LONG_EDGE).unwrap();
        std::fs::rename(coll.join("a.png"), root.join("a.png")).unwrap();
        assert_eq!(render(&cat, &a, LONG_EDGE).unwrap_err(), "This file isn't in Shoot any more.");
        assert!(thumb(&cat, &a, 256).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1177: a big view asks for hundreds of tiles that aren't kept at its size. Each is made from the 2560 px picture, so only as many as there
    /// are decode permits are made at once; all are answered; and a tile already kept waits for none of them.
    #[test]
    fn many_tiles_asked_at_once_are_made_a_few_at_a_time_and_a_kept_one_waits_for_nothing() {
        const ASKED: usize = 500;
        let (root, cat, coll) = fixture("shrinkmany");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let big = root.join("big.png");
        picture(&big, 600, 400);
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::open(&big).unwrap().write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let photos: Vec<String> = (0..=ASKED)
            .map(|n| {
                let p = coll.join(format!("{SHRINK_PHOTO}{n}.png"));
                std::fs::write(&p, b"a photo").unwrap();
                let p = p.to_string_lossy().into_owned();
                put_current_for_test(&cat, &p, jpeg.get_ref());
                p
            })
            .collect();
        let (kept, photos) = photos.split_first().unwrap();
        let kept = kept.clone();
        assert!(thumb(&cat, &kept, 200).is_some(), "made and kept before the burst");
        making::reset();

        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
        rt.block_on(async {
            // every permit a tile on this drive could use is taken, so nothing can be made yet
            let mut held = Vec::new();
            while let Ok(permit) =
                tokio::time::timeout(std::time::Duration::from_millis(200), crate::tasks::acquire_as(crate::tasks::Resource::GpuDecode, "thumb", Some(&kept))).await
            {
                held.push(permit);
                assert!(held.len() <= crate::tasks::DECODE_CEILING);
            }
            let asked: Vec<_> = photos.iter().map(|p| tokio::spawn(thumb_asked(cat.clone(), p.clone(), 200))).collect();
            let hit = tokio::time::timeout(std::time::Duration::from_secs(5), thumb_asked(cat.clone(), kept.clone(), 200)).await;
            assert!(hit.expect("a kept tile needs no permit").is_some());
            tokio::time::sleep(std::time::Duration::from_millis(300)).await; // the others have had time to start, if nothing held them
            assert_eq!(making::peak(), 0, "none is made while every permit is taken");
            drop(held);
            for a in asked {
                assert!(a.await.unwrap().is_some(), "every tile asked for is answered");
            }
        });
        assert!((1..=crate::tasks::DECODE_CEILING).contains(&making::peak()), "made at once: {}", making::peak());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1188: a stored-only ask answers at once with every decode permit taken, with the nearest size kept, and makes nothing.
    #[test]
    fn a_stored_only_ask_makes_nothing_and_waits_for_no_permit() {
        let (root, cat, coll) = fixture("storedonly");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let big = root.join("big.png");
        picture(&big, 600, 400);
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::open(&big).unwrap().write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let file = |name: &str| {
            let p = coll.join(format!("{SHRINK_PHOTO}{name}.png"));
            std::fs::write(&p, format!("a photo called {name}")).unwrap(); // own bytes: the thumbnail cache is keyed by content
            p.to_string_lossy().into_owned()
        };
        let (drawn, camera, none) = (file("drawn"), file("camera"), file("none"));
        put_current_for_test(&cat, &drawn, jpeg.get_ref());
        let small = thumb(&cat, &drawn, 320).expect("a 320 tile is kept");
        put_current_for_test(&cat, &camera, jpeg.get_ref()); // a render with no tile kept: not shrunk for this ask
        storylight_ingest::thumbnail_cache_put(&camera, 420, b"camera");
        making::reset();

        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let mut held = Vec::new();
            while let Ok(permit) =
                tokio::time::timeout(std::time::Duration::from_millis(200), crate::tasks::acquire_as(crate::tasks::Resource::GpuDecode, "thumb", Some(&drawn))).await
            {
                held.push(permit);
                assert!(held.len() <= crate::tasks::DECODE_CEILING);
            }
            let ask = |p: &str, px| tokio::time::timeout(std::time::Duration::from_secs(5), thumb_stored(Some(cat.clone()), p.to_string(), px));
            assert_eq!(ask(&drawn, 640).await.expect("no permit"), Some(small.clone()), "the next size down");
            assert_eq!(ask(&camera, 640).await.expect("no permit"), Some(b"camera".to_vec()), "the camera's, where no tile is kept");
            assert_eq!(ask(&camera, 320).await.expect("no permit"), None, "never a larger one");
            assert_eq!(ask(&none, 640).await.expect("no permit"), None);
            // the address the page asks for, through the protocol
            let uri = format!("http://thumb.localhost/?path={}&px=640&stored=1", camera.replace('\\', "/"));
            let res = tokio::time::timeout(std::time::Duration::from_secs(5), crate::thumb_response(&uri)).await.expect("no permit");
            assert_eq!(res.status(), 200);
            let res = tokio::time::timeout(std::time::Duration::from_secs(5), crate::thumb_response(&format!("{uri}&blur=1"))).await.expect("no permit");
            assert_eq!(res.status(), 404, "no blurred copy is kept, and none is made");
        });
        assert_eq!(making::peak(), 0, "nothing was made");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn picture(path: &std::path::Path, w: u32, h: u32) {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90])).save(path).unwrap();
    }

    /// #1038: what a picture is made with, beyond the file and the edit, is in its key: lens, Trained-denoise frame, demosaic past the fit branch.
    #[test]
    fn the_key_carries_what_the_picture_is_made_with() {
        let all = look_context(Some(true), Some(false), Some(true));
        assert_ne!(look_context(Some(false), Some(false), Some(true)), all, "lens");
        assert_ne!(look_context(Some(true), Some(true), Some(true)), all, "the denoised frame being ready");
        assert_ne!(look_context(Some(true), Some(false), Some(false)), all, "the demosaic setting");
        assert_ne!(look_context(Some(true), None, Some(true)), look_context(Some(true), Some(false), Some(true)), "an edit without Trained denoise is not 'none ready'");
        assert_eq!(look_context(None, None, None), "", "a non-raw at a fit size has nothing beyond its edit");
    }

    /// #1038: the demosaic setting is in the key for a size past the fit branch and only there (the fit branch never reads it).
    #[test]
    fn a_size_past_the_fit_branch_is_keyed_by_the_demosaic_setting_and_a_fit_size_is_not() {
        let (root, cat, coll) = fixture("rcdkey");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let big = crate::export::FIT_MAX + 1;
        let (fit_on, big_on) = (key_for(&cat, &a, LONG_EDGE).unwrap(), key_for(&cat, &a, big).unwrap());
        cat.save_settings(&storylight_ingest::Settings { rcd_export: false, ..cat.settings() }).unwrap();
        assert_eq!(key_for(&cat, &a, LONG_EDGE).unwrap(), fit_on, "the fit branch's picture does not depend on the setting");
        assert_ne!(key_for(&cat, &a, big).unwrap(), big_on, "a full-size draw does");
    }

    /// #1040 (e): at a fit size the demosaic setting is in the key of a CROPPED raw only (its draw reaches the full-size demosaic); an uncropped raw, a
    /// cropped non-raw and every size past the fit branch are as before.
    #[test]
    fn a_cropped_raw_at_a_fit_size_is_keyed_by_the_demosaic_setting_and_nothing_else_there_changes() {
        let fit = crate::export::FIT_MAX;
        assert!(rcd_in_key(256, true, true), "a cropped raw at a fit size");
        assert!(!rcd_in_key(256, true, false), "an uncropped raw at a fit size: its cached pictures stay");
        assert!(!rcd_in_key(256, false, true), "a cropped non-raw has no demosaic");
        assert!(!rcd_in_key(fit, false, false) && !rcd_in_key(fit, true, false));
        assert!(rcd_in_key(fit + 1, false, false) && rcd_in_key(fit + 1, true, false), "past the fit branch: keyed, as before");
    }

    /// #1038 (FPA item c): a picture drawn before the Trained-denoise frame existed is not the one drawn after.
    #[test]
    fn the_denoised_frame_becoming_ready_is_a_new_key() {
        let root = std::env::temp_dir().join(format!("sl-rendered-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let raw = root.join("a.cr3");
        std::fs::write(&raw, b"raw bytes").unwrap();
        let p = raw.to_string_lossy().into_owned();
        let cache = storylight_ingest::deepcache::DeepCache::new(root.join("deep"), 1 << 30);
        assert!(!deep_ready_in(&cache, &p), "nothing made yet");
        let key = crate::deep_worker::key_for(&raw).unwrap();
        let mut w = cache.writer(&key, 2, 1).unwrap();
        w.write_rows(&[0.1; 6]).unwrap();
        w.finish().unwrap();
        assert!(deep_ready_in(&cache, &p), "its frame is in the cache");
    }

    #[test]
    fn a_tile_is_made_from_the_render_and_keeps_the_old_one_while_an_edit_is_drawn() {
        let (root, cat, coll) = fixture("tile");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        assert!(thumb(&cat, &a, 64).is_none(), "no render: the caller shows the camera's picture");
        assert!(!has_current(&cat, &a));

        let drawn = encode_jpeg(&vec![90u8; 256 * 128 * 3], 256, 128, QUALITY, &ExportMeta::default()).unwrap();
        let key = key_for(&cat, &a, LONG_EDGE).unwrap();
        rendered_put(&key, &drawn);
        rendered_last_set(&a, &key);
        assert!(has_current(&cat, &a));
        let t = image::load_from_memory(&thumb(&cat, &a, 64).expect("a tile from the render")).unwrap();
        assert_eq!((t.width(), t.height()), (64, 32), "shrunk to the long edge asked for, never enlarged");
        let again = thumb(&cat, &a, 64).unwrap();
        assert!(rendered_try(&thumb_key(&key, 64)).is_some_and(|b| b == again), "the size is kept for next time");
        let big = image::load_from_memory(&thumb(&cat, &a, 1024).unwrap()).unwrap();
        assert_eq!((big.width(), big.height()), (256, 128), "never larger than the render");

        // An edit: a new key with nothing drawn yet. The tile still has the old render.
        cat.develop_set(&a, r#"{"exposure_ev":0.5}"#).unwrap();
        assert!(!has_current(&cat, &a), "the edited photo has no render yet");
        assert!(thumb(&cat, &a, 64).is_some(), "...but its tile keeps the last one");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1079: raising `RENDER_VERSION` makes every key new, but a photo's grid tile keeps the picture of the render it had (the per-photo pointer names the
    /// newest one drawn, whatever its version) until the first view draws the new one: an edited photo does not fall back to the camera's picture.
    #[test]
    fn a_render_drawn_under_an_older_version_still_serves_as_the_tile() {
        let (root, cat, coll) = fixture("older-version");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        // a render kept under a key this build would not make (what an older RENDER_VERSION left), noted as the photo's newest
        let drawn = encode_jpeg(&vec![90u8; 256 * 128 * 3], 256, 128, QUALITY, &ExportMeta::default()).unwrap();
        let old_key = "an-older-render-version-key";
        assert_ne!(Some(old_key.to_string()), key_for(&cat, &a, LONG_EDGE));
        rendered_put(old_key, &drawn);
        rendered_last_set(&a, old_key);
        assert!(!has_current(&cat, &a), "this build has not drawn the photo yet");
        let t = image::load_from_memory(&thumb(&cat, &a, 64).expect("the tile is the older render, not the camera's picture")).unwrap();
        assert_eq!((t.width(), t.height()), (64, 32));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_window_address_is_four_fractions_that_ask_for_something() {
        assert_eq!(parse_window("0.1,0.2,0.5,0.25"), Some([0.1, 0.2, 0.5, 0.25]));
        assert_eq!(parse_window("-0.1,0,0.5,1"), Some([0.0, 0.0, 0.5, 1.0]), "a start before the frame is the frame's edge");
        for bad in ["", "1,2,3", "a,b,c,d", "0,0,0,1", "0,0,1,-1", "1.0,0,0.5,0.5", "nan,0,1,1", "0,0,1,1,1"] {
            assert_eq!(parse_window(bad), None, "{bad:?}");
        }
    }

    /// #636: a window of a photo is that part of the picture at its own pixels.
    #[test]
    fn a_window_is_a_part_of_the_photo_at_its_own_pixels() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_window_is_a_part_of_the_photo") {
            return;
        }
        let (root, cat, coll) = fixture("window");
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let png = render_window(&cat, &a, [0.25, 0.0, 0.5, 0.5]).expect("a window");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "a window is a PNG: exact pixels, cheap to make");
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (200, 100), "half the width and half the height of 400x200, one pixel each");
        let drawn = crate::export::develop_window(&cat, &a, [0.25, 0.0, 0.5, 0.5], WINDOW_MAX_EDGE, &CancelFlag::default()).unwrap();
        assert_eq!(img.to_rgb8().into_raw(), drawn.rgb, "...and exactly the pixels that were drawn");
        assert!(render_window(&cat, &coll.join("none.png").to_string_lossy(), [0.0, 0.0, 1.0, 1.0]).is_err(), "a missing photo is an error");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #636: windows of one photo draw from one load of it. The same photo again (a pan, a
    /// deeper zoom) does not load it again and draws the same pixels as a fresh load; another
    /// photo, a changed edit, a release and another user of the engine each drop it.
    #[test]
    fn a_window_engine_keeps_its_photo_until_it_is_let_go_of() {
        use std::sync::atomic::Ordering::SeqCst;
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_window_engine_keeps_its_photo") {
            return;
        }
        let (root, cat, coll) = fixture("window-kept");
        picture(&coll.join("a.png"), 400, 200);
        picture(&coll.join("b.png"), 400, 200);
        let (a, b) = (coll.join("a.png").to_string_lossy().into_owned(), coll.join("b.png").to_string_lossy().into_owned());
        let loads = || crate::export::WINDOW_LOADS.load(SeqCst);
        crate::export::release_window_engine();
        let start = loads();
        let left = [0.0, 0.0, 0.5, 0.5];
        let right = [0.5, 0.5, 0.5, 0.5];

        let fresh = render_window(&cat, &a, left).unwrap();
        assert_eq!(loads() - start, 1, "the first window loads the photo");
        assert!(crate::export::window_engine_kept(), "...and the engine keeps it");
        let again = render_window(&cat, &a, left).unwrap();
        let _pan = render_window(&cat, &a, right).unwrap();
        assert_eq!(loads() - start, 1, "the same photo again, and a pan, load nothing");
        assert_eq!(again, fresh, "a kept photo draws the same pixels as a fresh load");

        render_window(&cat, &b, left).unwrap();
        assert_eq!(loads() - start, 2, "another photo loads it");
        render_window(&cat, &a, left).unwrap();
        assert_eq!(loads() - start, 3, "...and one photo at a time is held, so going back loads again");

        cat.develop_set(&pathkey::canon(&a), r#"{"exposure": 2.0}"#).unwrap();
        let bright = render_window(&cat, &a, left).unwrap();
        assert_eq!(loads() - start, 4, "a changed edit loads it again");
        assert_ne!(bright, fresh, "...and shows the edit");

        crate::export::release_window_engine();
        assert!(!crate::export::window_engine_kept(), "a release lets go of it");
        render_window(&cat, &a, left).unwrap();
        assert_eq!(loads() - start, 5, "the next window loads again");

        // Another user of the engine takes the window engine's device and its photo goes.
        assert!(crate::export::gpu_or_skip("a_window_engine_keeps_its_photo"));
        assert!(!crate::export::window_engine_kept(), "an export-style user takes the engine over; who touched the engine last:\n{}", crate::export::trace_tail(30));
        render_window(&cat, &a, left).unwrap();
        assert_eq!(loads() - start, 6);
        crate::export::release_window_engine();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A flat green fill, 40 x 40 px, at the middle of a 400 x 200 picture: what a stand-in model hands the engine.
    fn green_fill() -> storylight_pipeline::fills::FillPatch {
        storylight_pipeline::fills::FillPatch { rect: [0.45, 0.4, 0.55, 0.6], w: 40, h: 40, rgb: (0..40 * 40).flat_map(|_| [0.0, 1.0, 0.0]).collect(), alpha: vec![1.0; 40 * 40], seed: 7 }
    }

    const ONE_SPOT: &str = r#"{"removals":[{"kind":"circle","cx":0.5,"cy":0.5,"r":0.05,"feather":20.0}]}"#;

    /// #1039: the 100% window has the photo's Remove fills, as the full render does. (A stand-in model hands the engine a green patch; the real model
    /// is the same call with its own patches.) Without the fills the spot shows as the photo has it.
    #[test]
    fn a_window_has_the_remove_fills_of_the_photo() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_window_has_the_remove_fills") {
            return;
        }
        let (root, cat, coll) = fixture("window-fills");
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        cat.develop_set(&pathkey::canon(&a), ONE_SPOT).unwrap();
        let cancel = CancelFlag::default();
        crate::export::release_window_engine();
        let mut asked = 0;
        let with = crate::export::develop_window_with(&cat, &a, [0.0, 0.0, 1.0, 1.0], WINDOW_MAX_EDGE, &cancel, false, &mut |_, _, _| Ok(None), &mut |_, removals, vp| {
            asked += 1;
            assert_eq!(removals.len(), 1, "the photo's one spot");
            vp.set_fills(11, vec![green_fill()]);
            Ok(())
        })
        .expect("a window");
        assert_eq!(asked, 1, "the window asked for the fills");
        let at = |img: &storylight_pipeline::ExportImage, x: usize, y: usize| -> [u8; 3] {
            let i = (y * img.w as usize + x) * 3;
            [img.rgb[i], img.rgb[i + 1], img.rgb[i + 2]]
        };
        let mid = at(&with, 200, 100);
        assert!(mid[1] > 200 && mid[0] < 80 && mid[2] < 80, "the spot shows the fill (green), not the photo: {mid:?}");
        assert_eq!(at(&with, 20, 20), [20, 20, 90], "the rest of the photo is as it was");
        // the window never takes the fills away from a view when they cannot be made: it is drawn without them, and the photo shows
        crate::export::release_window_engine();
        let without = crate::export::develop_window_with(&cat, &a, [0.0, 0.0, 1.0, 1.0], WINDOW_MAX_EDGE, &cancel, false, &mut |_, _, _| Ok(None), &mut |_, _, _| Err(anyhow::anyhow!("the removal model is not installed")))
            .expect("a window all the same");
        assert_eq!(at(&without, 200, 100), [200, 100, 90], "no fills: the photo as it is");
        crate::export::release_window_engine();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1039: a photo with no spots and no denoise asks for neither (nothing on the hot path), and a kept window engine is not reused once the
    /// denoised frame is there: it was drawn without it.
    #[test]
    fn a_plain_window_asks_for_nothing_and_a_denoise_that_arrived_is_not_forgotten() {
        use std::sync::atomic::Ordering::SeqCst;
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_plain_window_asks_for_nothing") {
            return;
        }
        let (root, cat, coll) = fixture("window-ready");
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let cancel = CancelFlag::default();
        let loads = || crate::export::WINDOW_LOADS.load(SeqCst);
        crate::export::release_window_engine();
        let start = loads();
        let (mut fills_asked, mut deep_asked) = (0, 0);
        let mut win = |ready: bool, fills_asked: &mut i32, deep_asked: &mut i32| {
            crate::export::develop_window_with(&cat, &a, [0.0, 0.0, 0.5, 0.5], WINDOW_MAX_EDGE, &cancel, ready, &mut |_, _, _| { *deep_asked += 1; Ok(None) }, &mut |_, _, _| { *fills_asked += 1; Ok(()) }).expect("a window")
        };
        let plain = win(false, &mut fills_asked, &mut deep_asked);
        assert_eq!((fills_asked, deep_asked), (0, 0), "a photo with no spots and no frame ready asks for neither");
        assert_eq!(plain.rgb, crate::export::develop_window(&cat, &a, [0.0, 0.0, 0.5, 0.5], WINDOW_MAX_EDGE, &cancel).unwrap().rgb, "...and is what the app's window draws");
        win(false, &mut fills_asked, &mut deep_asked);
        assert_eq!(loads() - start, 1, "the app's window and the stand-in one are the same photo and key: one load");
        let before = loads();
        win(true, &mut fills_asked, &mut deep_asked);
        assert_eq!(loads() - before, 1, "the frame became ready: the kept engine drawn without it is loaded again");
        assert_eq!(deep_asked, 1, "...and the frame was asked for once");
        win(true, &mut fills_asked, &mut deep_asked);
        assert_eq!(deep_asked, 1, "the next window of the same photo keeps what is on the engine");
        crate::export::release_window_engine();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1039, the guard: a photo with no spots and no Trained denoise draws the window it drew before the fills and the denoise were routed through it
    /// (these fingerprints were recorded by running this test on the code before the change, with the new steps switched off).
    #[test]
    fn a_window_with_no_spots_and_no_denoise_is_the_picture_it_was_before() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_window_with_no_spots") {
            return;
        }
        let (root, cat, coll) = fixture("window-pin");
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let fnv = |b: &[u8]| b.iter().fold(0xcbf29ce484222325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x100000001b3));
        crate::export::release_window_engine();
        let plain = crate::export::develop_window(&cat, &a, [0.25, 0.0, 0.5, 0.5], WINDOW_MAX_EDGE, &CancelFlag::default()).unwrap();
        cat.develop_set(&pathkey::canon(&a), r#"{"exposure": 1.0, "contrast": 20}"#).unwrap();
        let edited = crate::export::develop_window(&cat, &a, [0.0, 0.0, 1.0, 1.0], WINDOW_MAX_EDGE, &CancelFlag::default()).unwrap();
        assert_eq!((fnv(&plain.rgb), fnv(&edited.rgb)), (0x722ac44117ef7e1d, 0xfe7e2c9f5333e5b1), "the window of a photo with no spots and no denoise changed");
        crate::export::release_window_engine();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1039, measured, not a check: the 100% window of a photo with a spot that was never filled runs the real Remove model inside the draw. Prints the
    /// window's time with the spots' fills not yet in the disk cache (the model runs) and again with them (a read). Needs the removal model installed.
    /// `SL_REAL_PHOTO=<a photo> cargo test -p storylight --bin storylight window_with_a_never_filled_spot -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn window_with_a_never_filled_spot_on_the_real_model() {
        let Ok(photo) = std::env::var("SL_REAL_PHOTO") else { return };
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("window_with_a_never_filled_spot") {
            return;
        }
        if let Err(why) = crate::fills_job::availability() {
            eprintln!("#1039 timing: the removal model is not installed ({why}); nothing measured");
            return;
        }
        let (root, cat, _coll) = fixture("window-real-model");
        let src = pathkey::canon(&photo);
        // a spot at a place the user never filled: the position is made from the photo's own path so another run asks another spot
        let h = src.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        let (cx, cy) = (0.3 + (h % 40) as f64 / 100.0, 0.3 + ((h / 40) % 40) as f64 / 100.0);
        cat.develop_set(&src, &format!(r#"{{"removals":[{{"kind":"circle","cx":{cx},"cy":{cy},"r":0.01,"feather":20.0}}]}}"#)).unwrap();
        let cancel = CancelFlag::default();
        for (what, release) in [("first window (the model runs)", true), ("same spot again, fresh engine (a disk-cache read)", true)] {
            if release {
                crate::export::release_window_engine();
            }
            let t = std::time::Instant::now();
            let img = crate::export::develop_window(&cat, &src, [0.4, 0.4, 0.2, 0.2], WINDOW_MAX_EDGE, &cancel);
            eprintln!("#1039 timing: {what}: {:.0} ms ({})", t.elapsed().as_secs_f64() * 1e3, img.map(|i| format!("{}x{}", i.w, i.h)).unwrap_or_else(|e| e.message()));
        }
        crate::export::release_window_engine();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #636, measured: how long a full-resolution window of a real raw takes, the part of
    /// "click to sharp" that is ours (the page adds its 180 ms rest and the image decode).
    /// `SL_REAL_RAW=<a .CR3> cargo test -p storylight --bin storylight window_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn window_timing_on_a_real_raw() {
        let Ok(raw) = std::env::var("SL_REAL_RAW") else {
            eprintln!("skipping: SL_REAL_RAW names no raw");
            return;
        };
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("window_timing_on_a_real_raw") {
            return;
        }
        let (root, cat, _coll) = fixture("window-timing");
        crate::export::release_window_engine(); // the first ask is a cold one
        // What a 2560x1440 view asks for (the view and 20% of it past each side), as fractions of a
        // 45 MP frame: 100% shows 2560 of 8192 photosites across; 8x of fitted shows an eighth.
        let cases = [("100%, centre", [0.28, 0.31, 0.44, 0.37]), ("100%, panned", [0.0, 0.0, 0.44, 0.37]), ("8x, centre", [0.41, 0.41, 0.175, 0.175]), ("8x, other", [0.20, 0.55, 0.175, 0.175])];
        for round in 0..2 {
            for (label, win) in cases {
                let t = std::time::Instant::now();
                let png = render_window(&cat, &raw, win).expect("a window of the raw");
                let ms = t.elapsed().as_millis();
                let (w, h) = (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()));
                eprintln!("round {round} {label:<14} {ms:>5} ms  {w}x{h} px, {} KB (PNG)", png.len() / 1024);
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_photo_is_generated_when_a_render_of_it_as_it_is_now_exists_and_embedded_until_then() {
        let (root, cat, coll) = fixture("kind");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        assert_eq!(thumb_kind(&cat, &a), ThumbKind::Embedded, "no render: the camera's picture, as a stand-in");
        let drawn = encode_jpeg(&vec![90u8; 64 * 32 * 3], 64, 32, QUALITY, &ExportMeta::default()).unwrap();
        rendered_put(&key_for(&cat, &a, LONG_EDGE).unwrap(), &drawn);
        assert_eq!(thumb_kind(&cat, &a), ThumbKind::Generated);
        cat.develop_set(&a, r#"{"exposure_ev":0.5}"#).unwrap();
        assert_eq!(thumb_kind(&cat, &a), ThumbKind::Embedded, "an edit makes the render stale: embedded (marked) until the new one lands");
        assert_eq!((ThumbKind::Generated.as_str(), ThumbKind::Embedded.as_str()), ("thumb-generated", "thumb-embedded"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1091: a tool's picture is the photo as it is now: drawn when missing, drawn again after an edit (never the camera's JPEG), and a photo that can't be
    /// drawn is an error that says why.
    #[test]
    fn a_fresh_thumb_is_drawn_when_missing_again_after_an_edit_and_an_error_when_it_cannot_be_drawn() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a_fresh_thumb") {
            return;
        }
        let (root, cat, coll) = fixture("fresh");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        let (first, made) = fresh_thumb(&cat, &a, 128).expect("a picture");
        assert!(made, "nothing was drawn: it is drawn now");
        assert_eq!(image::load_from_memory(&first).unwrap().to_rgb8().dimensions(), (128, 64));
        let (again, made) = fresh_thumb(&cat, &a, 128).unwrap();
        assert!(!made && again == first, "a current render is read, not drawn again");
        cat.develop_set(&a, r#"{"exposure":2.0}"#).unwrap();
        let (edited, made) = fresh_thumb(&cat, &a, 128).unwrap();
        assert!(made && edited != first, "an edit since: drawn again, and it shows the edit");
        let gone = coll.join("gone.png").to_string_lossy().into_owned();
        assert!(fresh_thumb(&cat, &gone, 128).is_err(), "a photo that can't be drawn is an error, not a stand-in");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The launch sweep takes a folder over its cap down under it, oldest first, and leaves one
    /// under its cap alone.
    #[test]
    fn the_launch_sweep_trims_a_rendered_folder_over_its_cap() {
        let (root, _cat, _coll) = fixture("sweep");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for k in ["k1", "k2", "k3"] {
            rendered_put(k, &[7u8; 1000]);
            std::thread::sleep(std::time::Duration::from_millis(30)); // distinct write times
        }
        let left = || std::fs::read_dir(storylight_ingest::rendered::rendered_dir()).unwrap().count();
        let launched = std::time::SystemTime::now();
        assert_eq!(sweep_now(10_000, launched), (0, 0), "under its cap: nothing goes");
        assert_eq!(left(), 3);
        let (n, freed) = sweep_now(2_500, launched);
        assert_eq!((n, freed, left()), (1, 1000, 2), "over its cap: the oldest goes, down to 80% of it");
        assert!(rendered_try("k1").is_none() && rendered_try("k3").is_some(), "the oldest is the one gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Develop's first picture is the cached render when there is one (no GPU needed to read it).
    #[test]
    fn develop_opens_on_a_picture_full_view_drew() {
        let (root, cat, coll) = fixture("handoff");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        assert!(cached_rgba8(&cat, &a, 256).is_none(), "nothing drawn yet: Develop falls back to the camera's preview");
        let drawn = encode_jpeg(&vec![128u8; 64 * 32 * 3], 64, 32, QUALITY, &ExportMeta::default()).unwrap();
        rendered_put(&key_for(&cat, &a, 256).unwrap(), &drawn);
        let (rgba, w, h) = cached_rgba8(&cat, &a, 256).unwrap();
        assert_eq!((w, h), (64, 32), "the drawn picture, not the file's own pixels");
        assert_eq!(rgba.len(), 64 * 32 * 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Measurement, not a check (#605): `SL_MEASURE_RAW=<a raw> cargo test -p storylight --bin
    /// storylight measure_rendered -- --ignored --nocapture`. Draws the photo at 800 and 2560 px,
    /// twice each, and prints the time of each stage and the size of the file.
    #[test]
    #[ignore]
    fn measure_rendered() {
        let _own = crate::export::engine_test_lock();
        let Ok(raw) = std::env::var("SL_MEASURE_RAW") else { return };
        let (root, cat, _coll) = fixture("measure");
        for le in [800u32, 2560, 800, 2560] {
            let t0 = std::time::Instant::now();
            let d = crate::export::develop_photo(&cat, &raw, Some(le), &CancelFlag::default(), &mut |_, _| true)
                .map_err(|f| f.message())
                .unwrap();
            let t1 = std::time::Instant::now();
            let img = d.image;
            let bytes = encode_jpeg(&img.rgb, img.w, img.h, QUALITY, &ExportMeta::default()).unwrap();
            let t2 = std::time::Instant::now();
            let path = root.join(format!("m{le}.jpg"));
            std::fs::write(&path, &bytes).unwrap();
            let t3 = std::time::Instant::now();
            eprintln!(
                "MEASURE {le}px -> {}x{}: develop (decode + render) {} ms, encode {} ms, write {} ms, {} KB",
                img.w, img.h, (t1 - t0).as_millis(), (t2 - t1).as_millis(), (t3 - t2).as_millis(), bytes.len() / 1024
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A picture is drawn once; the second ask reads the file. An edit draws a new one and
    /// leaves the old; nothing is enlarged; an unreadable photo is an error and keeps nothing.
    #[test]
    fn a_picture_is_drawn_once_an_edit_draws_another_and_a_missing_photo_keeps_nothing() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("a_picture_is_drawn_once") {
            return;
        }
        let (root, cat, coll) = fixture("once");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();

        let (first, hit) = render(&cat, &a, 256).unwrap();
        assert!(!hit, "the first ask draws the picture");
        assert_eq!(image::load_from_memory(&first).unwrap().to_rgb8().dimensions(), (256, 128), "fitted to the long edge");
        assert!(cached(&cat, &a, 256).is_some(), "and it is kept");
        let (again, hit) = render(&cat, &a, 256).unwrap();
        assert!(hit && again == first, "the second ask reads the file");

        let (big, _) = render(&cat, &a, 1000).unwrap();
        assert_eq!(image::load_from_memory(&big).unwrap().to_rgb8().dimensions(), (400, 200), "a source smaller than the edge is not enlarged");

        let spelled = a.replace('\\', "/").to_ascii_uppercase();
        cat.develop_set(&spelled, r#"{"exposure":2.0}"#).unwrap();
        assert!(cached(&cat, &a, 256).is_none(), "an edit is a new key: nothing is drawn for it yet");
        let (edited, hit) = render(&cat, &a, 256).unwrap();
        assert!(!hit && edited != first, "the edited photo is drawn again, and looks different");

        let gone = coll.join("gone.png").to_string_lossy().into_owned();
        assert!(render(&cat, &gone, 256).is_err(), "a photo that is not there is an error");
        assert!(cached(&cat, &gone, 256).is_none(), "and keeps nothing");
        let _ = std::fs::remove_dir_all(&root);
    }
}

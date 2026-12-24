//! `hdr.mosaic.open`, `hdr.mosaic.get`, `hdr.mosaic.render`: what the Eligibility tab reads (#626 4c-3).
//! The edits are `hdr.region.set` (hdr_region.rs); the engine is `storylight_pipeline::hdr_regions`.
//!
//! - **open** `{ "merge": <id> }`: gets the merge's Draft ready. The Draft is the exposures binned to a
//!   quarter of the frame, which takes the merge's own engine again over the raws (the aligned, graded
//!   exposures are not kept: they are tens of MB each, and the engine is deterministic, so the recipe
//!   is enough), so it is a task, answered with its id (`task/done` when ready); already ready, it
//!   answers `{ "ready": true }`. One Draft is kept, the last merge opened.
//! - **get** `{ "merge": <id> }`: the mosaic as the tab shows it: each region's tiles, share of the
//!   picture, choices, which exposures are usable there and their shares clipped, crushed and moved,
//!   and a coarse map of which region every part of the picture is in (for clicks).
//! - **render** `{ "merge": <id>, "selected"?: <region id> }`: the Draft under the mosaic's choices, as a
//!   JPEG file beside the recipe (the screen shows pictures over `thumb://`, never data URLs), the
//!   selected region outlined. About 90 ms for a bracket of three at 2048 wide.

use std::collections::HashSet;
use storylight_catalog::Catalog;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde_json::{json, Value};
use storylight_pipeline::hdr;
use storylight_pipeline::hdr_regions::{Draft, Mosaic, BIAS_MAX, BIAS_MIN, CLIPPED_MAX, CRUSHED_MAX, MOVED_MAX};
use storylight_pipeline::CancelFlag;

use crate::commands::{Ctx, Run};
use crate::tasks;

pub const OPEN: &str = "hdr.mosaic.open";
pub const GET: &str = "hdr.mosaic.get";
pub const RENDER: &str = "hdr.mosaic.render";

/// The Draft of the merge last opened, and the picture last rendered for it (deleted when the next replaces it).
static DRAFT: Mutex<Option<(String, Arc<Draft>)>> = Mutex::new(None);
static RENDERED: Mutex<Option<PathBuf>> = Mutex::new(None);
static CROPPED: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The least a crop is wide and high, in Draft pixels, so a small region is still shown with its surroundings.
const CROP_LEAST: usize = 240;
static OPENING: AtomicBool = AtomicBool::new(false);

/// How coarse the map of regions is: this many cells across (the height follows the picture).
const MAP_CELLS: usize = 160;

fn merge_of(payload: &Value) -> Result<String, String> {
    payload.get("merge").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| "merge is required (the merge's id)".into())
}

/// `open` and `get` also take `{ path }`, the merged file or one of its raws, instead of the id (#1075).
fn merge_or_path(cat: &Catalog, payload: &Value) -> Result<String, String> {
    match payload.get("path").and_then(Value::as_str).filter(|_| payload.get("merge").is_none()) {
        Some(path) => super::hdr::merge_for_path(cat, path).ok_or_else(|| "no HDR merge with regions made that file, or was made from it".into()),
        None => merge_of(payload),
    }
}

fn draft_of(merge: &str) -> Option<Arc<Draft>> {
    DRAFT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(m, _)| m == merge).map(|(_, d)| d.clone())
}

/// The mosaic stored for a merge.
fn mosaic_of(cat: &storylight_catalog::Catalog, merge: &str) -> Result<Mosaic, String> {
    let row = cat
        .hdr_mosaic_get(merge)
        .map_err(|e| e.to_string())?
        .ok_or("this merge has no mosaic (it was made before regions existed, or it was undone)")?;
    Mosaic::from_parts(&row.meta, &row.regions, &row.label)
}

// ------------------------------------------------------------------------------------------ open

pub fn open(ctx: &Ctx) -> Result<Run, String> {
    let merge = merge_or_path(ctx.cat, &ctx.msg.payload)?;
    if draft_of(&merge).is_some() {
        return Ok(Run::Done(json!({ "ready": true, "merge": merge })));
    }
    mosaic_of(ctx.cat, &merge)?;
    let recipe = super::hdr::recipe_json(&merge).ok_or("this merge's recipe is gone, so its Draft cannot be rebuilt")?;
    let made_by = recipe.get("engine").and_then(Value::as_str).unwrap_or("");
    let now = format!("{:016x}", hdr::ENGINE_ID);
    if made_by != now {
        return Err(format!(
            "this merge was made by another version of the merge engine ({}), so its Draft would not match its regions: make the merge again",
            if made_by.is_empty() { "unknown" } else { made_by }
        ));
    }
    let (req, _) = super::hdr::read_recipe(&merge).ok_or("this merge's recipe is gone, so its Draft cannot be rebuilt")?;
    if OPENING.swap(true, Ordering::SeqCst) {
        return Err("a Draft is already being made".into());
    }
    let spec = tasks::Spec {
        kind: "hdr-draft",
        label: "HDR Draft".into(),
        resource: tasks::Resource::IndexCpu,
        class: tasks::Class::Action,
        total: req.files.len() + 9,
        writes_disk: false,
    };
    let opened = merge.clone();
    let id = tasks::spawn_job_task(spec, move |task| {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                OPENING.store(false, Ordering::SeqCst);
            }
        }
        let _done = Done;
        let cancel = CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let mut done = 0usize;
        let mut frames = Vec::new();
        for f in &req.files {
            cancel.check()?;
            frames.push(super::hdr::load(f)?.0);
            done += 1;
            tasks::progress(task, done);
        }
        let base = req.files.iter().position(|f| super::hdr::same_file(f, &req.base)).ok_or_else(|| anyhow::anyhow!("the Base is not among the files"))?;
        let run = hdr::merge_set(frames, base, false, &cancel, &mut |_, _| {
            done += 1;
            tasks::progress(task, done);
        })?;
        cancel.check()?;
        let draft = Draft::from_run(&run, 4);
        *DRAFT.lock().unwrap_or_else(|e| e.into_inner()) = Some((merge.clone(), Arc::new(draft)));
        Ok(merge.clone())
    });
    Ok(Run::Done(json!({ "task": id, "merge": opened })))
}

// -------------------------------------------------------------------------------------------- get

/// The mosaic as the tab shows it.
pub fn summary(mosaic: &Mosaic) -> Value {
    summary_in(mosaic, 1)
}

/// [`summary`] with the map and the picture's size turned to EXIF orientation `o`, as the screen shows the picture.
pub fn summary_in(mosaic: &Mosaic, o: u32) -> Value {
    let total = (mosaic.w * mosaic.h).max(1) as f64;
    let regions: Vec<Value> = mosaic
        .regions
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "parent": r.parent,
                "active": r.active,
                "tiles": r.tiles.len(),
                "area": mosaic.region_px(r) as f64 / total,
                "choice": r.choice,
                "bias": (0..mosaic.sources).map(|s| r.bias_of(s)).collect::<Vec<_>>(),
                "usable": (0..mosaic.sources).map(|s| mosaic.region_usable(r, s)).collect::<Vec<_>>(),
                "stat": (0..mosaic.sources).map(|s| mosaic.region_stat(r, s)).collect::<Vec<_>>(),
            })
        })
        .collect();
    // which region each cell of a coarse grid is in, as u16 region ids (65535: none), little endian
    let (mw, mh) = (MAP_CELLS, (MAP_CELLS * mosaic.h / mosaic.w.max(1)).max(1));
    let cells = mosaic.pixel_regions(mw, mh);
    let (cells, mw, mh) = super::hdr_orient::orient_grid(&cells, mw, mh, o);
    let (ww, wh) = super::hdr_orient::oriented_dims(o, mosaic.w, mosaic.h);
    let bytes: Vec<u8> = cells
        .iter()
        .flat_map(|&i| mosaic.regions.get(i as usize).map_or(u16::MAX, |r| r.id as u16).to_le_bytes())
        .collect();
    json!({
        "sources": mosaic.sources,
        "working": { "w": ww, "h": wh },
        "limits": {
            "clipped": (CLIPPED_MAX * 100.0).round(),
            "crushed": (CRUSHED_MAX * 100.0).round(),
            "moved": (MOVED_MAX * 100.0).round(),
        },
        "bias_range": { "min": BIAS_MIN, "max": BIAS_MAX },
        "regions": regions,
        "map": { "w": mw, "h": mh, "ids": base64::engine::general_purpose::STANDARD.encode(bytes) },
    })
}

pub fn get(ctx: &Ctx) -> Result<Run, String> {
    let merge = merge_or_path(ctx.cat, &ctx.msg.payload)?;
    let mosaic = mosaic_of(ctx.cat, &merge)?;
    let mut v = summary_in(&mosaic, super::hdr_orient::of_merge(&merge));
    v["merge"] = json!(merge);
    let draft = draft_of(&merge);
    v["ready"] = json!(draft.is_some());
    // the typical share each exposure has in each region, as the Draft computes it under the choices and the
    // bias (Contribution, 4d): by the regions' order, so it sits beside them
    if let Some(d) = &draft {
        v["weights"] = json!(d.typical_weights(&mosaic));
    }
    // the saved picture was made with other choices than these: the tab offers to make it again
    v["behind"] = json!(super::hdr::behind(&merge, &mosaic.regions_json()));
    Ok(Run::Done(v))
}

// ----------------------------------------------------------------------------------------- render

/// White lines, two pixels wide, round the pixels of the region at index `sel`.
fn outline(rgb: &mut [u8], w: usize, h: usize, region_of: &[u32], sel: u32) {
    let mut edge: HashSet<usize> = HashSet::new();
    for y in 0..h {
        for x in 0..w {
            let p = y * w + x;
            if region_of[p] != sel {
                continue;
            }
            let border = x == 0 || y == 0 || x + 1 == w || y + 1 == h || region_of[p - 1] != sel || region_of[p + 1] != sel || region_of[p - w] != sel || region_of[p + w] != sel;
            if border {
                edge.insert(p);
            }
        }
    }
    for &p in &edge {
        for q in [p, p + 1, p + w] {
            if q < w * h {
                rgb[q * 3..q * 3 + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
    }
}

/// Colour the regions the screen names: each `tints` entry (a region's index in the mosaic and its colour) is blended
/// 35% of the way towards its colour; with `dim_others`, every pixel of no tinted region is darkened.
fn tint(rgb: &mut [u8], region_of: &[u32], tints: &[(u32, [u8; 3])], dim_others: bool) {
    for (p, &r) in region_of.iter().enumerate() {
        let px = &mut rgb[p * 3..p * 3 + 3];
        match tints.iter().find(|(i, _)| *i == r) {
            Some((_, c)) => {
                for k in 0..3 {
                    px[k] = (px[k] as f32 * 0.65 + c[k] as f32 * 0.35) as u8;
                }
            }
            None if dim_others => {
                for v in px.iter_mut() {
                    *v = (*v as f32 * 0.35) as u8;
                }
            }
            None => {}
        }
    }
}

/// `"#rrggbb"` as bytes.
fn parse_colour(v: &Value) -> Option<[u8; 3]> {
    let s = v.as_str()?.strip_prefix('#')?;
    let n = u32::from_str_radix(s, 16).ok().filter(|_| s.len() == 6)?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// The box `(x, y, w, h)` of the Draft that shows the region at `index` with its surroundings: its bounding box
/// widened by a quarter of its size each way, at least `least` pixels wide and high, kept inside the picture.
fn crop_box(region_of: &[u32], w: usize, h: usize, index: u32, least: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for (p, &r) in region_of.iter().enumerate().take(w * h) {
        if r == index {
            let (x, y) = (p % w, p / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x1 == 0 {
        return None;
    }
    let grow = |lo: usize, hi: usize, limit: usize| -> (usize, usize) {
        let size = (hi - lo).max(1);
        let (mut a, mut b) = (lo.saturating_sub(size / 4), (hi + size / 4).min(limit));
        let want = least.min(limit);
        if b - a < want {
            let mid = (lo + hi) / 2;
            a = mid.saturating_sub(want / 2).min(limit - want);
            b = a + want;
        }
        (a, b - a)
    };
    let (x, cw) = grow(x0, x1, w);
    let (y, ch) = grow(y0, y1, h);
    Some((x, y, cw, ch))
}

/// The pixels of `rgb` (`w` wide) inside the box, as a picture of the box's size.
fn cut(rgb: &[u8], w: usize, (x, y, cw, ch): (usize, usize, usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(cw * ch * 3);
    for row in y..y + ch {
        out.extend_from_slice(&rgb[(row * w + x) * 3..(row * w + x + cw) * 3]);
    }
    out
}

fn write_jpeg(path: &std::path::Path, w: u32, h: u32, rgb: Vec<u8>) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let img = image::RgbImage::from_raw(w, h, rgb).ok_or("the picture is the wrong size")?;
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 88);
    enc.encode_image(&img).map_err(|e| e.to_string())
}

fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// `hdr.mosaic.render { merge, selected, crop: true }`: the region and its surroundings cut from the Draft, no
/// outline, for looking at what the region is. `{ image, width, height, box: { x, y, w, h } }` in Draft pixels.
fn render_crop(draft: &Draft, mosaic: &Mosaic, merge: &str, id: u32) -> Result<Run, String> {
    let index = mosaic.regions.iter().position(|r| r.id == id && r.active).ok_or("no such region")?;
    let region_of = mosaic.pixel_regions(draft.w, draft.h);
    let (x, y, w, h) = crop_box(&region_of, draft.w, draft.h, index as u32, CROP_LEAST).ok_or("the region is too small to show")?;
    let o = super::hdr_orient::of_merge(merge);
    let (rgb, tw, th) = super::hdr_orient::orient_rgb(cut(&draft.render(mosaic), draft.w, (x, y, w, h)), w, h, o);
    // the box, in the Draft as the screen shows it (turned like the picture)
    let (ax, ay) = super::hdr_orient::oriented_point(o, draft.w, draft.h, x, y);
    let (bx, by) = super::hdr_orient::oriented_point(o, draft.w, draft.h, x + w - 1, y + h - 1);
    let (bx0, by0) = (ax.min(bx), ay.min(by));
    let path = super::hdr::recipe_dir().join(format!("{}.crop-{}.jpg", super::hdr::safe_name(merge), stamp()));
    write_jpeg(&path, tw as u32, th as u32, rgb)?;
    if let Some(old) = CROPPED.lock().unwrap_or_else(|e| e.into_inner()).replace(path.clone()) {
        let _ = std::fs::remove_file(old);
    }
    Ok(Run::Done(json!({ "image": path, "width": tw, "height": th, "box": { "x": bx0, "y": by0, "w": tw, "h": th } })))
}

pub fn render(ctx: &Ctx) -> Result<Run, String> {
    let merge = merge_of(&ctx.msg.payload)?;
    let draft = draft_of(&merge).ok_or("the Draft is not ready: open it first (hdr.mosaic.open)")?;
    let mosaic = mosaic_of(ctx.cat, &merge)?;
    // `selected` is a region id, or a list of them (all outlined)
    let selected_ids: Vec<u32> = match ctx.msg.payload.get("selected") {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_u64().map(|v| v as u32)).collect(),
        Some(v) => v.as_u64().map(|v| vec![v as u32]).unwrap_or_default(),
        None => Vec::new(),
    };
    let selected = selected_ids.first().copied();
    if ctx.msg.payload.get("crop").and_then(Value::as_bool).unwrap_or(false) {
        return render_crop(&draft, &mosaic, &merge, selected.ok_or("crop needs selected (a region id)")?);
    }
    let t = std::time::Instant::now();
    let mut rgb = draft.render(&mosaic);
    // `tints`: { "<region id>": "#rrggbb" } colours regions by what they may use (the screen decides the colours);
    // `dim_others`: the regions it names stand out against the rest.
    let tints: Vec<(u32, [u8; 3])> = ctx
        .msg
        .payload
        .get("tints")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(id, c)| {
                    let id: u32 = id.parse().ok()?;
                    let at = mosaic.regions.iter().position(|r| r.id == id && r.active)?;
                    Some((at as u32, parse_colour(c)?))
                })
                .collect()
        })
        .unwrap_or_default();
    let dim_others = ctx.msg.payload.get("dim_others").and_then(Value::as_bool).unwrap_or(false);
    let region_of = if selected_ids.is_empty() && tints.is_empty() && !dim_others { Vec::new() } else { mosaic.pixel_regions(draft.w, draft.h) };
    if !tints.is_empty() || dim_others {
        tint(&mut rgb, &region_of, &tints, dim_others);
    }
    for id in &selected_ids {
        if let Some(index) = mosaic.regions.iter().position(|r| r.id == *id && r.active) {
            outline(&mut rgb, draft.w, draft.h, &region_of, index as u32);
        }
    }
    let (rgb, tw, th) = super::hdr_orient::orient_rgb(rgb, draft.w, draft.h, super::hdr_orient::of_merge(&merge));
    let path = super::hdr::recipe_dir().join(format!("{}.draft-{}.jpg", super::hdr::safe_name(&merge), stamp()));
    write_jpeg(&path, tw as u32, th as u32, rgb)?;
    // the picture before this one is no longer shown
    if let Some(old) = RENDERED.lock().unwrap_or_else(|e| e.into_inner()).replace(path.clone()) {
        let _ = std::fs::remove_file(old);
    }
    crate::applog::perf("hdr draft render", t.elapsed().as_secs_f64() * 1000.0, 300.0);
    Ok(Run::Done(json!({ "image": path, "width": tw, "height": th })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_pipeline::hdr_regions::{Choice, TileStat};

    /// 96x96, a 6x6 grid of tiles, two exposures: the second is crushed in the left half.
    fn mosaic() -> Mosaic {
        let (w, h, cols, rows) = (96usize, 96usize, 6usize, 6usize);
        let label: Vec<u32> = (0..w * h).map(|p| ((p / w) * rows / h * cols + (p % w) * cols / w) as u32).collect();
        let crushed = TileStat { clipped: 0, crushed: 90, moved: 0 };
        let stat: Vec<Vec<TileStat>> = (0..36).map(|t| vec![TileStat::default(), if t % 6 < 3 { crushed } else { TileStat::default() }]).collect();
        let feat: Vec<[f32; 5]> = (0..36).map(|t| [-3.0, 0.0, 0.0, ((t % 6) as f32 + 0.5) * 16.0, ((t / 6) as f32 + 0.5) * 16.0]).collect();
        Mosaic::build(&label, 36, w, h, stat, feat)
    }

    /// #723 step 1: a portrait bracket's map is turned like the picture, so a click on a known region still hits it.
    #[test]
    fn the_map_is_turned_with_the_picture_so_a_click_hits_the_same_region() {
        let m = mosaic();
        let ids = |v: &Value| -> (usize, usize, Vec<u16>) {
            let bytes = base64::engine::general_purpose::STANDARD.decode(v["map"]["ids"].as_str().unwrap()).unwrap();
            let w = v["map"]["w"].as_u64().unwrap() as usize;
            let h = v["map"]["h"].as_u64().unwrap() as usize;
            (w, h, bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect())
        };
        let (w, h, flat) = ids(&summary_in(&m, 1));
        // (this mosaic is square, so a quarter turn keeps the map's size; hdr_orient's tests cover the swap)
        assert!(w > 0 && h > 0);
        for o in [2u32, 3, 4, 5, 6, 7, 8] {
            let v = summary_in(&m, o);
            let (tw, th, turned) = ids(&v);
            assert_eq!((tw, th), super::super::hdr_orient::oriented_dims(o, w, h), "orientation {o}");
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w / 3, h / 2), (w - 1, h - 1)] {
                let (nx, ny) = super::super::hdr_orient::oriented_point(o, w, h, x, y);
                assert_eq!(turned[ny * tw + nx], flat[y * w + x], "orientation {o}: cell ({x}, {y}) is ({nx}, {ny}) in the turned map");
            }
        }
        // the working size is turned too
        let v6 = summary_in(&m, 6);
        assert_eq!((v6["working"]["w"].as_u64(), v6["working"]["h"].as_u64()), (Some(m.h as u64), Some(m.w as u64)));
    }

    #[test]
    fn the_summary_says_what_the_tab_shows() {
        let m = mosaic();
        let v = summary(&m);
        assert_eq!(v["sources"], json!(2));
        let regions = v["regions"].as_array().unwrap();
        assert_eq!(regions.len(), 2);
        let area: f64 = regions.iter().map(|r| r["area"].as_f64().unwrap()).sum();
        assert!((area - 1.0).abs() < 1e-9, "the regions cover the picture: {area}");
        let left = regions.iter().find(|r| r["usable"] == json!([true, false])).expect("the region where exposure 2 is crushed");
        assert_eq!(left["stat"][1]["crushed"], json!(90));
        assert_eq!(left["choice"], json!(["auto", "auto"]));
        assert_eq!(left["active"], json!(true));
        // the map: u16 region ids, the left cell in one region and the right in the other
        let ids = base64::engine::general_purpose::STANDARD.decode(v["map"]["ids"].as_str().unwrap()).unwrap();
        let (mw, mh) = (v["map"]["w"].as_u64().unwrap() as usize, v["map"]["h"].as_u64().unwrap() as usize);
        assert_eq!(ids.len(), 2 * mw * mh);
        let at = |x: usize, y: usize| u16::from_le_bytes([ids[2 * (y * mw + x)], ids[2 * (y * mw + x) + 1]]);
        assert_ne!(at(2, mh / 2), at(mw - 3, mh / 2));
        assert_eq!(at(2, mh / 2) as u64, left["id"].as_u64().unwrap());
    }

    #[test]
    fn the_crop_is_the_region_with_a_quarter_of_its_size_round_it_and_stays_in_the_picture() {
        let m = mosaic();
        let region_of = m.pixel_regions(96, 96);
        let left = m.regions.iter().position(|r| !m.region_usable(r, 1)).unwrap() as u32;
        let right = m.regions.iter().position(|r| m.region_usable(r, 1)).unwrap() as u32;
        // the left half, x 0..48: a quarter of 48 more on the right, nothing past the picture on the left
        assert_eq!(crop_box(&region_of, 96, 96, left, 8), Some((0, 0, 60, 96)));
        assert_eq!(crop_box(&region_of, 96, 96, right, 8), Some((36, 0, 60, 96)));
        // a small region is shown at least `least` wide and high (inside the picture), centred on itself
        let mut tiny = vec![u32::MAX; 96 * 96];
        for y in 40..44 {
            for x in 50..54 {
                tiny[y * 96 + x] = 3;
            }
        }
        let (x, y, w, h) = crop_box(&tiny, 96, 96, 3, 32).unwrap();
        assert_eq!((w, h), (32, 32));
        assert!(x <= 50 && x + w >= 54 && y <= 40 && y + h >= 44 && x + w <= 96 && y + h <= 96, "{x} {y} {w} {h}");
        assert_eq!(crop_box(&tiny, 96, 96, 9, 32), None, "no such region");
    }

    #[test]
    fn the_crop_is_cut_from_the_picture_without_any_outline() {
        let w = 8;
        let rgb: Vec<u8> = (0..w * 6 * 3).map(|i| (i % 251) as u8).collect();
        let out = cut(&rgb, w, (2, 1, 3, 2));
        assert_eq!(out.len(), 3 * 2 * 3);
        assert_eq!(out[..9], rgb[(w + 2) * 3..(w + 2) * 3 + 9], "the first row of the box, pixel for pixel");
        assert_eq!(out[9..], rgb[(2 * w + 2) * 3..(2 * w + 2) * 3 + 9]);
    }

    #[test]
    fn a_bias_shows_in_the_summary_as_a_factor_per_exposure() {
        let mut m = mosaic();
        let right = m.regions.iter().find(|r| m.region_usable(r, 1)).unwrap().id;
        let bias_of = |m: &Mosaic, id: u32| summary(m)["regions"].as_array().unwrap().iter().find(|r| r["id"] == json!(id)).unwrap()["bias"].clone();
        assert_eq!(bias_of(&m, right), json!([1.0, 1.0]), "no bias is 1 each");
        m.set_bias(right, 1, 4.0).unwrap();
        assert_eq!(bias_of(&m, right), json!([1.0, 4.0]));
        assert_eq!(summary(&m)["bias_range"], json!({ "min": 0.125, "max": 8.0 }));
    }

    #[test]
    fn a_choice_and_a_refine_show_in_the_summary() {
        let mut m = mosaic();
        let right = m.regions.iter().find(|r| m.region_usable(r, 1)).unwrap().id;
        m.set_choice(right, 1, Choice::Exclude).unwrap();
        m.refine(right).unwrap();
        let v = summary(&m);
        let regions = v["regions"].as_array().unwrap();
        assert!(regions.len() > 3);
        let parent = regions.iter().find(|r| r["id"] == json!(right)).unwrap();
        assert_eq!(parent["active"], json!(false));
        let kids: Vec<&Value> = regions.iter().filter(|r| r["parent"] == json!(right)).collect();
        assert!(kids.len() >= 2 && kids.iter().all(|k| k["active"] == json!(true) && k["choice"] == json!(["auto", "exclude"])));
    }

    #[test]
    fn tinted_regions_are_blended_towards_their_colour_and_the_rest_dimmed_on_request() {
        let mut rgb = vec![100u8; 4 * 3];
        tint(&mut rgb, &[0, 0, 1, u32::MAX], &[(0, [255, 0, 0])], false);
        assert_eq!(&rgb[0..3], &[154, 65, 65], "35% of the way to red");
        assert_eq!(&rgb[6..9], &[100, 100, 100], "an untinted region is left alone");
        let mut rgb = vec![100u8; 2 * 3];
        tint(&mut rgb, &[0, 1], &[(0, [255, 0, 0])], true);
        assert_eq!(&rgb[3..6], &[35, 35, 35], "the rest is darkened");
        assert_eq!(parse_colour(&json!("#ff9611")), Some([255, 150, 17]));
        assert_eq!(parse_colour(&json!("red")), None);
    }

    #[test]
    fn the_selected_region_is_outlined_and_nothing_else_is() {
        let m = mosaic();
        let (w, h) = (32usize, 32usize);
        let region_of = m.pixel_regions(w, h);
        let mut rgb = vec![10u8; w * h * 3];
        outline(&mut rgb, w, h, &region_of, 0);
        let white = |p: usize| rgb[p * 3..p * 3 + 3] == [255, 255, 255];
        let left_edge = (0..h).filter(|&y| white(y * w)).count();
        assert_eq!(left_edge, h, "the picture's own edge is outlined");
        let centre_of_other = (h / 2) * w + w - 4;
        assert!(!white(centre_of_other), "inside the other region nothing is drawn");
        let seam = (0..w).filter(|&x| white((h / 2) * w + x)).count();
        assert!(seam >= 2, "the seam between the two regions is drawn");
    }

    #[test]
    fn a_request_names_the_merge() {
        assert!(merge_of(&json!({})).is_err());
        assert!(merge_of(&json!({ "merge": "" })).is_err());
        assert_eq!(merge_of(&json!({ "merge": "m-1" })).unwrap(), "m-1");
    }
}

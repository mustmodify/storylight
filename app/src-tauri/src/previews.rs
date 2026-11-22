//! Winnow's decoded previews (#579, slice 2): the full-size embedded preview of each frame
//! of the page on screen, held so that press-and-hold zoom is a crop (about 10 ms), not a
//! decode (about 400 ms each).
//!
//! Measured (crates/library/examples/winnow_probe.rs, 8 consecutive R5 frames, 2026-09-13):
//! one decode 329-424 ms and 128 MB of RGB; all 8 held 1052 MB (peak 1065 MB); the 8
//! decoded on 2 / 4 / 8 threads in 856 / 505 / 303 ms; a 700 px crop 1 ms plus 9 ms of JPEG.
//!
//! What may be held is bounded by the number the wanted list uses
//! ([`crate::decodes::budget_bytes`]), shared with Develop's held decodes: the previews get
//! what that budget leaves after the decodes, and never more than [`MOST_HELD`]. Frames
//! that do not fit are decoded for each request instead (slower, never refused).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use image::RgbImage;
use serde::Serialize;
use storylight_ingest::pathkey::canon;

use crate::decodes::budget_bytes;
use storylight_metrics::place::Place;

/// Most previews held at once: one page of Winnow.
pub const MOST_HELD: usize = 8;

/// What one preview holds when none is known yet: an R5's 8192 x 5464 RGB8 (measured 128 MB).
pub const ESTIMATE_BYTES: usize = 128 * 1024 * 1024;

/// Most decodes at once: 8 previews take 505 ms on 4 threads, 856 ms on 2.
const DECODERS: usize = 4;

/// What the previews may hold in all: the shared budget, less what Develop's decodes
/// hold. `preview_held` is part of the memory already used, as the decode store's own
/// bytes are in [`budget_bytes`].
pub fn allowed_bytes(available: usize, decode_held: usize, preview_held: usize) -> usize {
    budget_bytes(available, decode_held.saturating_add(preview_held)).saturating_sub(decode_held)
}

/// What to do when the page on screen is `page` (frames nearest the cursor first):
/// keep the first frames that fit the allowance (at most [`MOST_HELD`]), evict every
/// held preview not kept (a page that moved on, or no room), decode the kept ones not held.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub keep: Vec<String>,
    pub evict: Vec<String>,
    pub decode: Vec<String>,
}

pub fn plan(held: &[(String, usize)], page: &[String], estimate: usize, allowed: usize) -> Plan {
    let entry = held.iter().map(|(_, b)| *b).max().unwrap_or(estimate).max(1);
    let capacity = (allowed / entry).min(MOST_HELD);
    let keep: Vec<String> = page.iter().take(capacity).cloned().collect();
    let evict = held.iter().filter(|(k, _)| !keep.contains(k)).map(|(k, _)| k.clone()).collect();
    let decode = keep.iter().filter(|k| !held.iter().any(|(h, _)| h == *k)).cloned().collect();
    Plan { keep, evict, decode }
}

// ---- the matching point ---------------------------------------------------------------

/// A face box, `[x1, y1, x2, y2]` as fractions of the upright frame.
pub type FaceBox = [f32; 4];

fn centre(f: &FaceBox) -> (f32, f32) {
    ((f[0] + f[2]) / 2.0, (f[1] + f[3]) / 2.0)
}

fn size(f: &FaceBox) -> f32 {
    ((f[2] - f[0]) + (f[3] - f[1])) / 2.0
}

/// How far a face of another frame is from the held one, by place and size.
fn face_distance(a: &FaceBox, b: &FaceBox) -> f32 {
    let (ca, cb) = (centre(a), centre(b));
    ((ca.0 - cb.0).powi(2) + (ca.1 - cb.1).powi(2)).sqrt() + (size(a) - size(b)).abs()
}

/// A face nearer than this (place plus size, as fractions of the frame) is the same face.
const SAME_FACE: f32 = 0.2;

/// Where each frame should zoom for a press at (`x`, `y`) (fractions of the held frame):
/// if the press is on a face of the held frame, the same spot of the face found nearest
/// the same place and size in each other frame (so the eyes line up when the subject
/// moved), `matched`; otherwise, or when no face matches, the same fractions, not
/// matched, so a mismatch is never mistaken for a match.
pub fn match_points(held_faces: &[FaceBox], x: f32, y: f32, others: &[Vec<FaceBox>]) -> Vec<(f32, f32, bool)> {
    let on = held_faces.iter().find(|f| x >= f[0] && x <= f[2] && y >= f[1] && y <= f[3]);
    others
        .iter()
        .map(|faces| {
            let Some(h) = on else { return (x, y, false) };
            let best = faces.iter().map(|f| (face_distance(h, f), f)).filter(|(d, _)| *d < SAME_FACE).min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, f)) = best else { return (x, y, false) };
            let (w, hh) = ((h[2] - h[0]).max(1e-6), (h[3] - h[1]).max(1e-6));
            (f[0] + (x - h[0]) / w * (f[2] - f[0]), f[1] + (y - h[1]) / hh * (f[3] - f[1]), true)
        })
        .collect()
}

/// One frame's zoom point, for the UI.
#[derive(Serialize, Debug, PartialEq)]
pub struct Point {
    pub path: String,
    pub cx: f32,
    pub cy: f32,
    pub matched: bool,
    /// The frame's upright size in pixels (0 when unknown).
    pub w: u32,
    pub h: u32,
}

/// The frame's luminance at the thumbnail cache's 320 px, for registering frames to each
/// other; `None` when its thumbnail is not cached (the zoom then falls back to fractions).
fn luma_plane(path: &str) -> Option<(Vec<f32>, usize, usize)> {
    let bytes = storylight_ingest::thumbnail_cache_try(path, 320)?;
    let img = image::load_from_memory(&bytes).ok()?.to_luma8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    Some((img.into_raw().into_iter().map(f32::from).collect(), w, h))
}

/// The share of compared bitmap pixels that may still disagree after the shift for a
/// frame to count as registered. A mismatch above it is shown as "not matched".
const REGISTERED_XOR_MAX: f64 = 0.2;

/// The point of `other` that matches (`x`, `y`) of the base frame, by the whole-frame shift
/// between their luminance planes, in fractions; `None` when they do not register (a
/// different size or scene, or a shift the search cannot find).
fn registered_point(base: &(Vec<f32>, usize, usize), other: &(Vec<f32>, usize, usize), x: f32, y: f32) -> Option<(f32, f32)> {
    if base.1 != other.1 || base.2 != other.2 {
        return None;
    }
    // About 15% of the frame, as far as the search can see.
    let max_shift = (base.1.max(base.2) as f32 * 0.15) as i32;
    let a = storylight_pipeline::hdr::align_luma(&base.0, &other.0, base.1, base.2, max_shift);
    if a.capped || a.xor_after > REGISTERED_XOR_MAX {
        return None;
    }
    Some((x + a.shift.0 as f32 / base.1 as f32, y + a.shift.1 as f32 / base.2 as f32))
}

fn faces_of(path: &str) -> Vec<FaceBox> {
    storylight_library::stored_face_boxes(std::path::Path::new(path)).unwrap_or_default()
}

/// The zoom point of every frame in `paths` for a press at (`x`, `y`) on `held`.
pub fn points(held: &str, x: f32, y: f32, paths: &[String]) -> Vec<Point> {
    let held_faces = faces_of(held);
    let others: Vec<Vec<FaceBox>> = paths.iter().map(|p| if canon(p) == canon(held) { held_faces.clone() } else { faces_of(p) }).collect();
    let mut at = match_points(&held_faces, x, y, &others);
    // Frames the faces did not match: register them to the held frame and shift the
    // point by what they moved (a stack is near-duplicates, so the shift is small).
    let base = luma_plane(held);
    for (i, p) in paths.iter().enumerate() {
        if at[i].2 || canon(p) == canon(held) {
            continue;
        }
        if let (Some(b), Some(o)) = (base.as_ref(), luma_plane(p)) {
            if let Some((cx, cy)) = registered_point(b, &o, x, y) {
                at[i] = (cx, cy, true);
            }
        }
    }
    paths
        .iter()
        .zip(at)
        .map(|(p, (cx, cy, matched))| {
            let (w, h) = storylight_ingest::capture::read_exif(std::path::Path::new(p)).and_then(|f| f.width.zip(f.height)).unwrap_or((0, 0));
            // The held frame is where the pointer is, by definition.
            let held_frame = canon(p) == canon(held);
            Point { path: p.clone(), cx: if held_frame { x } else { cx }, cy: if held_frame { y } else { cy }, matched: matched || held_frame, w, h }
        })
        .collect()
}

// ---- the store ------------------------------------------------------------------------

#[derive(Default)]
struct Store {
    held: HashMap<String, Arc<RgbImage>>,
    /// The page on screen, canonical keys, nearest the cursor first.
    page: Vec<String>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn bytes_of(img: &RgbImage) -> usize {
    img.width() as usize * img.height() as usize * 3
}

/// Bytes the previews hold now.
pub fn held_bytes() -> usize {
    store().held.values().map(|i| bytes_of(i)).sum()
}

/// The same four decoders as the plain gate in [`declare_page`], handed to the best-placed waiter when `STORYLIGHT_RANKED_PERMITS=1` (#987 B2):
/// the page's own order (frames nearest the cursor first), so a frame the user moved away from while it waited goes last. Used instead of
/// the plain gate, never beside it.
static PREVIEW_GATE: crate::ranked_gate::RankedGate = crate::ranked_gate::RankedGate::new(DECODERS, preview_rank, storylight_metrics::place::PASS_OVER_CAP);

/// Where a waiting preview stands now: its position in the page last declared (place on screen, order = position), or elsewhere when the
/// page has moved on and it is no longer in it.
fn preview_rank(photo: Option<&str>) -> (Place, u64) {
    let Some(key) = photo else { return (Place::Upkeep, u64::MAX) };
    rank_in(&store().page, key)
}

fn rank_in(page: &[String], key: &str) -> (Place, u64) {
    match page.iter().position(|k| k == key) {
        Some(i) => (Place::OnScreen, i as u64),
        None => (Place::Elsewhere, u64::MAX),
    }
}

/// The page on screen is `paths` (frames nearest the cursor first): hold what fits the
/// shared budget, drop the rest, and decode what is missing in the background (at most
/// [`DECODERS`] at once). `available` and `decode_held` are the memory the budget is
/// planned from and what Develop's decodes hold.
pub fn declare_page(paths: Vec<String>, available: usize, decode_held: usize) {
    let keys: Vec<String> = paths.iter().map(|p| canon(p)).collect();
    let (todo, evicted) = {
        let mut s = store();
        s.page = keys.clone();
        let held: Vec<(String, usize)> = s.held.iter().map(|(k, v)| (k.clone(), bytes_of(v))).collect();
        let preview_held: usize = held.iter().map(|(_, b)| *b).sum();
        let p = plan(&held, &keys, ESTIMATE_BYTES, allowed_bytes(available, decode_held, preview_held));
        for k in &p.evict {
            s.held.remove(k);
        }
        let todo: Vec<(String, String)> = p.decode.iter().filter_map(|k| keys.iter().position(|x| x == k).map(|i| (k.clone(), paths[i].clone()))).collect();
        (todo, p.evict.len())
    };
    if evicted > 0 || !todo.is_empty() {
        crate::applog::proc(&format!("winnow: page of {}: {} previews dropped, {} to decode", keys.len(), evicted, todo.len()));
    }
    for (key, path) in todo {
        tauri::async_runtime::spawn(async move {
            static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(DECODERS);
            let _permit = if crate::ranked_gate::ranked_on() {
                crate::tasks::Admission::Ranked(PREVIEW_GATE.acquire(Some(&key)).await)
            } else {
                let Ok(p) = GATE.acquire().await else { return };
                crate::tasks::Admission::Plain(p)
            };
            // The page may have moved on while this waited.
            if !store().page.contains(&key) {
                return;
            }
            let p = path.clone();
            let t = std::time::Instant::now();
            let decoded = tauri::async_runtime::spawn_blocking(move || storylight_ingest::preview_rgb_full(&p)).await;
            if let Ok(Ok(img)) = decoded {
                let mut s = store();
                if s.page.contains(&key) {
                    crate::applog::perf(&format!("winnow preview {}", crate::applog::base(&path)), t.elapsed().as_secs_f64() * 1000.0, 1500.0);
                    s.held.insert(key, Arc::new(img));
                }
            }
        });
    }
}

/// Winnow closed: drop everything.
pub fn release() {
    let mut s = store();
    s.held.clear();
    s.page.clear();
}

/// The 100% crop of `path` around (`cx`, `cy`): from the held preview, else decoded for
/// this request (and not kept).
pub fn crop(path: &str, cx: f32, cy: f32, size: u32) -> anyhow::Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    let held = store().held.get(&canon(path)).cloned();
    match held {
        Some(img) => storylight_ingest::crop_jpeg(&img, cx, cy, size),
        None => storylight_ingest::preview_crop_jpeg(path, cx, cy, size),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_waiting_preview_ranks_by_its_place_in_the_page() {
        let page: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rank_in(&page, "a"), (Place::OnScreen, 0), "nearest the cursor first");
        assert_eq!(rank_in(&page, "c"), (Place::OnScreen, 2));
        assert_eq!(rank_in(&page, "z"), (Place::Elsewhere, u64::MAX), "the page moved on without it");
        assert_eq!(rank_in(&[], "a").0, Place::Elsewhere);
    }

    use super::*;

    const GB: usize = 1024 * 1024 * 1024;
    const MB: usize = 1024 * 1024;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// One number bounds the previews and Develop's decodes together: the previews get what
    /// the budget leaves, and filling them does not shrink it (their bytes are in the used memory).
    #[test]
    fn the_previews_share_the_decode_budget() {
        // 4 GB available, nothing held: 40% = 1.6 GB, all of it the previews'.
        assert_eq!(allowed_bytes(4 * GB, 0, 0), budget_bytes(4 * GB, 0));
        // Develop holds 1 GB: the previews get the 0.6 GB that is left.
        let budget = budget_bytes(4 * GB, GB);
        assert_eq!(allowed_bytes(4 * GB, GB, 0), budget - GB);
        // The previews holding memory lowers `available` by what they hold: the same allowance.
        assert_eq!(allowed_bytes(4 * GB - 512 * MB, GB, 512 * MB), allowed_bytes(4 * GB, GB, 0));
        // Develop already over the budget: nothing for the previews, no underflow.
        assert_eq!(allowed_bytes(GB, 2 * GB, 0), 0);
    }

    #[test]
    fn a_page_is_held_up_to_what_fits_and_the_rest_is_dropped() {
        let page = s(&["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        // Room for three 128 MB previews: the first three of the page (nearest the cursor) are kept.
        let p = plan(&[], &page, 128 * MB, 3 * 128 * MB + 1);
        assert_eq!(p.keep, s(&["a", "b", "c"]));
        assert_eq!(p.decode, s(&["a", "b", "c"]));
        assert!(p.evict.is_empty());
        // Plenty of room: still at most 8, a page of Winnow.
        let p = plan(&[], &page, 128 * MB, 100 * GB);
        assert_eq!(p.keep.len(), MOST_HELD);
        // No room at all: nothing held, nothing refused (requests decode for themselves).
        let p = plan(&[], &page, 128 * MB, 10 * MB);
        assert!(p.keep.is_empty() && p.decode.is_empty());
    }

    #[test]
    fn a_page_that_moved_on_evicts_what_it_no_longer_shows() {
        let held = vec![("a".to_string(), 128 * MB), ("b".to_string(), 128 * MB), ("c".to_string(), 128 * MB)];
        // The new page keeps b, drops a and c, and needs d decoded.
        let p = plan(&held, &s(&["b", "d"]), 128 * MB, 10 * GB);
        assert_eq!(p.keep, s(&["b", "d"]));
        assert_eq!(p.evict, s(&["a", "c"]));
        assert_eq!(p.decode, s(&["d"]));
        // The allowance shrank to two: the farthest of the page goes too.
        let p = plan(&held, &s(&["a", "b", "c"]), 128 * MB, 2 * 128 * MB + 1);
        assert_eq!(p.keep, s(&["a", "b"]));
        assert_eq!(p.evict, s(&["c"]));
        assert!(p.decode.is_empty());
    }

    #[test]
    fn a_press_on_a_face_zooms_every_frame_on_its_own_face() {
        // Held frame: a face at (0.30..0.40, 0.20..0.40); the press is on its left eye.
        let held = [[0.30, 0.20, 0.40, 0.40]];
        // Frame 2: the subject moved right and the camera tilted: the same face is at (0.34..0.44, 0.24..0.44).
        // Frame 3: another person only, far away: no match.
        let others = vec![vec![[0.34, 0.24, 0.44, 0.44]], vec![[0.70, 0.60, 0.80, 0.80]], vec![]];
        let at = match_points(&held, 0.32, 0.25, &others);
        assert!(at[0].2 && (at[0].0 - 0.36).abs() < 1e-4 && (at[0].1 - 0.29).abs() < 1e-4, "{:?}", at[0]);
        assert!(!at[1].2 && at[1].0 == 0.32 && at[1].1 == 0.25, "a face elsewhere is not the same face: {:?}", at[1]);
        assert!(!at[2].2, "a frame with no face is not matched");
        // A press off every face: the same fractions everywhere, none matched.
        let at = match_points(&held, 0.8, 0.8, &others);
        assert!(at.iter().all(|a| !a.2 && a.0 == 0.8 && a.1 == 0.8));
    }
}

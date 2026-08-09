//! Tauri commands for the library view: catalog → collection → grouping → image.

use std::path::{Path, PathBuf};

use storylight_ingest as ing;
use storylight_library as lib;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Every collection Storylight knows about — currently everything imported.
#[tauri::command]
pub fn library_collections() -> Vec<lib::Collection> {
    lib::collections_from_ledger(&ing::load_ledger())
}

#[tauri::command]
pub fn library_describe(path: String) -> Result<lib::Collection, String> {
    lib::describe_folder(&path).map_err(err)
}

/// Apply the stored names, merges, splits and manual piles to freshly clustered
/// groupings. Shared by the sync and progress-reporting scan paths.
fn apply_ledger(mut groupings: Vec<lib::Grouping>, path: &str, ledger: &ing::Ledger) -> Vec<lib::Grouping> {
    // Splits first: a split can create the anchor a later merge refers to.
    for (key, filename) in &ledger.grouping_splits {
        if key.starts_with(&path.to_ascii_lowercase()) {
            groupings = lib::split_grouping(groupings, key, filename, path);
        }
    }
    for set in &ledger.grouping_merges {
        let present: Vec<String> = groupings
            .iter()
            .filter(|g| set.contains(&g.key))
            .map(|g| g.key.clone())
            .collect();
        if present.len() > 1 {
            groupings = lib::merge_groupings(groupings, &present, path);
        }
    }
    // Manual piles last: they are authoritative sets that override clustering.
    let key = path.to_ascii_lowercase();
    for pile in ledger.grouping_piles.iter().filter(|p| p.collection == key) {
        groupings = lib::extract_pile(groupings, &pile.files, pile.name.clone(), path);
    }
    lib::decorate(&mut groupings, &ledger.grouping_names);
    groupings
}

/// Read one collection and cluster it into groupings, applying any stored
/// names, merges and splits.
#[tauri::command]
pub fn library_scan(
    path: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let ledger = ing::load_ledger();
    let groupings = lib::scan_collection(&path, params.unwrap_or_default()).map_err(err)?;
    Ok(apply_ledger(groupings, &path, &ledger))
}

/// Like `library_scan`, but runs off the UI thread — on the dedicated index
/// pool, so the foreground stays snappy — and streams its work back live:
///
/// - `library://scan-progress` `(scan_id, done, total)` at ~12 fps for the bar;
/// - `library://scan-partial` `{scan_id, groupings}` every ~1.2 s with the
///   clusters formed *so far*, so the user can start culling the first stacks
///   while the rest of a 1300-frame import is still being fingerprinted;
/// - a registered task in the tasks registry, visible in the tasks button.
///
/// `scan_id` is the frontend's generation token, echoed back in every event so
/// a departed collection's late events can be recognised and ignored — while
/// the scan itself still runs to completion and banks the fingerprint cache.
#[tauri::command]
pub async fn library_scan_progress(
    app: tauri::AppHandle,
    path: String,
    params: Option<lib::GroupingParams>,
    scan_id: Option<u64>,
) -> Result<Vec<lib::Grouping>, String> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    use std::sync::Arc;
    use tauri::Emitter;

    let total = count_media(&path);
    let sid = scan_id.unwrap_or(0);
    let name = crate::applog::base(&path).to_string();
    let t0 = std::time::Instant::now();
    crate::applog::proc(&format!("grouping scan START: {name} ({total} frames)"));
    let task = crate::tasks::start("grouping", &format!("Grouping {name}"), total);

    let counter = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let buf = Arc::new(lib::ScanBuffer::default());
    let params = params.unwrap_or_default();

    // The ticker: paced progress events, plus periodic partial clustering so
    // stacks appear on screen while the scan is still running. Clustering a
    // snapshot is pure distance math — cheap enough to redo every tick.
    {
        let (c, d, app) = (counter.clone(), done.clone(), app.clone());
        let (buf, tick_path, tick_params) = (buf.clone(), path.clone(), params.clone());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let mut last_partial = std::time::Instant::now();
            let mut last_frames = 0usize;
            let _ = app.emit("library://scan-progress", (sid, 0usize, total));
            while !d.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(80));
                let n = c.load(Relaxed);
                let _ = app.emit("library://scan-progress", (sid, n, total));
                crate::tasks::progress(task, n);

                // Partial delivery, adaptively: a scan that will finish in a
                // couple of seconds shouldn't flash intermediate states — but a
                // slow one (fresh import, cold thumbnails) should start showing
                // stacks almost immediately. Estimate the remainder from the
                // pace so far; stream only when it's worth it. First partial can
                // land as early as ~400ms, then ~1.2s apart.
                let due_ms = if last_frames == 0 { 400 } else { 1200 };
                if last_partial.elapsed().as_millis() >= due_ms {
                    let frames_now = buf.len();
                    let elapsed = started.elapsed().as_millis() as f64;
                    let est_remaining_ms = if n > 0 {
                        elapsed / n as f64 * (total.saturating_sub(n)) as f64
                    } else {
                        f64::INFINITY
                    };
                    if frames_now > last_frames && frames_now >= 4 && est_remaining_ms > 2500.0 {
                        last_frames = frames_now;
                        last_partial = std::time::Instant::now();
                        let partial = buf.cluster(&tick_path, &tick_params);
                        if !partial.is_empty() {
                            let ledger = ing::load_ledger();
                            let decorated = apply_ledger(partial, &tick_path, &ledger);
                            let _ = app.emit(
                                "library://scan-partial",
                                serde_json::json!({ "scanId": sid, "groupings": decorated, "done": frames_now, "total": total }),
                            );
                        }
                    }
                }
            }
            let _ = app.emit("library://scan-progress", (sid, total, total));
        });
    }

    let scan_path = path.clone();
    let counter2 = counter.clone();
    let buf2 = buf.clone();
    let scan_params = params.clone();
    let scanned = tauri::async_runtime::spawn_blocking(move || {
        lib::scan_collection_into(&scan_path, scan_params, &counter2, &buf2)
    })
    .await;
    done.store(true, Relaxed);
    let fingerprint_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let groupings = match scanned.map_err(err).and_then(|r| r.map_err(err)) {
        Ok(g) => g,
        Err(e) => {
            crate::tasks::fail(task, &e);
            return Err(e);
        }
    };
    let ledger = ing::load_ledger();
    let decorated = apply_ledger(groupings, &path, &ledger);

    // Per-frame cost distinguishes a cold first pass (real raw decodes, tens of
    // ms/frame) from a warm re-open off the fingerprint cache (sub-ms). The perf
    // WARN fires when the average frame is expensive, which is our signal that
    // this run actually decoded rather than hitting cache.
    let per_frame = if total > 0 { fingerprint_ms / total as f64 } else { 0.0 };
    crate::applog::proc(&format!(
        "grouping scan DONE: {name} — {total} frames → {} groupings in {:.0} ms ({:.1} ms/frame)",
        decorated.len(),
        fingerprint_ms,
        per_frame
    ));
    crate::applog::perf(
        &format!("grouping fingerprint {name} ({total} frames)"),
        per_frame,
        40.0,
    );
    crate::tasks::finish(
        task,
        &format!("{} groupings from {total} frames in {:.1} s", decorated.len(), fingerprint_ms / 1000.0),
    );
    Ok(decorated)
}

/// Cheap count of media files directly under a folder, for the progress total.
fn count_media(dir: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .filter(|e| lib::is_media_path(&e.path()))
                .count()
        })
        .unwrap_or(0)
}

#[tauri::command]
pub fn library_name_grouping(key: String, name: String) -> Result<(), String> {
    let mut l = ing::load_ledger();
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        l.grouping_names.remove(&key);
    } else {
        l.grouping_names.insert(key.clone(), trimmed.clone());
    }
    // If this grouping is a manual pile, write the name through to the pile
    // record too — the home screen reads pile.name directly. The key is
    // "dir|anchor", and the anchor file belongs to exactly one pile.
    if let Some((dir, anchor)) = key.rsplit_once('|') {
        for p in l.grouping_piles.iter_mut() {
            if p.collection == dir && p.files.iter().any(|f| f == anchor) {
                p.name = if trimmed.is_empty() { None } else { Some(trimmed.clone()) };
            }
        }
    }
    ing::save_ledger(&l).map_err(err)
}

#[tauri::command]
pub fn library_merge_groupings(
    path: String,
    keys: Vec<String>,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let mut l = ing::load_ledger();
    let mut combined = keys.clone();
    l.grouping_merges.retain(|set| {
        if set.iter().any(|k| keys.contains(k)) {
            combined.extend(set.iter().cloned());
            false
        } else {
            true
        }
    });
    combined.sort();
    combined.dedup();
    l.grouping_merges.push(combined);
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

#[tauri::command]
pub fn library_split_grouping(
    path: String,
    key: String,
    filename: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let mut l = ing::load_ledger();
    // A split inside a merged set means the user no longer wants that merge.
    l.grouping_merges.retain(|set| !set.contains(&key));
    if !l
        .grouping_splits
        .iter()
        .any(|(k, f)| k == &key && f == &filename)
    {
        l.grouping_splits.push((key.clone(), filename.clone()));
    }
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

// ---------------------------------------------------------------- pick/reject flags

/// All pick/reject flags for photos under a collection folder, keyed by
/// lowercased absolute path. `1` = pick, `-1` = reject.
#[tauri::command]
pub fn library_flags(dir: String) -> std::collections::BTreeMap<String, i8> {
    let prefix = dir.to_ascii_lowercase();
    ing::load_ledger()
        .flags
        .into_iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .collect()
}

/// Set (or, with `flag == 0`, clear) the pick/reject flag on one or more photos.
/// Returns the flags that now apply to the given paths so the UI can repaint
/// without a full rescan.
#[tauri::command]
pub fn library_set_flag(paths: Vec<String>, flag: i8) -> Result<std::collections::BTreeMap<String, i8>, String> {
    let mut l = ing::load_ledger();
    let mut out = std::collections::BTreeMap::new();
    for p in &paths {
        let key = p.to_ascii_lowercase();
        if flag == 0 {
            l.flags.remove(&key);
        } else {
            l.flags.insert(key.clone(), flag.clamp(-1, 1));
            out.insert(key, flag.clamp(-1, 1));
        }
    }
    ing::save_ledger(&l).map_err(err)?;
    Ok(out)
}

// ---------------------------------------------------------------- home screen

#[derive(serde::Serialize)]
pub struct PileCard {
    pub collection: String,
    pub collection_name: String,
    pub name: Option<String>,
    pub count: usize,
    /// A few frame paths to draw the little stack, earliest first.
    pub sample: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct PhotoCard {
    pub path: String,
    pub filename: String,
}

/// A collection as the home screen wants it: identity, a few sample frames for
/// the slideshow cover, and one nominee frame per stack for the strip.
#[derive(serde::Serialize)]
pub struct CollCard {
    pub path: String,
    pub name: String,
    pub count: usize,
    pub start: String,
    pub end: String,
    pub sample: Vec<String>,
    /// Up to a few representative frames, one per stack (scene), for the tile's
    /// stack strip. Chosen cheaply by time-gap scenes for now.
    pub stacks: Vec<String>,
}

fn is_media_path(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                let e = e.to_ascii_lowercase();
                ing::RAW_EXTS.contains(&e.as_str()) || ing::IMG_EXTS.contains(&e.as_str())
            })
            .unwrap_or(false)
}

/// One nominee frame per stack (scene), up to `k`, spread across the shoot.
/// Stacks are found by capture-time gaps only — cheap, no image decoding — and
/// each nominee is the scene's middle frame. Lightweight stand-in until the real
/// visual grouping + "best frame" (sharpness) picks it.
fn scene_samples(dir: &str, k: usize, gap_secs: i64) -> Vec<String> {
    let mut files: Vec<(i64, PathBuf)> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| is_media_path(p))
            .filter_map(|p| {
                let m = std::fs::metadata(&p).ok()?;
                let epoch = chrono::DateTime::<chrono::Local>::from(m.modified().ok()?).timestamp();
                Some((epoch, p))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort_by_key(|(e, _)| *e);
    if files.is_empty() {
        return Vec::new();
    }
    let all: Vec<PathBuf> = files.iter().map(|(_, p)| p.clone()).collect();

    let mut scenes: Vec<Vec<PathBuf>> = Vec::new();
    let mut prev: Option<i64> = None;
    for (e, p) in &files {
        if prev.map_or(true, |pe| e - pe > gap_secs) {
            scenes.push(Vec::new());
        }
        scenes.last_mut().unwrap().push(p.clone());
        prev = Some(*e);
    }

    let n = scenes.len();
    // Enough distinct scenes: one nominee from the middle of k scenes spread out.
    if n >= 3 {
        let pick: Vec<usize> = if n <= k {
            (0..n).collect()
        } else {
            (0..k).map(|i| i * (n - 1) / (k - 1)).collect()
        };
        return pick
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter_map(|i| {
                let scene = &scenes[i];
                scene.get(scene.len() / 2).map(|p| p.to_string_lossy().into_owned())
            })
            .collect();
    }

    // Too few time-scenes — often a shoot whose file timestamps were flattened by
    // a past copy, so the whole folder looks like one moment. Fall back to frames
    // spread evenly across the collection by position, so the preview strip still
    // appears rather than the card looking empty. (Real per-stack nominees are the
    // grouping-aware upgrade, once grouping is cheap enough to run here.)
    let m = all.len();
    let count = k.min(m);
    let idxs: Vec<usize> = if count <= 1 {
        vec![m / 2]
    } else {
        (0..count).map(|i| i * (m - 1) / (count - 1)).collect()
    };
    idxs.into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|i| all.get(i).map(|p| p.to_string_lossy().into_owned()))
        .collect()
}

#[derive(serde::Serialize)]
pub struct HomeData {
    pub recent_collections: Vec<CollCard>,
    pub random_piles: Vec<PileCard>,
    pub recent_photos: Vec<PhotoCard>,
    pub has_any: bool,
}

/// Up to `k` media paths spread evenly across a folder, by sorted filename.
fn sample_frames(dir: &str, k: usize) -> Vec<String> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| {
                            let e = e.to_ascii_lowercase();
                            ing::RAW_EXTS.contains(&e.as_str())
                                || ing::IMG_EXTS.contains(&e.as_str())
                        })
                        .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    if files.is_empty() {
        return Vec::new();
    }
    let n = files.len();
    (0..k.min(n))
        .map(|i| i * (n - 1) / k.max(1))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|i| files[i].to_string_lossy().into_owned())
        .collect()
}

/// Everything the home screen shows: recent collections, a few random manual
/// piles, and recently-viewed photos. Read-only; missing files/folders are
/// skipped so the home screen never shows dead tiles.
#[tauri::command]
pub fn home_data() -> HomeData {
    let l = ing::load_ledger();

    let known: std::collections::HashMap<String, String> = l
        .imports
        .values()
        .map(|r| (r.destination.to_ascii_lowercase(), r.destination.clone()))
        .chain(l.collections.iter().map(|c| (c.path.to_ascii_lowercase(), c.path.clone())))
        .collect();
    let name_of = |path: &str| -> String {
        l.collections
            .iter()
            .find(|c| c.path.eq_ignore_ascii_case(path))
            .map(|c| c.name.clone())
            .or_else(|| {
                PathBuf::from(path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| path.to_string())
    };

    let recent_collections: Vec<CollCard> = l
        .recent_collections
        .iter()
        .filter(|p| PathBuf::from(p).is_dir())
        .take(10)
        .map(|p| {
            let c = lib::describe_collection(p, &name_of(p));
            CollCard {
                path: c.path,
                name: c.name,
                count: c.count,
                start: c.start,
                end: c.end,
                sample: sample_frames(p, 6),
                stacks: scene_samples(p, 4, 120),
            }
        })
        .collect();

    // Manual piles whose collection folder still exists, newest-created first.
    // Stable order (no shuffle) so the home layout doesn't reshuffle every visit
    // and a freshly made pile lands at the front rather than at a random slot.
    let mut piles: Vec<&ing::GroupingPile> = l
        .grouping_piles
        .iter()
        .filter(|p| known.contains_key(&p.collection) && !p.files.is_empty())
        .collect();
    piles.reverse();
    let random_piles: Vec<PileCard> = piles
        .into_iter()
        .take(10)
        .filter_map(|p| {
            let dir = known.get(&p.collection)?;
            let base = PathBuf::from(dir);
            // Sample a few evenly across the pile for the stack.
            let n = p.files.len();
            let sample: Vec<String> = (0..4.min(n))
                .map(|i| i * (n.saturating_sub(1)) / 3.max(1))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|i| base.join(&p.files[i]).to_string_lossy().into_owned())
                .filter(|pp| PathBuf::from(pp).is_file())
                .collect();
            // The pile's own name, or the grouping name the user gave it in the
            // library view (keyed by "dir|anchor"; the anchor is one of the
            // pile's files) — older renames only wrote the latter.
            let name = p.name.clone().or_else(|| {
                p.files
                    .iter()
                    .find_map(|f| l.grouping_names.get(&lib::grouping_key(dir, f)).cloned())
            });
            Some(PileCard {
                collection: dir.clone(),
                collection_name: name_of(dir),
                name,
                count: n,
                sample,
            })
        })
        .collect();

    let recent_photos: Vec<PhotoCard> = l
        .recent_photos
        .iter()
        .filter(|p| PathBuf::from(p).is_file())
        .take(48)
        .map(|p| PhotoCard {
            filename: PathBuf::from(p)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: p.clone(),
        })
        .collect();

    let has_any = !known.is_empty();
    HomeData { recent_collections, random_piles, recent_photos, has_any }
}

#[tauri::command]
pub fn record_recent_collection(path: String) {
    let mut l = ing::load_ledger();
    ing::push_recent(&mut l.recent_collections, &path, 20);
    let _ = ing::save_ledger(&l);
}

#[tauri::command]
pub fn record_recent_photo(path: String) {
    let mut l = ing::load_ledger();
    ing::push_recent(&mut l.recent_photos, &path, 60);
    let _ = ing::save_ledger(&l);
}

/// Per-frame sharpness quality for a collection: filename -> 1 (sharp) .. 5
/// (probably useless). Decodes each frame's preview (cached), so the first call
/// on a large collection is slow; the UI calls it in the background.
#[tauri::command]
pub async fn library_quality(path: String) -> Result<std::collections::BTreeMap<String, lib::FrameQuality>, String> {
    let label = crate::applog::base(&path).to_string();
    crate::applog::proc(&format!("sharpness pass START: {label}"));
    let t0 = std::time::Instant::now();
    let scored = tauri::async_runtime::spawn_blocking(move || lib::collection_quality(&path))
        .await
        .map_err(err)?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let per_frame = if !scored.is_empty() { ms / scored.len() as f64 } else { 0.0 };
    crate::applog::proc(&format!(
        "sharpness pass DONE: {label} — {} frames in {:.0} ms ({:.1} ms/frame)",
        scored.len(),
        ms,
        per_frame
    ));
    crate::applog::perf(&format!("sharpness {label}"), per_frame, 40.0);
    Ok(scored)
}

/// Carve a set of frames into a new pile within the same collection.
#[tauri::command]
pub fn library_new_pile(
    path: String,
    files: Vec<String>,
    name: Option<String>,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    if files.is_empty() {
        return Err("No photos selected.".into());
    }
    let key = path.to_ascii_lowercase();
    let mut l = ing::load_ledger();
    // A file lives in one pile: drop these files from any existing pile first.
    for p in l.grouping_piles.iter_mut() {
        if p.collection == key {
            p.files.retain(|f| !files.contains(f));
        }
    }
    l.grouping_piles.retain(|p| !p.files.is_empty());
    l.grouping_piles.push(ing::GroupingPile {
        collection: key,
        files,
        name: name.filter(|n| !n.trim().is_empty()),
    });
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

/// Dissolve a manual pile back into automatic clustering. `files` identifies it
/// (any of its frames); the pile containing them for this collection is removed.
#[tauri::command]
pub fn library_dissolve_pile(
    path: String,
    files: Vec<String>,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let key = path.to_ascii_lowercase();
    let mut l = ing::load_ledger();
    l.grouping_piles
        .retain(|p| !(p.collection == key && p.files.iter().any(|f| files.contains(f))));
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

/// Register an existing folder as a library collection.
#[tauri::command]
pub fn library_add_collection(path: String) -> Result<lib::Collection, String> {
    let p = PathBuf::from(&path);
    if !p.is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or("Folder has no name")?;
    let mut l = ing::load_ledger();
    let low = path.to_ascii_lowercase();
    let known = l.imports.values().any(|r| r.destination.to_ascii_lowercase() == low)
        || l.collections.iter().any(|c| c.path.to_ascii_lowercase() == low);
    if !known {
        l.collections.push(ing::RegisteredCollection { path: path.clone(), name: name.clone() });
        ing::save_ledger(&l).map_err(err)?;
    }
    Ok(lib::describe_collection(&path, &name))
}

/// Move a set of frames out of `source_path` into a brand-new collection folder
/// under the library root, and register it.
///
/// Safety is the whole point of this function, because it relocates a user's
/// irreplaceable originals. The order guarantees the worst case is a harmless
/// duplicate, never a loss:
///   1. validate names (must be bare filenames living in the source folder),
///   2. copy every file to the destination and verify each by content hash,
///      aborting (and cleaning up the partial destination) on any failure —
///      the source is untouched at this stage,
///   3. register the new collection and update piles, then SAVE the ledger,
///   4. only now remove the source originals; a failure here leaves a
///      duplicate, which is reported, not a lost photo.
#[tauri::command]
pub fn library_new_collection(
    source_path: String,
    files: Vec<String>,
    name: String,
) -> Result<lib::Collection, String> {
    if files.is_empty() {
        return Err("No photos selected.".into());
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the new collection a name.".into());
    }
    let ledger = ing::load_ledger();
    if ledger.settings.library_root.trim().is_empty() {
        return Err("Set a library folder first (Import → the cog).".into());
    }

    let src = PathBuf::from(&source_path);
    if !src.is_dir() {
        return Err(format!("Source collection is missing: {source_path}"));
    }

    // (1) Every entry must be a plain filename that exists in the source folder.
    // A path-bearing entry ("../other/x", "C:\\...") could read or write outside
    // the intended folders, so reject it outright.
    for f in &files {
        let is_bare = Path::new(f).file_name().map(|n| n == f.as_str()).unwrap_or(false);
        if f.is_empty() || !is_bare || f.contains('/') || f.contains('\\') || f.contains("..") {
            return Err(format!("Refusing suspicious filename: {f:?}"));
        }
        if !src.join(f).is_file() {
            return Err(format!("Not in this collection: {f}"));
        }
    }

    // Destination folder from the import template, dated by the earliest frame.
    let start = files
        .iter()
        .filter_map(|f| std::fs::metadata(src.join(f)).ok())
        .filter_map(|m| m.modified().ok())
        .map(chrono::DateTime::<chrono::Local>::from)
        .min()
        .map(|t| t.naive_local().format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let dest = ing::destination_for(&ledger.settings, name, &start);

    // Guard against the destination being (or sitting inside) the source, and
    // against writing into a folder that already holds files.
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if canon(&dest) == canon(&src) {
        return Err("The new collection would be the same folder as the source.".into());
    }
    if dest.is_dir()
        && std::fs::read_dir(&dest)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(format!("A non-empty folder already exists at {}", dest.display()));
    }
    std::fs::create_dir_all(&dest).map_err(err)?;

    // (2) Copy + verify all, before deleting anything. Refuse same-name clobber.
    let mut copied: Vec<String> = Vec::new();
    for f in &files {
        let to = dest.join(f);
        if to.exists() {
            cleanup(&dest, &copied);
            return Err(format!("A file named {f} already exists at the destination."));
        }
        if let Err(e) = ing::copy_verified(&src.join(f), &to) {
            cleanup(&dest, &copied);
            return Err(format!("Copy of {f} could not be verified ({e}); nothing was moved."));
        }
        copied.push(f.clone());
    }

    // (3) Register the collection and detach the moved files from source piles,
    // then persist — at this point files exist in BOTH places, which is safe.
    let dest_str = dest.to_string_lossy().into_owned();
    let mut l = ing::load_ledger();
    let src_key = source_path.to_ascii_lowercase();
    for p in l.grouping_piles.iter_mut() {
        if p.collection == src_key {
            p.files.retain(|x| !files.contains(x));
        }
    }
    l.grouping_piles.retain(|p| !p.files.is_empty());
    l.collections.push(ing::RegisteredCollection {
        path: dest_str.clone(),
        name: name.to_string(),
    });
    ing::save_ledger(&l).map_err(err)?;

    // (4) Remove the now-verified source originals. A failure here is a
    // duplicate, not a loss, so report it rather than aborting.
    let mut orphaned = Vec::new();
    for f in &files {
        if std::fs::remove_file(src.join(f)).is_err() {
            orphaned.push(f.clone());
        }
    }

    let mut c = lib::describe_collection(&dest_str, name);
    if !orphaned.is_empty() {
        c.name = format!(
            "{name} (copied; {} original(s) could not be removed from the source)",
            orphaned.len()
        );
    }
    Ok(c)
}

/// Remove partial destination files after an aborted new-collection copy.
fn cleanup(dest: &Path, files: &[String]) {
    for f in files {
        let _ = std::fs::remove_file(dest.join(f));
    }
}

/// Undo manual merges, splits and piles for one collection, returning to what
/// similarity detection produced on its own.
#[tauri::command]
pub fn library_reset_groupings(
    path: String,
    params: Option<lib::GroupingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let prefix = path.to_ascii_lowercase();
    let mut l = ing::load_ledger();
    l.grouping_merges
        .retain(|set| !set.iter().any(|k| k.starts_with(&prefix)));
    l.grouping_splits.retain(|(k, _)| !k.starts_with(&prefix));
    l.grouping_piles.retain(|p| p.collection != prefix);
    ing::save_ledger(&l).map_err(err)?;
    library_scan(path, params)
}

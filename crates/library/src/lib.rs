//! Storylight library — reading an imported collection and grouping its frames
//! by visual similarity.
//!
//! Hierarchy: **catalog → collection → grouping → image**. A *collection* is one
//! imported event on disk; a *grouping* is a run of visually similar frames
//! inside it (a burst, a pose, a setup), which the UI draws as a stack of prints
//! and the user may optionally name.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Frame {
    pub path: String,
    pub filename: String,
    pub captured: String,
    pub epoch: i64,
    pub size: u64,
    /// 64-bit difference hash of the thumbnail, as a hex string for the UI.
    pub phash: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Grouping {
    /// Stable id: collection path + the first frame's filename. Survives a
    /// changed similarity threshold as long as the run still starts there, so a
    /// name the user typed is not casually lost.
    pub key: String,
    pub anchor_file: String,
    pub start: String,
    pub end: String,
    pub count: usize,
    pub name: Option<String>,
    /// Deterministic seed for the stack's scatter angles, so a grouping looks
    /// the same every time it is drawn instead of reshuffling on each render.
    pub seed: u32,
    pub frames: Vec<Frame>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Collection {
    pub path: String,
    pub name: String,
    pub count: usize,
    pub total_bytes: u64,
    pub start: String,
    pub end: String,
    /// False when the folder named in the import ledger is no longer there.
    pub present: bool,
    /// A frame to show as the cover tile.
    pub cover: Option<String>,
}

/// How aggressively to merge neighbouring frames into one grouping.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct GroupingParams {
    /// Frames further apart in time than this always start a new grouping.
    pub gap_secs: i64,
    /// Maximum Hamming distance (0..64) between difference hashes for two
    /// neighbouring frames to count as the same subject. Higher = looser.
    pub max_distance: u32,
}

impl Default for GroupingParams {
    fn default() -> Self {
        Self { gap_secs: 120, max_distance: 12 }
    }
}

fn is_media(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            storylight_ingest::RAW_EXTS.contains(&e.as_str())
                || storylight_ingest::IMG_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// Summarise a folder as a collection without hashing anything.
pub fn describe_collection(dir: &str, name: &str) -> Collection {
    let p = PathBuf::from(dir);
    let mut count = 0usize;
    let mut bytes = 0u64;
    let mut first: Option<i64> = None;
    let mut last: Option<i64> = None;
    let mut cover: Option<(i64, String)> = None;
    if p.is_dir() {
        for e in walkdir::WalkDir::new(&p)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !e.file_type().is_file() || !is_media(e.path()) {
                continue;
            }
            count += 1;
            if let Ok(md) = e.metadata() {
                bytes += md.len();
                if let Ok(m) = md.modified() {
                    let t: DateTime<Local> = m.into();
                    let s = t.timestamp();
                    first = Some(first.map_or(s, |f: i64| f.min(s)));
                    last = Some(last.map_or(s, |l: i64| l.max(s)));
                    // Cover = the frame a third of the way in: past the throwaway
                    // first shots, before the shoot winds down.
                    if cover.as_ref().map_or(true, |(t, _)| s < *t) {
                        cover = Some((s, e.path().to_string_lossy().into_owned()));
                    }
                }
            }
        }
    }
    let fmt = |e: Option<i64>| {
        e.and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|t| {
                t.with_timezone(&Local)
                    .naive_local()
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default()
    };
    Collection {
        present: p.is_dir(),
        path: dir.to_string(),
        name: name.to_string(),
        count,
        total_bytes: bytes,
        start: fmt(first),
        end: fmt(last),
        cover: cover.map(|(_, p)| p),
    }
}

/// 64-bit difference hash: resize to 9x8 grey, compare each pixel to its right
/// neighbour. Cheap, and good at exactly the job here — telling "another frame
/// of the same pose" from "she moved / the light changed".
fn dhash(thumb_jpeg: &[u8]) -> Option<u64> {
    let img = image::load_from_memory(thumb_jpeg).ok()?;
    let small = img.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let mut bits = 0u64;
    let mut i = 0;
    for y in 0..8u32 {
        for x in 0..8u32 {
            let l = small.get_pixel(x, y).0[0];
            let r = small.get_pixel(x + 1, y).0[0];
            if l > r {
                bits |= 1 << i;
            }
            i += 1;
        }
    }
    Some(bits)
}

/// Read a collection folder and cluster its frames into groupings.
pub fn scan_collection(dir: &str, params: GroupingParams) -> Result<Vec<Grouping>> {
    let root = PathBuf::from(dir);
    if !root.is_dir() {
        anyhow::bail!("collection folder is missing: {dir}");
    }

    let paths: Vec<PathBuf> = walkdir::WalkDir::new(&root)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(|e| e.into_path())
        .collect();

    // Thumbnails come from the shared on-disk cache, so a second visit to a
    // collection costs a few JPEG reads rather than hundreds of raw decodes.
    let mut items: Vec<(Frame, u64)> = paths
        .par_iter()
        .filter_map(|p| {
            let md = fs::metadata(p).ok()?;
            let mtime: DateTime<Local> = md.modified().ok()?.into();
            let path = p.to_string_lossy().into_owned();
            let hash = storylight_ingest::thumbnail_cached(&path, 320)
                .ok()
                .and_then(|b| dhash(&b))
                .unwrap_or(0);
            Some((
                Frame {
                    filename: p.file_name()?.to_string_lossy().into_owned(),
                    captured: mtime.naive_local().format("%Y-%m-%d %H:%M:%S").to_string(),
                    epoch: mtime.timestamp(),
                    size: md.len(),
                    phash: format!("{hash:016x}"),
                    path,
                },
                hash,
            ))
        })
        .collect();

    items.sort_by(|a, b| a.0.epoch.cmp(&b.0.epoch).then(a.0.filename.cmp(&b.0.filename)));

    let mut groups: Vec<Vec<(Frame, u64)>> = Vec::new();
    for item in items {
        let start_new = match groups.last().and_then(|g| g.last()) {
            None => true,
            Some((prev, phash)) => {
                let apart = item.0.epoch - prev.epoch;
                // Time is the hard boundary; similarity decides within it.
                apart > params.gap_secs
                    || (*phash ^ item.1).count_ones() > params.max_distance
            }
        };
        if start_new {
            groups.push(Vec::new());
        }
        groups.last_mut().unwrap().push(item);
    }

    Ok(groups
        .into_iter()
        .map(|g| build_grouping(dir, g))
        .collect())
}

fn build_grouping(dir: &str, items: Vec<(Frame, u64)>) -> Grouping {
    let frames: Vec<Frame> = items.into_iter().map(|(f, _)| f).collect();
    let first = frames.first().expect("non-empty grouping");
    let last = frames.last().unwrap();
    let key = grouping_key(dir, &first.filename);
    // Seed the scatter from the key so the pile looks identical every render.
    let seed = u32::from_le_bytes(blake3::hash(key.as_bytes()).as_bytes()[..4].try_into().unwrap());
    Grouping {
        anchor_file: first.filename.clone(),
        start: first.captured.clone(),
        end: last.captured.clone(),
        count: frames.len(),
        name: None,
        seed,
        key,
        frames,
    }
}

pub fn grouping_key(dir: &str, anchor_file: &str) -> String {
    format!("{}|{}", dir.to_ascii_lowercase(), anchor_file)
}

/// Merge groupings (by key) into the earliest of them, which keeps its anchor
/// so a name already given to it survives.
pub fn merge_groupings(groupings: Vec<Grouping>, keys: &[String], dir: &str) -> Vec<Grouping> {
    let (mut chosen, rest): (Vec<Grouping>, Vec<Grouping>) =
        groupings.into_iter().partition(|g| keys.contains(&g.key));
    if chosen.len() < 2 {
        let mut all = chosen;
        all.extend(rest);
        all.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
        return all;
    }
    chosen.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    let name = chosen.iter().find_map(|g| g.name.clone());
    let mut frames: Vec<Frame> = chosen.into_iter().flat_map(|g| g.frames).collect();
    frames.sort_by_key(|f| f.epoch);
    let items: Vec<(Frame, u64)> = frames.into_iter().map(|f| (f, 0)).collect();
    let mut merged = build_grouping(dir, items);
    merged.name = name;
    let mut all = rest;
    all.push(merged);
    all.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    all
}

/// Split a grouping immediately before `filename`, producing two groupings.
pub fn split_grouping(groupings: Vec<Grouping>, key: &str, filename: &str, dir: &str) -> Vec<Grouping> {
    let mut out: Vec<Grouping> = Vec::new();
    for g in groupings {
        if g.key != key {
            out.push(g);
            continue;
        }
        let idx = g.frames.iter().position(|f| f.filename == filename);
        match idx {
            Some(i) if i > 0 && i < g.frames.len() => {
                let (a, b) = g.frames.split_at(i);
                let mut first = build_grouping(dir, a.to_vec().into_iter().map(|f| (f, 0)).collect());
                first.name = g.name.clone();
                out.push(first);
                out.push(build_grouping(dir, b.to_vec().into_iter().map(|f| (f, 0)).collect()));
            }
            _ => out.push(g),
        }
    }
    out.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    out
}

/// Apply stored grouping names.
pub fn decorate(groupings: &mut [Grouping], names: &std::collections::BTreeMap<String, String>) {
    for g in groupings.iter_mut() {
        g.name = names.get(&g.key).cloned();
    }
}

/// Read a whole catalog of collections from the import ledger, plus anything
/// else the user has pinned.
pub fn collections_from_ledger(ledger: &storylight_ingest::Ledger) -> Vec<Collection> {
    let mut out: Vec<Collection> = ledger
        .imports
        .iter()
        .map(|(key, rec)| {
            let name = ledger
                .names
                .get(key)
                .cloned()
                .unwrap_or_else(|| {
                    PathBuf::from(&rec.destination)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| rec.destination.clone())
                });
            describe_collection(&rec.destination, &name)
        })
        .collect();
    out.sort_by(|a, b| b.start.cmp(&a.start));
    out
}

/// Scan any folder as an ad-hoc collection.
pub fn describe_folder(dir: &str) -> Result<Collection> {
    let name = PathBuf::from(dir)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .context("folder has no name")?;
    Ok(describe_collection(dir, &name))
}

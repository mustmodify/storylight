//! HDR 4c, the engine (#626 plan, hdr-merge-plan.md 4c; the measurements are in hdr-merge-spike.md
//! section 11): the mosaic the Eligibility tab edits, and the Draft it shows.
//!
//! One segmentation of the merged picture (SLIC superpixels, "tiles") is shared by every exposure. Each
//! tile keeps, per exposure, how much of it is clipped, crushed and (a wing) where the engine's ghost
//! mask says something moved; whether the exposure is usable there is derived from those shares and the
//! constants below, never stored. Touching tiles of equal eligibility are grouped into regions, and the
//! user's choices (Auto, Include, Exclude, per exposure) are kept per region. Refine splits a region into
//! at most five children along tile boundaries; Recombine puts the siblings back.
//!
//! The Draft is the picture re-made from the exposures at a quarter of the frame under those choices,
//! fast enough to follow an edit (22-28 ms per edit measured on 8192-wide frames).
//!
//! Pure data and maths: nothing here knows about the catalog, the history or the screen.

use std::collections::{BinaryHeap, HashMap};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::hdr;

// ------------------------------------------------------------------ the tunable constants

/// An exposure is usable in a tile when under this share of the tile is clipped...
pub const CLIPPED_MAX: f32 = 0.20;
/// ...under this share is crushed...
pub const CRUSHED_MAX: f32 = 0.20;
/// ...and (a wing) under this share is where the engine's ghost mask says something moved.
pub const MOVED_MAX: f32 = 0.25;
/// A region under this share of the picture is absorbed into the neighbour it shares the longest border with.
pub const MIN_REGION: f64 = 0.005;
/// About this many tiles, and how much the tiles keep to a compact shape against following the picture's edges.
pub const TILES: usize = 1200;
pub const COMPACT: f32 = 1.0;
/// Half-resolution pixels per working pixel.
pub const WORK_FACTOR: usize = 8;
/// Include lifts an exposure to at least this share of the weight where it is usable (D3's floor).
pub const INCLUDE_FLOOR: f32 = 0.15;
/// Refine splits a region into at most this many children.
pub const MAX_CHILDREN: usize = 5;
/// Exposures the mosaic and the Draft handle.
pub const MAX_SOURCES: usize = 8;
/// What the persisted form is called, and its format number.
pub const ALGORITHM: &str = "slic-1";
pub const FORMAT: u32 = 1;

// ------------------------------------------------------------------------------ the pieces

/// What the user can say about an exposure in a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Auto,
    Include,
    Exclude,
}

/// How much of a tile one exposure is clipped, crushed and moved, in whole percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileStat {
    pub clipped: u8,
    pub crushed: u8,
    pub moved: u8,
}

impl TileStat {
    /// Whether the exposure is usable in the tile, by the three constants.
    pub fn usable(&self) -> bool {
        (self.clipped as f32 / 100.0) < CLIPPED_MAX && (self.crushed as f32 / 100.0) < CRUSHED_MAX && (self.moved as f32 / 100.0) < MOVED_MAX
    }
}

/// A set of tiles with the user's choice per exposure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    /// Never reused, never changed: Refine gives its children new ids.
    pub id: u32,
    pub tiles: Vec<u32>,
    /// The region this one was refined from; None for one the mosaic was made with.
    pub parent: Option<u32>,
    /// A refined region stays in the list, inactive, until its children are recombined.
    pub active: bool,
    pub choice: Vec<Choice>,
    /// Contribution (4d): per exposure, how much the computed weight is scaled in this region (1 = as
    /// computed). Empty means all 1. Never a share: it scales the weight the engine computed per pixel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bias: Vec<f32>,
}

impl Region {
    /// The bias of exposure `source` here (1 when none was set).
    pub fn bias_of(&self, source: usize) -> f32 {
        self.bias.get(source).copied().unwrap_or(1.0)
    }
}

/// The range a bias can take, as a factor on the computed weight (three stops each way). Never zero:
/// taking an exposure out is Exclude's job.
pub const BIAS_MIN: f32 = 0.125;
pub const BIAS_MAX: f32 = 8.0;

/// The persisted mosaic: the label map says which tile every working pixel is in, the rest is small.
#[derive(Clone, Debug, PartialEq)]
pub struct Mosaic {
    pub sources: usize,
    /// The label map's size, and what a pixel of it is (WORK_FACTOR half-resolution pixels).
    pub w: usize,
    pub h: usize,
    pub label: Vec<u16>,
    pub tiles: usize,
    /// Pixels of the label map in each tile.
    pub tile_px: Vec<u32>,
    /// `[tile][exposure]`.
    pub tile_stat: Vec<Vec<TileStat>>,
    /// Per tile: log2 luminance, log2 R/G, log2 B/G, x and y (label-map pixels), for Refine.
    pub tile_feat: Vec<[f32; 5]>,
    pub regions: Vec<Region>,
    pub next_region_id: u32,
}

/// What `set_choice` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceOutcome {
    Applied,
    /// Include on an exposure that is not usable there: nothing changed, and the screen says so.
    Warned(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    NoSuchRegion,
    NoSuchSource,
    NotActive,
    /// Excluding it would leave the region no usable exposure.
    LastUsableSource,
    /// Refine: a region of one tile has nothing to split along (or the tiles will not part).
    NotSplittable,
    /// Recombine: the region was not refined.
    NotRefined,
    /// Recombine: a child was refined further; recombine those first.
    ChildRefined,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::NoSuchRegion => "no such region",
            Refused::NoSuchSource => "no such exposure",
            Refused::NotActive => "the region has been refined: use its parts",
            Refused::LastUsableSource => "the last usable exposure in a region cannot be excluded",
            Refused::NotSplittable => "the region is one tile, there is nothing to refine along",
            Refused::NotRefined => "the region was not refined",
            Refused::ChildRefined => "a part of the region was refined further: recombine that first",
        })
    }
}

// ----------------------------------------------------------------------- segmentation (SLIC)

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Absorb every piece under `min` (by `size`) into the neighbour it shares the longest border with,
/// smallest first. `adj[i]` holds the border length of piece `i` with each neighbour; absorbing
/// folds the borders together, so nothing is rescanned. Returns each piece's surviving piece.
fn absorb(size: &mut [usize], adj: &mut [HashMap<usize, usize>], min: usize) -> Vec<usize> {
    let n = size.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut heap: BinaryHeap<std::cmp::Reverse<(usize, usize)>> = (0..n).filter(|&i| size[i] < min).map(|i| std::cmp::Reverse((size[i], i))).collect();
    while let Some(std::cmp::Reverse((sz, i))) = heap.pop() {
        if parent[i] != i || size[i] != sz || sz >= min {
            continue; // already absorbed, or grew since it was queued
        }
        let Some((&to, _)) = adj[i].iter().max_by_key(|(&o, &len)| (len, std::cmp::Reverse(o))) else { continue };
        let borders = std::mem::take(&mut adj[i]);
        for (o, len) in borders {
            adj[o].remove(&i);
            if o != to {
                *adj[to].entry(o).or_default() += len;
                *adj[o].entry(to).or_default() += len;
            }
        }
        parent[i] = to;
        size[to] += size[i];
        if size[to] < min {
            heap.push(std::cmp::Reverse((size[to], to)));
        }
    }
    (0..n).map(|i| find(&mut parent, i)).collect()
}

/// Border lengths (pixel pairs) between touching labels of a `w` x `h` map.
fn borders(label: &[u32], w: usize, h: usize) -> HashMap<(usize, usize), usize> {
    let mut border: HashMap<(usize, usize), usize> = HashMap::new();
    for y in 0..h {
        for x in 0..w {
            let a = label[y * w + x] as usize;
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx < w && ny < h {
                    let b = label[ny * w + nx] as usize;
                    if a != b {
                        *border.entry((a.min(b), a.max(b))).or_default() += 1;
                    }
                }
            }
        }
    }
    border
}

/// Connected pieces of equal label become tiles of their own; a piece under `min` pixels joins the
/// neighbour it shares the longest border with. Returns the tile of every pixel and the count.
fn connect(label: &[u32], w: usize, h: usize, min: usize) -> (Vec<u32>, usize) {
    let mut piece = vec![u32::MAX; w * h];
    let mut size: Vec<usize> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if piece[start] != u32::MAX {
            continue;
        }
        let id = size.len() as u32;
        piece[start] = id;
        stack.push(start);
        let mut n = 0;
        while let Some(p) = stack.pop() {
            n += 1;
            let (x, y) = (p % w, p / w);
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                if nx < w && ny < h {
                    let q = ny * w + nx;
                    if piece[q] == u32::MAX && label[q] == label[start] {
                        piece[q] = id;
                        stack.push(q);
                    }
                }
            }
        }
        size.push(n);
    }
    let mut adj: Vec<HashMap<usize, usize>> = vec![HashMap::new(); size.len()];
    for ((a, b), len) in borders(&piece, w, h) {
        adj[a].insert(b, len);
        adj[b].insert(a, len);
    }
    let root = absorb(&mut size, &mut adj, min);
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let tile_of: Vec<u32> = piece
        .iter()
        .map(|&p| {
            let r = root[p as usize];
            let n = remap.len() as u32;
            *remap.entry(r).or_insert(n)
        })
        .collect();
    (tile_of, remap.len())
}

/// SLIC superpixels of the picture `lab` (`[log2 luminance, log2 R/G, log2 B/G]` per pixel, `w` x `h`):
/// k-means on (l, a, b, x, y) in a window of twice the grid step around each centre. Returns the tile of
/// every pixel and the number of tiles; every tile is one connected piece.
pub fn segment(lab: &[[f32; 3]], w: usize, h: usize, tiles: usize, compact: f32, iters: usize) -> (Vec<u32>, usize) {
    let s = ((w * h) as f32 / tiles.max(1) as f32).sqrt().max(2.0);
    let (nx, ny) = (((w as f32 / s).round() as usize).max(1), ((h as f32 / s).round() as usize).max(1));
    let mut centres: Vec<[f32; 5]> = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let (cx, cy) = (((i as f32 + 0.5) * w as f32 / nx as f32) as usize, ((j as f32 + 0.5) * h as f32 / ny as f32) as usize);
            let p = lab[cy.min(h - 1) * w + cx.min(w - 1)];
            centres.push([p[0], p[1], p[2], cx as f32, cy as f32]);
        }
    }
    let k = centres.len();
    let mut label = vec![u32::MAX; w * h];
    let (sx, sy) = (w as f32 / nx as f32, h as f32 / ny as f32);
    for _ in 0..iters {
        let mut best = vec![f32::MAX; w * h];
        for (ci, c) in centres.iter().enumerate() {
            let (x0, x1) = (((c[3] - sx).max(0.0)) as usize, ((c[3] + sx) as usize + 1).min(w));
            let (y0, y1) = (((c[4] - sy).max(0.0)) as usize, ((c[4] + sy) as usize + 1).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = lab[y * w + x];
                    let dc = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                    let ds = ((x as f32 - c[3]).powi(2) + (y as f32 - c[4]).powi(2)) / (sx * sy);
                    let d = dc + compact * compact * ds;
                    if d < best[y * w + x] {
                        best[y * w + x] = d;
                        label[y * w + x] = ci as u32;
                    }
                }
            }
        }
        let mut sum = vec![[0f64; 6]; k];
        for y in 0..h {
            for x in 0..w {
                let l = label[y * w + x];
                if l == u32::MAX {
                    continue;
                }
                let p = lab[y * w + x];
                let a = &mut sum[l as usize];
                a[0] += p[0] as f64;
                a[1] += p[1] as f64;
                a[2] += p[2] as f64;
                a[3] += x as f64;
                a[4] += y as f64;
                a[5] += 1.0;
            }
        }
        for (c, a) in centres.iter_mut().zip(&sum) {
            if a[5] > 0.0 {
                *c = [(a[0] / a[5]) as f32, (a[1] / a[5]) as f32, (a[2] / a[5]) as f32, (a[3] / a[5]) as f32, (a[4] / a[5]) as f32];
            }
        }
    }
    for l in label.iter_mut() {
        if *l == u32::MAX {
            *l = 0;
        }
    }
    connect(&label, w, h, (w * h) / (4 * k))
}

/// Per tile the mean of (l, a, b) over its pixels and its centre, for Refine.
pub fn tile_features(lab: &[[f32; 3]], tile_of: &[u32], tiles: usize, w: usize) -> Vec<[f32; 5]> {
    let mut sum = vec![[0f64; 6]; tiles];
    for (p, &t) in tile_of.iter().enumerate() {
        let a = &mut sum[t as usize];
        let q = lab[p];
        a[0] += q[0] as f64;
        a[1] += q[1] as f64;
        a[2] += q[2] as f64;
        a[3] += (p % w) as f64;
        a[4] += (p / w) as f64;
        a[5] += 1.0;
    }
    sum.iter()
        .map(|a| {
            let n = a[5].max(1.0);
            [(a[0] / n) as f32, (a[1] / n) as f32, (a[2] / n) as f32, (a[3] / n) as f32, (a[4] / n) as f32]
        })
        .collect()
}

// ------------------------------------------------------------------------------ eligibility

/// Per working pixel, for one exposure: the share of its raw pixels that are clipped and crushed, and
/// (a wing) the mean of the engine's ghost mask: what decides whether the exposure is usable there.
pub struct SourceMasks {
    pub clipped: Vec<f32>,
    pub crushed: Vec<f32>,
    pub moved: Vec<f32>,
}

/// The shares per tile and exposure, in whole percent (rounded), from the per-pixel masks.
pub fn tile_stats(masks: &[SourceMasks], tile_of: &[u32], tiles: usize) -> Vec<Vec<TileStat>> {
    let mut px = vec![0u32; tiles];
    for &t in tile_of {
        px[t as usize] += 1;
    }
    let mut out = vec![vec![TileStat::default(); masks.len()]; tiles];
    for (s, m) in masks.iter().enumerate() {
        let mut sum = vec![[0f64; 3]; tiles];
        for (p, &t) in tile_of.iter().enumerate() {
            let a = &mut sum[t as usize];
            a[0] += m.clipped[p] as f64;
            a[1] += m.crushed[p] as f64;
            a[2] += m.moved.get(p).copied().unwrap_or(0.0) as f64;
        }
        for t in 0..tiles {
            let n = px[t].max(1) as f64;
            let pct = |v: f64| (100.0 * v / n).round().clamp(0.0, 100.0) as u8;
            out[t][s] = TileStat { clipped: pct(sum[t][0]), crushed: pct(sum[t][1]), moved: pct(sum[t][2]) };
        }
    }
    out
}

// ---------------------------------------------------------------------------------- the mosaic

impl Mosaic {
    /// The mosaic of a segmentation (`tile_of`: the tile of each pixel of a `w` x `h` map, `tiles` of them),
    /// with each tile's `stat` per exposure and `feat` for Refine. Touching tiles of equal eligibility are
    /// one region; a region under `MIN_REGION` of the picture joins the neighbour it shares the longest
    /// border with. Every choice starts at Auto.
    pub fn build(tile_of: &[u32], tiles: usize, w: usize, h: usize, stat: Vec<Vec<TileStat>>, feat: Vec<[f32; 5]>) -> Mosaic {
        let sources = stat.first().map_or(0, Vec::len);
        let signature = |t: usize| stat[t].iter().enumerate().fold(0u32, |bits, (i, s)| bits | ((s.usable() as u32) << i));
        let border = borders(tile_of, w, h);
        let mut parent: Vec<usize> = (0..tiles).collect();
        for &(a, b) in border.keys() {
            if signature(a) == signature(b) {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent[ra] = rb;
                }
            }
        }
        // Regions as pieces: sizes and borders between them, then the same absorption as the tiles'.
        let mut ids: HashMap<usize, usize> = HashMap::new();
        let piece_of_tile: Vec<usize> = (0..tiles)
            .map(|t| {
                let r = find(&mut parent, t);
                let n = ids.len();
                *ids.entry(r).or_insert(n)
            })
            .collect();
        let n = ids.len();
        let mut tile_px = vec![0u32; tiles];
        for &t in tile_of {
            tile_px[t as usize] += 1;
        }
        let mut size = vec![0usize; n];
        for t in 0..tiles {
            size[piece_of_tile[t]] += tile_px[t] as usize;
        }
        let mut adj: Vec<HashMap<usize, usize>> = vec![HashMap::new(); n];
        for (&(a, b), &len) in &border {
            let (pa, pb) = (piece_of_tile[a], piece_of_tile[b]);
            if pa != pb {
                *adj[pa].entry(pb).or_default() += len;
                *adj[pb].entry(pa).or_default() += len;
            }
        }
        let root = absorb(&mut size, &mut adj, (w as f64 * h as f64 * MIN_REGION) as usize);
        let mut remap: HashMap<usize, usize> = HashMap::new();
        let mut regions: Vec<Region> = Vec::new();
        for t in 0..tiles {
            let r = root[piece_of_tile[t]];
            let next = regions.len();
            let idx = *remap.entry(r).or_insert(next);
            if idx == regions.len() {
                regions.push(Region { id: idx as u32, tiles: Vec::new(), parent: None, active: true, choice: vec![Choice::Auto; sources], bias: Vec::new() });
            }
            regions[idx].tiles.push(t as u32);
        }
        let next_region_id = regions.len() as u32;
        Mosaic {
            sources,
            w,
            h,
            label: tile_of.iter().map(|&t| t as u16).collect(),
            tiles,
            tile_px,
            tile_stat: stat,
            tile_feat: feat,
            regions,
            next_region_id,
        }
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.regions.iter().position(|r| r.id == id)
    }

    pub fn region(&self, id: u32) -> Option<&Region> {
        self.index_of(id).map(|i| &self.regions[i])
    }

    /// The regions the user sees: the ones not refined away.
    pub fn active(&self) -> impl Iterator<Item = &Region> {
        self.regions.iter().filter(|r| r.active)
    }

    /// Pixels of the label map the region covers.
    pub fn region_px(&self, region: &Region) -> usize {
        region.tiles.iter().map(|&t| self.tile_px[t as usize] as usize).sum()
    }

    /// The region's shares for an exposure, the mean over its tiles weighted by their pixels: what the
    /// reasons shown to the user are made from ("Bright: 12% clipped").
    pub fn region_stat(&self, region: &Region, source: usize) -> TileStat {
        let total = self.region_px(region).max(1) as f64;
        let mean = |f: &dyn Fn(&TileStat) -> u8| -> u8 {
            (region.tiles.iter().map(|&t| f(&self.tile_stat[t as usize][source]) as f64 * self.tile_px[t as usize] as f64).sum::<f64>() / total).round() as u8
        };
        TileStat { clipped: mean(&|s| s.clipped), crushed: mean(&|s| s.crushed), moved: mean(&|s| s.moved) }
    }

    /// Whether the exposure is usable in the region: in at least half of its pixels' tiles.
    pub fn region_usable(&self, region: &Region, source: usize) -> bool {
        let usable: usize = region.tiles.iter().filter(|&&t| self.tile_stat[t as usize][source].usable()).map(|&t| self.tile_px[t as usize] as usize).sum();
        2 * usable >= self.region_px(region)
    }

    /// Say what the user chose for an exposure in a region. Excluding the last usable exposure is
    /// refused; including one that is not usable there changes nothing and says so.
    pub fn set_choice(&mut self, id: u32, source: usize, choice: Choice) -> Result<ChoiceOutcome, Refused> {
        let i = self.index_of(id).ok_or(Refused::NoSuchRegion)?;
        if source >= self.sources {
            return Err(Refused::NoSuchSource);
        }
        if !self.regions[i].active {
            return Err(Refused::NotActive);
        }
        let region = &self.regions[i];
        match choice {
            Choice::Exclude if self.region_usable(region, source) => {
                let others = (0..self.sources).filter(|&s| s != source && self.region_usable(region, s) && region.choice[s] != Choice::Exclude).count();
                if others == 0 {
                    return Err(Refused::LastUsableSource);
                }
            }
            Choice::Include if !self.region_usable(region, source) => {
                return Ok(ChoiceOutcome::Warned("this exposure is not usable in the region, so including it changes nothing there".into()));
            }
            _ => {}
        }
        self.regions[i].choice[source] = choice;
        Ok(ChoiceOutcome::Applied)
    }

    /// Scale exposure `source`'s computed weight in region `id` by `bias` (kept within `BIAS_MIN..=BIAS_MAX`).
    /// Where the exposure is unusable its weight is nothing and stays so.
    pub fn set_bias(&mut self, id: u32, source: usize, bias: f32) -> Result<(), Refused> {
        let i = self.index_of(id).ok_or(Refused::NoSuchRegion)?;
        if source >= self.sources {
            return Err(Refused::NoSuchSource);
        }
        if !self.regions[i].active {
            return Err(Refused::NotActive);
        }
        let n = self.sources;
        let r = &mut self.regions[i];
        if r.bias.len() != n {
            r.bias = vec![1.0; n];
        }
        r.bias[source] = if bias.is_finite() { bias.clamp(BIAS_MIN, BIAS_MAX) } else { 1.0 };
        if r.bias.iter().all(|&b| b == 1.0) {
            r.bias = Vec::new();
        }
        Ok(())
    }

    /// Put the bias of region `id` (or of every region) back to 1.
    pub fn reset_bias(&mut self, id: Option<u32>) {
        for r in self.regions.iter_mut().filter(|r| id.map_or(true, |i| r.id == i)) {
            r.bias = Vec::new();
        }
    }

    /// Split a region into at most `MAX_CHILDREN` parts along tile boundaries, by the tiles' colour, level
    /// and place; each part is one connected piece and inherits the choices. Returns the children's ids.
    /// The region stays, inactive, until its parts are recombined.
    pub fn refine(&mut self, id: u32) -> Result<Vec<u32>, Refused> {
        let i = self.index_of(id).ok_or(Refused::NoSuchRegion)?;
        if !self.regions[i].active {
            return Err(Refused::NotActive);
        }
        let tiles: Vec<u32> = self.regions[i].tiles.clone();
        if tiles.len() < 2 {
            return Err(Refused::NotSplittable);
        }
        let k = tiles.len().min(MAX_CHILDREN);
        // the tiles' neighbours, from the label map
        let border = borders(&self.label.iter().map(|&t| t as u32).collect::<Vec<_>>(), self.w, self.h);
        let local: HashMap<u32, usize> = tiles.iter().enumerate().map(|(i, &t)| (t, i)).collect();
        let mut adj: Vec<HashMap<usize, usize>> = vec![HashMap::new(); tiles.len()];
        for (&(a, b), &len) in &border {
            if let (Some(&la), Some(&lb)) = (local.get(&(a as u32)), local.get(&(b as u32))) {
                adj[la].insert(lb, len);
                adj[lb].insert(la, len);
            }
        }
        // k-means on (l, a, b, place), the place in tile pitches so it weighs as a tile's distance does
        let pitch = ((self.w * self.h) as f32 / self.tiles.max(1) as f32).sqrt().max(1.0);
        let feat: Vec<[f32; 5]> = tiles
            .iter()
            .map(|&t| {
                let f = self.tile_feat[t as usize];
                [f[0], f[1], f[2], f[3] / pitch, f[4] / pitch]
            })
            .collect();
        let dist = |a: &[f32; 5], b: &[f32; 5]| (0..5).map(|d| (a[d] - b[d]).powi(2)).sum::<f32>();
        // farthest-point seeding from the first tile: deterministic
        let mut centres: Vec<[f32; 5]> = vec![feat[0]];
        while centres.len() < k {
            let far = (0..feat.len())
                .max_by(|&x, &y| {
                    let dx = centres.iter().map(|c| dist(&feat[x], c)).fold(f32::MAX, f32::min);
                    let dy = centres.iter().map(|c| dist(&feat[y], c)).fold(f32::MAX, f32::min);
                    dx.total_cmp(&dy).then(y.cmp(&x))
                })
                .unwrap_or(0);
            centres.push(feat[far]);
        }
        let mut cluster = vec![0usize; feat.len()];
        for _ in 0..12 {
            for (t, f) in feat.iter().enumerate() {
                cluster[t] = (0..k).min_by(|&a, &b| dist(f, &centres[a]).total_cmp(&dist(f, &centres[b])).then(a.cmp(&b))).unwrap_or(0);
            }
            for c in 0..k {
                let members: Vec<&[f32; 5]> = feat.iter().zip(&cluster).filter(|(_, &m)| m == c).map(|(f, _)| f).collect();
                if !members.is_empty() {
                    for d in 0..5 {
                        centres[c][d] = members.iter().map(|f| f[d]).sum::<f32>() / members.len() as f32;
                    }
                }
            }
        }
        // each part one connected piece: a piece cut off from its cluster joins the neighbouring piece it
        // shares the longest border with
        loop {
            let mut comp = vec![usize::MAX; tiles.len()];
            let mut count = 0;
            for s in 0..tiles.len() {
                if comp[s] != usize::MAX {
                    continue;
                }
                let mut stack = vec![s];
                comp[s] = count;
                while let Some(t) = stack.pop() {
                    for (&n, _) in &adj[t] {
                        if comp[n] == usize::MAX && cluster[n] == cluster[s] {
                            comp[n] = count;
                            stack.push(n);
                        }
                    }
                }
                count += 1;
            }
            // the largest component of each cluster stays; the others move
            let mut size = vec![0usize; count];
            for &c in &comp {
                size[c] += 1;
            }
            let mut stray: Option<usize> = None;
            for c in 0..count {
                let cl = (0..tiles.len()).find(|&t| comp[t] == c).map(|t| cluster[t]).unwrap_or(0);
                let biggest = (0..count).filter(|&o| (0..tiles.len()).any(|t| comp[t] == o && cluster[t] == cl)).max_by_key(|&o| (size[o], std::cmp::Reverse(o)));
                if biggest != Some(c) && stray.map_or(true, |s| size[c] < size[s]) {
                    stray = Some(c);
                }
            }
            let Some(c) = stray else { break };
            let members: Vec<usize> = (0..tiles.len()).filter(|&t| comp[t] == c).collect();
            let mut to: HashMap<usize, usize> = HashMap::new();
            for &t in &members {
                for (&n, &len) in &adj[t] {
                    if comp[n] != c {
                        *to.entry(cluster[n]).or_default() += len;
                    }
                }
            }
            let Some((&target, _)) = to.iter().max_by_key(|(&cl, &len)| (len, std::cmp::Reverse(cl))) else { break };
            for &t in &members {
                cluster[t] = target;
            }
        }
        let mut used: Vec<usize> = (0..k).filter(|c| cluster.contains(c)).collect();
        used.sort();
        if used.len() < 2 {
            return Err(Refused::NotSplittable);
        }
        let choice = self.regions[i].choice.clone();
        let bias = self.regions[i].bias.clone();
        let mut children = Vec::new();
        for c in used {
            let mut part: Vec<u32> = (0..tiles.len()).filter(|&t| cluster[t] == c).map(|t| tiles[t]).collect();
            part.sort();
            let child = self.next_region_id;
            self.next_region_id += 1;
            self.regions.push(Region { id: child, tiles: part, parent: Some(id), active: true, choice: choice.clone(), bias: bias.clone() });
            children.push(child);
        }
        self.regions[i].active = false;
        Ok(children)
    }

    /// Put the parts of a refined region back: they go, and the region is active again with the choices
    /// it had when it was refined.
    pub fn recombine(&mut self, id: u32) -> Result<(), Refused> {
        let i = self.index_of(id).ok_or(Refused::NoSuchRegion)?;
        if self.regions[i].active {
            return Err(Refused::NotRefined);
        }
        let children: Vec<u32> = self.regions.iter().filter(|r| r.parent == Some(id)).map(|r| r.id).collect();
        if children.iter().any(|&c| self.region(c).is_some_and(|r| !r.active)) {
            return Err(Refused::ChildRefined);
        }
        self.regions.retain(|r| r.parent != Some(id));
        let i = self.index_of(id).ok_or(Refused::NoSuchRegion)?;
        self.regions[i].active = true;
        Ok(())
    }

    /// The index into `regions` of the active region of every pixel of a `w` x `h` picture, by the nearest
    /// pixel of the label map: how the Draft and the full-size render find a pixel's region.
    pub fn pixel_regions(&self, w: usize, h: usize) -> Vec<u32> {
        let mut region_of_tile = vec![u32::MAX; self.tiles];
        for (i, r) in self.regions.iter().enumerate() {
            if r.active {
                for &t in &r.tiles {
                    region_of_tile[t as usize] = i as u32;
                }
            }
        }
        (0..w * h)
            .map(|p| {
                let (x, y) = (((p % w) * self.w / w).min(self.w - 1), ((p / w) * self.h / h).min(self.h - 1));
                region_of_tile[self.label[y * self.w + x] as usize]
            })
            .collect()
    }

    /// The user's choices as the full-size merge takes them: each quad of a `hw` x `hh` half-resolution
    /// picture in its region, and per region the choice for every exposure.
    pub fn decisions(&self, hw: usize, hh: usize) -> hdr::Decisions {
        let code = |c: &Choice| match c {
            Choice::Auto => hdr::CHOICE_AUTO,
            Choice::Include => hdr::CHOICE_INCLUDE,
            Choice::Exclude => hdr::CHOICE_EXCLUDE,
        };
        hdr::Decisions {
            region_of: self.pixel_regions(hw, hh),
            choices: self.regions.iter().map(|r| r.choice.iter().map(code).collect()).collect(),
            include_floor: INCLUDE_FLOOR,
            bias: self.regions.iter().map(|r| (0..self.sources).map(|s| r.bias_of(s)).collect()).collect(),
        }
    }

    // ----------------------------------------------------------------------- the persisted form
    //
    // Three parts, so an edit rewrites only the small one: `meta` never changes after the merge (the
    // tiles' statistics and features), `regions` is what the user's edits change, and the label map.

    /// What never changes after the merge, as text.
    pub fn meta_json(&self) -> String {
        serde_json::to_string(&Meta {
            algorithm: ALGORITHM.into(),
            format: FORMAT,
            sources: self.sources,
            working: (self.w, self.h),
            tiles: self.tiles,
            tile_px: self.tile_px.clone(),
            tile_stat: self.tile_stat.clone(),
            tile_feat: self.tile_feat.clone(),
        })
        .unwrap_or_default()
    }

    /// The regions and the choices on them, as text: what an edit changes.
    pub fn regions_json(&self) -> String {
        serde_json::to_string(&RegionsRecord { next_region_id: self.next_region_id, regions: self.regions.clone() }).unwrap_or_default()
    }

    /// The label map as it is stored: the tile of every working pixel, u16 little endian.
    pub fn label_bytes(&self) -> Vec<u8> {
        self.label.iter().flat_map(|t| t.to_le_bytes()).collect()
    }

    /// The mosaic from its three stored parts. An error says what is wrong with them.
    pub fn from_parts(meta: &str, regions: &str, label: &[u8]) -> Result<Mosaic, String> {
        let m: Meta = serde_json::from_str(meta).map_err(|e| format!("the mosaic is not readable: {e}"))?;
        if m.algorithm != ALGORITHM || m.format != FORMAT {
            return Err(format!("the mosaic is from another algorithm ({} format {})", m.algorithm, m.format));
        }
        let r: RegionsRecord = serde_json::from_str(regions).map_err(|e| format!("the mosaic's regions are not readable: {e}"))?;
        let (w, h) = m.working;
        if label.len() != 2 * w * h {
            return Err(format!("the label map is {} bytes, {} expected", label.len(), 2 * w * h));
        }
        let label: Vec<u16> = label.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        if label.iter().any(|&t| t as usize >= m.tiles) || m.tile_px.len() != m.tiles || m.tile_stat.len() != m.tiles || m.tile_feat.len() != m.tiles {
            return Err("the mosaic's tables do not match its tile count".into());
        }
        if r.regions.iter().any(|g| g.tiles.iter().any(|&t| t as usize >= m.tiles) || g.choice.len() != m.sources) {
            return Err("the mosaic's regions do not match its tiles and exposures".into());
        }
        Ok(Mosaic {
            sources: m.sources,
            w,
            h,
            label,
            tiles: m.tiles,
            tile_px: m.tile_px,
            tile_stat: m.tile_stat,
            tile_feat: m.tile_feat,
            regions: r.regions,
            next_region_id: r.next_region_id,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Meta {
    algorithm: String,
    format: u32,
    sources: usize,
    working: (usize, usize),
    tiles: usize,
    tile_px: Vec<u32>,
    tile_stat: Vec<Vec<TileStat>>,
    tile_feat: Vec<[f32; 5]>,
}

#[derive(Serialize, Deserialize)]
struct RegionsRecord {
    next_region_id: u32,
    regions: Vec<Region>,
}

// --------------------------------------------------------------------------------- the Draft

/// The Draft at a part of the frame: every exposure binned to RGB in the Base's units (its white = 1),
/// with whether it is usable at each pixel and how much of it the ghost mask moves. Made once per merge;
/// an edit re-weights and re-sums it.
pub struct Draft {
    pub w: usize,
    pub h: usize,
    /// `e[f]`: normalised radiance, three floats a pixel.
    pub e: Vec<Vec<f32>>,
    /// `lin[f]`: the exposure's own linear value (its black 0, white 1), for the hat weight.
    pub lin: Vec<Vec<f32>>,
    pub ok: Vec<Vec<u8>>,
    /// `moved[f]`: the share of each pixel the engine's ghost mask says moved (zero for the Base).
    pub moved: Vec<Vec<f32>>,
    pub scale: Vec<f32>,
}

impl Draft {
    /// The Draft of a merge at `1/bin` of the frame: the exposures read where the engine's alignment
    /// puts them, usable where they are neither clipped nor crushed.
    pub fn from_run(run: &hdr::Run, bin: usize) -> Draft {
        let (fw, fh) = (run.frames[run.base].raw.width, run.frames[run.base].raw.height);
        let (w, h) = (fw / bin, fh / bin);
        let cfa = match &run.frames[run.base].raw.photometric {
            rawler::rawimage::RawPhotometricInterpretation::Cfa(c) => c.cfa.clone(),
            _ => rawler::CFA::new("RGGB"),
        };
        let (mut e, mut lin, mut ok, mut moved) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let hw = fw / 2;
        for (i, s) in run.frames.iter().enumerate() {
            let d = s.data();
            let range = s.range();
            let (clip, crush) = (s.white - hdr::CLIP_MARGIN * range, s.black + hdr::CRUSH_SIGMAS * run.sigma_raw);
            let mut ef = vec![0f32; w * h * 3];
            let mut lf = vec![0f32; w * h];
            let mut of = vec![0u8; w * h];
            ef.par_chunks_mut(w * 3).zip(lf.par_chunks_mut(w)).zip(of.par_chunks_mut(w)).enumerate().for_each(|(y, ((erow, lrow), orow))| {
                for x in 0..w {
                    let (mut sum, mut cnt) = ([0f32; 3], [0u32; 3]);
                    let mut bad = false;
                    for dy in 0..bin {
                        for dx in 0..bin {
                            let (px, py) = (x * bin + dx, y * bin + dy);
                            let (sx, sy) = (px as i32 + 2 * run.shifts[i].0, py as i32 + 2 * run.shifts[i].1);
                            let inside = sx >= 0 && sy >= 0 && (sx as usize) < fw && (sy as usize) < fh;
                            let (qx, qy) = if inside { (sx as usize, sy as usize) } else { (px, py) };
                            bad |= !inside;
                            let v = d[qy * fw + qx] as f32;
                            bad |= v >= clip || v <= crush;
                            let c = match cfa.color_at(qy, qx) {
                                0 => 0,
                                2 => 2,
                                _ => 1,
                            };
                            sum[c] += (v - s.black).max(0.0);
                            cnt[c] += 1;
                        }
                    }
                    let mut mean = 0f32;
                    for c in 0..3 {
                        let m = sum[c] / cnt[c].max(1) as f32 / range;
                        erow[x * 3 + c] = m * run.scales[i];
                        mean += m / 3.0;
                    }
                    lrow[x] = mean;
                    orow[x] = (!bad) as u8;
                }
            });
            e.push(ef);
            lin.push(lf);
            ok.push(of);
            moved.push(if run.ghosts[i].is_empty() {
                vec![0f32; w * h]
            } else {
                (0..w * h).map(|p| run.ghosts[i][((p / w) * bin / 2).min(fh / 2 - 1) * hw + ((p % w) * bin / 2).min(hw - 1)]).collect()
            });
        }
        Draft { w, h, e, lin, ok, moved, scale: run.scales.clone() }
    }

    /// The Draft as 8-bit sRGB (a plain tone map) under the mosaic's choices: the engine's weights (the hat
    /// on the exposure's own value, by exposure time, zero where unusable, scaled by one minus how much
    /// moved) times the user's choice: Exclude is zero, Include lifts a usable exposure to at least
    /// `INCLUDE_FLOOR` of the weight there, Auto leaves the engine's number.
    pub fn render(&self, mosaic: &Mosaic) -> Vec<u8> {
        let region_of = mosaic.pixel_regions(self.w, self.h);
        let choices: Vec<Vec<Choice>> = mosaic.regions.iter().map(|r| r.choice.clone()).collect();
        let bias: Vec<Vec<f32>> = mosaic.regions.iter().map(|r| (0..self.e.len()).map(|s| r.bias_of(s)).collect()).collect();
        let mut out = vec![0u8; self.w * self.h * 3];
        self.render_biased(&region_of, &choices, &bias, &mut out);
        out
    }

    /// The weights of the exposures at pixel `p` of region `r`: the engine's, then the user's choice, then the
    /// bias. Returns them and their sum.
    fn weights_at(&self, p: usize, r: usize, choices: &[Vec<Choice>], bias: &[Vec<f32>]) -> ([f32; MAX_SOURCES], f32) {
        let n = self.e.len().min(MAX_SOURCES);
        let mut ws = [0f32; MAX_SOURCES];
        let mut total = 0f32;
        for f in 0..n {
            let mut wt = if self.ok[f][p] == 1 { hdr::hat(self.lin[f][p]).max(1e-3) / self.scale[f] } else { 0.0 };
            wt *= 1.0 - self.moved[f][p];
            ws[f] = wt;
            total += wt;
        }
        if let Some(choice) = choices.get(r) {
            for f in 0..n {
                match choice.get(f).copied().unwrap_or(Choice::Auto) {
                    Choice::Exclude => ws[f] = 0.0,
                    Choice::Include if self.ok[f][p] == 1 => ws[f] = ws[f].max(INCLUDE_FLOOR * total),
                    _ => {}
                }
            }
        }
        if let Some(b) = bias.get(r) {
            for f in 0..n {
                ws[f] *= b.get(f).copied().unwrap_or(1.0);
            }
        }
        (ws, ws[..n].iter().sum())
    }

    /// Per region (by index), the typical share of the weight each exposure has there: the mean over the
    /// region's pixels of its weight over the sum, after the choices and the bias. Zero where unusable.
    pub fn typical_weights(&self, mosaic: &Mosaic) -> Vec<Vec<f32>> {
        let region_of = mosaic.pixel_regions(self.w, self.h);
        let choices: Vec<Vec<Choice>> = mosaic.regions.iter().map(|r| r.choice.clone()).collect();
        let bias: Vec<Vec<f32>> = mosaic.regions.iter().map(|r| (0..self.e.len()).map(|s| r.bias_of(s)).collect()).collect();
        let n = self.e.len().min(MAX_SOURCES);
        let mut sum = vec![vec![0f64; n]; mosaic.regions.len()];
        let mut count = vec![0usize; mosaic.regions.len()];
        for p in 0..self.w * self.h {
            let r = region_of[p] as usize;
            if r >= sum.len() {
                continue;
            }
            let (ws, total) = self.weights_at(p, r, &choices, &bias);
            if total > 0.0 {
                for f in 0..n {
                    sum[r][f] += (ws[f] / total) as f64;
                }
            }
            count[r] += 1;
        }
        sum.iter().zip(&count).map(|(s, &c)| s.iter().map(|&v| if c > 0 { (v / c as f64) as f32 } else { 0.0 }).collect()).collect()
    }

    /// [`Draft::render`] with the pixels' regions (`Mosaic::pixel_regions`) and the choices per region index given.
    pub fn render_with(&self, region_of: &[u32], choices: &[Vec<Choice>], out: &mut [u8]) {
        self.render_biased(region_of, choices, &[], out)
    }

    /// [`Draft::render_with`] and the bias per region and exposure (empty: none).
    pub fn render_biased(&self, region_of: &[u32], choices: &[Vec<Choice>], bias: &[Vec<f32>], out: &mut [u8]) {
        let n = self.e.len().min(MAX_SOURCES);
        out.par_chunks_mut(self.w * 3).enumerate().for_each(|(y, row)| {
            for x in 0..self.w {
                let p = y * self.w + x;
                let r = region_of[p] as usize;
                let (ws, sw) = self.weights_at(p, r, choices, bias);
                let mut rgb = [0f32; 3];
                if sw > 0.0 {
                    for f in 0..n {
                        for c in 0..3 {
                            rgb[c] += ws[f] * self.e[f][p * 3 + c];
                        }
                    }
                    for c in 0..3 {
                        rgb[c] /= sw;
                    }
                } else {
                    for c in 0..3 {
                        rgb[c] = self.e[0][p * 3 + c];
                    }
                }
                for c in 0..3 {
                    let v = rgb[c].max(0.0);
                    let t = v * (1.0 + v / 16.0) / (1.0 + v); // the plain tone map the other probes use
                    row[x * 3 + c] = (t.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
                }
            }
        });
    }
}

// ------------------------------------------------------------------------- from a real merge

/// The per-pixel masks of a merge at the working size: the share of each exposure's raw pixels clipped
/// and crushed there, and the engine's ghost mask averaged.
pub fn source_masks(run: &hdr::Run, f: usize, w: usize, h: usize) -> Vec<SourceMasks> {
    let (fw, fh) = (run.frames[run.base].raw.width, run.frames[run.base].raw.height);
    let hw = fw / 2;
    run.frames
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let d = s.data();
            let range = s.range();
            let (clip, crush) = (s.white - hdr::CLIP_MARGIN * range, s.black + hdr::CRUSH_SIGMAS * run.sigma_raw);
            let (mut clipped, mut crushed, mut moved) = (vec![0f32; w * h], vec![0f32; w * h], vec![0f32; w * h]);
            let block = 2 * f;
            for y in 0..h {
                for x in 0..w {
                    let (mut c, mut k, mut n) = (0u32, 0u32, 0u32);
                    for dy in (0..block).step_by(2) {
                        for dx in (0..block).step_by(2) {
                            let (px, py) = (x * block + dx, y * block + dy);
                            if px >= fw || py >= fh {
                                continue;
                            }
                            let v = d[py * fw + px] as f32;
                            c += (v >= clip) as u32;
                            k += (v <= crush) as u32;
                            n += 1;
                        }
                    }
                    let n = n.max(1) as f32;
                    clipped[y * w + x] = c as f32 / n;
                    crushed[y * w + x] = k as f32 / n;
                    if !run.ghosts[i].is_empty() {
                        let mut m = 0f32;
                        for dy in 0..f {
                            for dx in 0..f {
                                m += run.ghosts[i][(y * f + dy) * hw + x * f + dx];
                            }
                        }
                        moved[y * w + x] = m / (f * f) as f32;
                    }
                }
            }
            SourceMasks { clipped, crushed, moved }
        })
        .collect()
}

/// The mosaic of a merge: the merged picture demosaiced at half size and averaged to the working size, cut
/// into tiles, each tile's exposures measured, the regions made. `merged_raw` is the merge as a raw
/// (`hdr::merged_raw`).
pub fn mosaic_of(run: &hdr::Run, merged_raw: &rawler::RawImage) -> Result<Mosaic, String> {
    let profile = crate::color::camera_neutral(merged_raw);
    let (rgb, hw, hh) = crate::demosaic_half_with(merged_raw, &profile).map_err(|e| e.to_string())?;
    let (hw, hh) = (hw as usize, hh as usize);
    let f = WORK_FACTOR;
    let (w, h) = (hw / f, hh / f);
    let mut lab = vec![[0f32; 3]; w * h];
    lab.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = [0f64; 3];
            for dy in 0..f {
                for dx in 0..f {
                    let i = ((y * f + dy) * hw + x * f + dx) * 3;
                    for c in 0..3 {
                        s[c] += rgb[i + c].max(0.0) as f64;
                    }
                }
            }
            let n = (f * f) as f64;
            let (r, g, b) = (s[0] / n + 1e-5, s[1] / n + 1e-5, s[2] / n + 1e-5);
            let y_lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            *o = [y_lum.log2() as f32, (r / g).log2() as f32, (b / g).log2() as f32];
        }
    });
    let (tile_of, tiles) = segment(&lab, w, h, TILES, COMPACT, 6);
    let masks = source_masks(run, f, w, h);
    let stat = tile_stats(&masks, &tile_of, tiles);
    let feat = tile_features(&lab, &tile_of, tiles, w);
    Ok(Mosaic::build(&tile_of, tiles, w, h, stat, feat))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w` x `h` picture of `cols` x `rows` equal rectangular tiles, tile ids row by row.
    fn grid(w: usize, h: usize, cols: usize, rows: usize) -> Vec<u32> {
        (0..w * h).map(|p| ((p / w) * rows / h * cols + (p % w) * cols / w) as u32).collect()
    }

    fn usable() -> TileStat {
        TileStat { clipped: 0, crushed: 0, moved: 0 }
    }

    fn crushed() -> TileStat {
        TileStat { clipped: 0, crushed: 90, moved: 0 }
    }

    fn features(tiles: usize, cols: usize, w: usize, h: usize, rows: usize) -> Vec<[f32; 5]> {
        (0..tiles).map(|t| [-3.0, 0.0, 0.0, ((t % cols) as f32 + 0.5) * w as f32 / cols as f32, ((t / cols) as f32 + 0.5) * h as f32 / rows as f32]).collect()
    }

    /// 64x64, a 4x4 grid of tiles, two exposures: the second is crushed in the left half.
    fn left_right() -> Mosaic {
        let (w, h, cols, rows) = (64, 64, 4, 4);
        let label = grid(w, h, cols, rows);
        let stat: Vec<Vec<TileStat>> = (0..16).map(|t| vec![usable(), if t % 4 < 2 { crushed() } else { usable() }]).collect();
        Mosaic::build(&label, 16, w, h, stat, features(16, cols, w, h, rows))
    }

    #[test]
    fn a_tile_is_usable_by_the_three_constants() {
        assert!(usable().usable());
        assert!(TileStat { clipped: 19, crushed: 19, moved: 24 }.usable());
        assert!(!TileStat { clipped: 20, crushed: 0, moved: 0 }.usable());
        assert!(!TileStat { clipped: 0, crushed: 20, moved: 0 }.usable());
        assert!(!TileStat { clipped: 0, crushed: 0, moved: 25 }.usable());
    }

    #[test]
    fn touching_tiles_of_equal_eligibility_are_one_region() {
        let m = left_right();
        assert_eq!(m.regions.len(), 2, "the left half and the right half: {:?}", m.regions.iter().map(|r| &r.tiles).collect::<Vec<_>>());
        assert_eq!(m.regions[0].tiles, [0, 1, 4, 5, 8, 9, 12, 13]);
        assert_eq!(m.regions[1].tiles, [2, 3, 6, 7, 10, 11, 14, 15]);
        assert_eq!((m.regions[0].id, m.regions[1].id, m.next_region_id), (0, 1, 2));
        assert!(m.regions.iter().all(|r| r.active && r.parent.is_none() && r.choice == [Choice::Auto, Choice::Auto]));
        assert!(!m.region_usable(&m.regions[0], 1) && m.region_usable(&m.regions[0], 0));
        assert!(m.region_usable(&m.regions[1], 1));
        assert_eq!(m.region_stat(&m.regions[0], 1), crushed());
    }

    #[test]
    fn a_region_under_the_minimum_joins_the_neighbour_it_shares_the_longest_border_with() {
        // one tile of 1/256 of the picture is odd: under MIN_REGION (0.5%), it is taken in
        let (w, h, cols, rows) = (64, 64, 16, 16);
        let label = grid(w, h, cols, rows);
        let stat: Vec<Vec<TileStat>> = (0..256).map(|t| vec![usable(), if t == 100 { crushed() } else { usable() }]).collect();
        let m = Mosaic::build(&label, 256, w, h, stat, features(256, cols, w, h, rows));
        assert_eq!(m.regions.len(), 1, "the odd tile was absorbed");
        assert_eq!(m.regions[0].tiles.len(), 256);
    }

    #[test]
    fn building_twice_gives_the_same_mosaic() {
        assert_eq!(left_right(), left_right());
    }

    #[test]
    fn the_last_usable_exposure_in_a_region_cannot_be_excluded() {
        let mut m = left_right();
        // left: only exposure 0 is usable
        assert_eq!(m.set_choice(0, 0, Choice::Exclude), Err(Refused::LastUsableSource));
        assert_eq!(m.regions[0].choice[0], Choice::Auto, "nothing changed");
        // excluding the unusable one is fine
        assert_eq!(m.set_choice(0, 1, Choice::Exclude), Ok(ChoiceOutcome::Applied));
        // right: both usable, excluding one is fine, then the other is the last
        assert_eq!(m.set_choice(1, 0, Choice::Exclude), Ok(ChoiceOutcome::Applied));
        assert_eq!(m.set_choice(1, 1, Choice::Exclude), Err(Refused::LastUsableSource));
        // bringing it back to Auto always works
        assert_eq!(m.set_choice(1, 0, Choice::Auto), Ok(ChoiceOutcome::Applied));
        assert_eq!(m.set_choice(1, 1, Choice::Exclude), Ok(ChoiceOutcome::Applied));
    }

    #[test]
    fn including_an_unusable_exposure_warns_and_changes_nothing() {
        let mut m = left_right();
        let out = m.set_choice(0, 1, Choice::Include).unwrap();
        assert!(matches!(out, ChoiceOutcome::Warned(_)), "{out:?}");
        assert_eq!(m.regions[0].choice[1], Choice::Auto);
        assert_eq!(m.set_choice(1, 1, Choice::Include), Ok(ChoiceOutcome::Applied), "usable on the right");
        assert_eq!(m.regions[1].choice[1], Choice::Include);
    }

    #[test]
    fn choices_name_a_region_and_an_exposure_that_exist() {
        let mut m = left_right();
        assert_eq!(m.set_choice(9, 0, Choice::Auto), Err(Refused::NoSuchRegion));
        assert_eq!(m.set_choice(0, 5, Choice::Auto), Err(Refused::NoSuchSource));
    }

    /// 96x96, a 6x6 grid of tiles in one region: every tile usable, tiles of two brightnesses (a left and a right half).
    fn one_region() -> Mosaic {
        let (w, h, cols, rows) = (96, 96, 6, 6);
        let label = grid(w, h, cols, rows);
        let stat = vec![vec![usable(), usable()]; 36];
        let mut feat = features(36, cols, w, h, rows);
        for (t, f) in feat.iter_mut().enumerate() {
            f[0] = if t % 6 < 3 { -3.0 } else { -6.0 };
        }
        Mosaic::build(&label, 36, w, h, stat, feat)
    }

    #[test]
    fn refine_splits_a_region_into_connected_parts_along_tile_boundaries() {
        let mut m = one_region();
        assert_eq!(m.regions.len(), 1);
        m.set_choice(0, 1, Choice::Include).unwrap();
        let kids = m.refine(0).unwrap();
        assert!((2..=MAX_CHILDREN).contains(&kids.len()), "{} children", kids.len());
        assert!(!m.regions[0].active, "the parent stays, inactive");
        let mut all: Vec<u32> = Vec::new();
        for &k in &kids {
            let r = m.region(k).unwrap();
            assert_eq!(r.parent, Some(0));
            assert!(r.active);
            assert_eq!(r.choice, [Choice::Auto, Choice::Include], "the choices are inherited");
            all.extend(&r.tiles);
        }
        all.sort();
        assert_eq!(all, (0..36).collect::<Vec<u32>>(), "the parts are disjoint and cover the parent's tiles");
        assert!(kids.iter().all(|&k| k > 0), "new ids");
        // the two brightnesses end up in different parts
        let part_of = |t: u32| kids.iter().find(|&&k| m.region(k).unwrap().tiles.contains(&t)).copied().unwrap();
        assert_ne!(part_of(0), part_of(5));
        assert_eq!(part_of(0), part_of(1));
    }

    #[test]
    fn every_part_of_a_refined_region_is_one_connected_piece() {
        let mut m = one_region();
        let kids = m.refine(0).unwrap();
        let border = borders(&m.label.iter().map(|&t| t as u32).collect::<Vec<_>>(), m.w, m.h);
        for &k in &kids {
            let tiles = &m.region(k).unwrap().tiles;
            let mut seen = vec![tiles[0]];
            let mut grew = true;
            while grew {
                grew = false;
                for &t in tiles {
                    if !seen.contains(&t) && seen.iter().any(|&s| border.contains_key(&(s.min(t) as usize, s.max(t) as usize))) {
                        seen.push(t);
                        grew = true;
                    }
                }
            }
            assert_eq!(seen.len(), tiles.len(), "part {k} is in pieces");
        }
    }

    #[test]
    fn a_region_of_one_tile_cannot_be_refined() {
        let (w, h) = (32, 32);
        let m0 = Mosaic::build(&vec![0u32; w * h], 1, w, h, vec![vec![usable()]], vec![[0.0; 5]]);
        let mut m = m0;
        assert_eq!(m.refine(0), Err(Refused::NotSplittable));
        assert!(m.regions[0].active);
    }

    #[test]
    fn region_ids_are_never_reused_and_recombine_restores_the_parent() {
        let mut m = one_region();
        m.set_choice(0, 1, Choice::Exclude).unwrap();
        let kids = m.refine(0).unwrap();
        let next = m.next_region_id;
        m.set_choice(kids[0], 1, Choice::Auto).unwrap();
        m.recombine(0).unwrap();
        assert_eq!(m.regions.len(), 1, "the parts are gone");
        assert!(m.regions[0].active);
        assert_eq!(m.regions[0].choice, [Choice::Auto, Choice::Exclude], "the choices the parent had when it was refined");
        assert_eq!(m.next_region_id, next, "recombining does not give ids back");
        let again = m.refine(0).unwrap();
        assert!(again.iter().all(|&k| k >= next), "{again:?} are new ids, past {next}");
    }

    #[test]
    fn recombine_needs_a_refined_region_whose_parts_are_whole() {
        let mut m = one_region();
        assert_eq!(m.recombine(0), Err(Refused::NotRefined));
        let kids = m.refine(0).unwrap();
        let big = kids.iter().copied().find(|&k| m.region(k).unwrap().tiles.len() > 1).unwrap();
        m.refine(big).unwrap();
        assert_eq!(m.recombine(0), Err(Refused::ChildRefined));
        m.recombine(big).unwrap();
        m.recombine(0).unwrap();
        assert_eq!(m.recombine(77), Err(Refused::NoSuchRegion));
    }

    #[test]
    fn a_refined_region_is_not_edited_only_its_parts() {
        let mut m = one_region();
        m.refine(0).unwrap();
        assert_eq!(m.set_choice(0, 0, Choice::Exclude), Err(Refused::NotActive));
        assert_eq!(m.refine(0), Err(Refused::NotActive));
    }

    #[test]
    fn the_pixels_find_their_active_regions_at_any_size() {
        let mut m = left_right();
        let at = |m: &Mosaic, w: usize, h: usize| m.pixel_regions(w, h);
        let map = at(&m, 64, 64);
        assert_eq!((map[10 * 64 + 5], map[10 * 64 + 60]), (0, 1));
        let small = at(&m, 16, 16);
        assert_eq!((small[3 * 16 + 1], small[3 * 16 + 14]), (0, 1));
        // refined: the pixels belong to the parts, never the inactive parent
        let mut m2 = one_region();
        let kids = m2.refine(0).unwrap();
        let regions = m2.pixel_regions(96, 96);
        assert!(regions.iter().all(|&r| kids.contains(&m2.regions[r as usize].id)));
        let _ = &mut m;
    }

    #[test]
    fn the_persisted_form_round_trips_and_says_what_is_wrong_with_a_bad_one() {
        let mut m = one_region();
        m.set_choice(0, 1, Choice::Exclude).unwrap();
        m.refine(0).unwrap();
        let (meta, regions) = (m.meta_json(), m.regions_json());
        let again = Mosaic::from_parts(&meta, &regions, &m.label_bytes()).unwrap();
        assert_eq!(again, m);
        assert!(Mosaic::from_parts(&meta, &regions, &m.label_bytes()[2..]).unwrap_err().contains("label map"));
        assert!(Mosaic::from_parts("{", &regions, &[]).unwrap_err().contains("not readable"));
        assert!(Mosaic::from_parts(&meta, "[", &m.label_bytes()).unwrap_err().contains("regions are not readable"));
        let other = meta.replace("slic-1", "slic-2");
        assert!(Mosaic::from_parts(&other, &regions, &m.label_bytes()).unwrap_err().contains("another algorithm"));
        // regions naming a tile or an exposure the mosaic does not have are refused, not trusted
        let bad = regions.replace("\"tiles\":[", "\"tiles\":[99999,");
        assert!(Mosaic::from_parts(&meta, &bad, &m.label_bytes()).unwrap_err().contains("do not match"));
        // the meta does not change with the user's edits; the regions do
        let mut edited = m.clone();
        edited.set_choice(edited.regions[1].id, 0, Choice::Exclude).ok();
        assert_eq!(edited.meta_json(), meta, "the meta never changes");
    }

    // ---- segmentation

    /// A picture whose left half is bright and whose right half is dark, with a little ripple.
    fn two_halves(w: usize, h: usize) -> Vec<[f32; 3]> {
        (0..w * h).map(|p| [if p % w < w / 2 { -1.0 } else { -6.0 } + 0.02 * ((p * 7) % 5) as f32, 0.0, 0.0]).collect()
    }

    #[test]
    fn tiles_follow_a_strong_edge_and_every_tile_is_one_piece() {
        let (w, h) = (64, 64);
        let (tile_of, tiles) = segment(&two_halves(w, h), w, h, 16, COMPACT, 6);
        assert!(tiles >= 8 && tiles <= 40, "{tiles} tiles");
        // no tile crosses the edge down the middle
        for t in 0..tiles as u32 {
            let xs: Vec<usize> = (0..w * h).filter(|&p| tile_of[p] == t).map(|p| p % w).collect();
            assert!(xs.iter().all(|&x| x < w / 2) || xs.iter().all(|&x| x >= w / 2), "tile {t} crosses the edge");
        }
        // one connected piece each
        for t in 0..tiles as u32 {
            let members: Vec<usize> = (0..w * h).filter(|&p| tile_of[p] == t).collect();
            let mut seen = vec![false; w * h];
            let mut stack = vec![members[0]];
            seen[members[0]] = true;
            let mut n = 0;
            while let Some(p) = stack.pop() {
                n += 1;
                let (x, y) = (p % w, p / w);
                for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                    if nx < w && ny < h && !seen[ny * w + nx] && tile_of[ny * w + nx] == t {
                        seen[ny * w + nx] = true;
                        stack.push(ny * w + nx);
                    }
                }
            }
            assert_eq!(n, members.len(), "tile {t} is in pieces");
        }
        assert_eq!(segment(&two_halves(w, h), w, h, 16, COMPACT, 6).0, tile_of, "deterministic");
    }

    #[test]
    fn the_stats_of_a_tile_are_the_shares_of_its_pixels() {
        let (w, h) = (8, 8);
        let tile_of: Vec<u32> = (0..64).map(|p| (p % w >= 4) as u32).collect();
        let mut clipped = vec![0f32; 64];
        for p in 0..64 {
            if p % w >= 4 && p / w < 2 {
                clipped[p] = 1.0; // a quarter of the right tile
            }
        }
        let masks = vec![SourceMasks { clipped, crushed: vec![0.0; 64], moved: Vec::new() }];
        let stat = tile_stats(&masks, &tile_of, 2);
        assert_eq!(stat[0][0], TileStat::default());
        assert_eq!(stat[1][0], TileStat { clipped: 25, crushed: 0, moved: 0 });
        assert!(stat[1][0].usable() == false);
    }

    // ---- the Draft

    /// An 8x8 Draft of two exposures: exposure 0 (the Base) sees the scene as 0.5 (red-ish); exposure 1 (a wing,
    /// scaled up 4x to the Base's units) sees it as 0.25 of its own range, which is 1.0 in the Base's units, but
    /// is clipped (unusable) in the left half.
    fn draft() -> Draft {
        let (w, h) = (8, 8);
        let n = w * h;
        let ok1: Vec<u8> = (0..n).map(|p| (p % w >= 4) as u8).collect();
        Draft {
            w,
            h,
            e: vec![vec![0.5; n * 3], vec![1.0; n * 3]],
            lin: vec![vec![0.5; n], vec![0.25; n]],
            ok: vec![vec![1; n], ok1],
            moved: vec![vec![0.0; n], vec![0.0; n]],
            scale: vec![1.0, 4.0],
        }
    }

    fn level(rgb: &[u8], x: usize, y: usize) -> u8 {
        rgb[(y * 8 + x) * 3]
    }

    #[test]
    fn the_draft_follows_the_choices_per_region() {
        let (w, h, cols, rows) = (8, 8, 2, 1);
        let label = grid(w, h, cols, rows);
        let stat = vec![vec![usable(), TileStat { clipped: 90, crushed: 0, moved: 0 }], vec![usable(), usable()]];
        let mut m = Mosaic::build(&label, 2, w, h, stat, features(2, cols, w, h, rows));
        let d = draft();
        let auto = d.render(&m);
        // left: only the Base is usable, so Auto is the Base's value; right: both, mixed by the weights
        let (left, right) = (level(&auto, 1, 1), level(&auto, 6, 1));
        assert!(right > left, "the wing's brighter radiance counts on the right: {left} {right}");
        // Exclude the wing on the right: the Base alone, as on the left
        m.set_choice(1, 1, Choice::Exclude).unwrap();
        let excluded = d.render(&m);
        assert_eq!(level(&excluded, 6, 1), left);
        assert_eq!(level(&excluded, 1, 1), left, "the left is untouched");
        // Include the wing on the right: at least 15% of the weight, so no less than Auto gave it
        m.set_choice(1, 1, Choice::Auto).unwrap();
        m.set_choice(1, 0, Choice::Exclude).unwrap();
        let wing_only = d.render(&m);
        assert!(level(&wing_only, 6, 1) > level(&excluded, 6, 1));
    }

    // ---- Contribution (4d): bias scales the computed weights; it never sets a share

    /// Left half: the wing is clipped, so only the Base counts; right half: both. Two regions.
    fn halves() -> Mosaic {
        let (w, h, cols, rows) = (8, 8, 2, 1);
        let stat = vec![vec![usable(), TileStat { clipped: 90, crushed: 0, moved: 0 }], vec![usable(), usable()]];
        Mosaic::build(&grid(w, h, cols, rows), 2, w, h, stat, features(2, cols, w, h, rows))
    }

    #[test]
    fn a_bias_scales_the_weight_where_the_exposure_is_usable_and_nowhere_else() {
        let mut m = halves();
        let d = draft();
        let auto = d.render(&m);
        let share = |m: &Mosaic| d.typical_weights(m);
        let w0 = share(&m);
        // the wing's typical share on the right is its computed one; on the left it is nothing (clipped there)
        assert!(w0[1][1] > 0.0 && w0[0][1] == 0.0, "{w0:?}");
        // x4 on the wing on the right: its share rises (a scale of the computed weight, not a fixed number)
        m.set_bias(1, 1, 4.0).unwrap();
        let w1 = share(&m);
        assert!(w1[1][1] > w0[1][1] && w1[1][0] < w0[1][0], "{w1:?} against {w0:?}");
        let (num, den) = (w0[1][1] * 4.0, w0[1][0] + w0[1][1] * 4.0);
        assert!((w1[1][1] - num / den).abs() < 1e-4, "the share is the scaled weight over the new total: {} against {}", w1[1][1], num / den);
        // a bias on an exposure that is clipped at the pixel changes nothing there: the left is as it was
        m.set_bias(0, 1, 8.0).unwrap();
        let out = d.render(&m);
        assert_eq!(level(&out, 1, 1), level(&auto, 1, 1), "clipped stays at zero: no bias brings it back");
        assert_eq!(share(&m)[0], w0[0]);
        // 1 is no bias: back to the start
        m.reset_bias(None);
        assert_eq!(d.render(&m), auto);
    }

    #[test]
    fn a_bias_is_kept_in_range_and_belongs_to_a_region_and_an_exposure() {
        let mut m = halves();
        m.set_bias(1, 1, 1000.0).unwrap();
        assert_eq!(m.regions[1].bias[1], BIAS_MAX);
        m.set_bias(1, 1, 0.0).unwrap();
        assert_eq!(m.regions[1].bias[1], BIAS_MIN, "never zero: that is Exclude's job");
        assert_eq!(m.set_bias(9, 0, 2.0), Err(Refused::NoSuchRegion));
        assert_eq!(m.set_bias(0, 5, 2.0), Err(Refused::NoSuchSource));
        assert_eq!(m.regions[0].bias_of(1), 1.0);
        m.set_bias(0, 0, 2.0).unwrap();
        m.reset_bias(Some(0));
        assert_eq!(m.regions[0].bias_of(0), 1.0);
        assert_eq!(m.regions[1].bias[1], BIAS_MIN, "reset one region leaves the others");
        m.reset_bias(None);
        assert!(m.regions.iter().all(|r| (0..2).all(|s| r.bias_of(s) == 1.0)));
    }

    #[test]
    fn a_bias_survives_the_persisted_form_and_a_refine_hands_it_on() {
        let (w, h, cols, rows) = (8, 8, 4, 4);
        let stat = vec![vec![usable(), usable()]; 16];
        let mut m = Mosaic::build(&grid(w, h, cols, rows), 16, w, h, stat, features(16, cols, w, h, rows));
        m.set_bias(0, 1, 2.0).unwrap();
        let back = Mosaic::from_parts(&m.meta_json(), &m.regions_json(), &m.label_bytes()).unwrap();
        assert_eq!(back, m);
        assert_eq!(back.regions[0].bias_of(1), 2.0);
        let kids = m.refine(0).unwrap();
        assert!(kids.iter().all(|&k| m.regions[m.index_of(k).unwrap()].bias_of(1) == 2.0), "the parts keep the parent's bias");
        // a mosaic kept before biases existed reads as no bias
        let mut v: serde_json::Value = serde_json::from_str(&m.regions_json()).unwrap();
        v["regions"].as_array_mut().unwrap().iter_mut().for_each(|r| {
            r.as_object_mut().unwrap().remove("bias");
        });
        let old = v.to_string();
        let old = Mosaic::from_parts(&m.meta_json(), &old, &m.label_bytes()).unwrap();
        assert!(old.regions.iter().all(|r| r.bias_of(1) == 1.0));
    }

    #[test]
    fn the_saved_merge_takes_the_bias_with_the_choices() {
        let mut m = halves();
        m.set_bias(1, 1, 4.0).unwrap();
        let d = m.decisions(4, 4);
        assert_eq!(d.bias[1], [1.0, 4.0]);
        assert_eq!(d.bias[0], [1.0, 1.0]);
    }

    #[test]
    fn refining_without_choosing_leaves_the_draft_as_it_was() {
        let (w, h, cols, rows) = (8, 8, 4, 4);
        let label = grid(w, h, cols, rows);
        let stat = vec![vec![usable(), usable()]; 16];
        let mut m = Mosaic::build(&label, 16, w, h, stat, features(16, cols, w, h, rows));
        let d = draft();
        let before = d.render(&m);
        m.refine(0).unwrap();
        assert_eq!(d.render(&m), before, "Refine does not change the Draft");
    }

    #[test]
    fn the_draft_ignores_a_choice_to_include_an_exposure_that_is_unusable_at_the_pixel() {
        // a pixel where the wing is not ok: Include (forced past the guard in the data) must not bring it in
        let (w, h, cols, rows) = (8, 8, 1, 1);
        let label = grid(w, h, cols, rows);
        let m = Mosaic::build(&label, 1, w, h, vec![vec![usable(), usable()]], features(1, cols, w, h, rows));
        let d = draft();
        let mut choices = vec![m.regions[0].choice.clone()];
        let region_of = m.pixel_regions(8, 8);
        let mut out = vec![0u8; 8 * 8 * 3];
        d.render_with(&region_of, &choices, &mut out);
        let auto = level(&out, 1, 1);
        choices[0][1] = Choice::Include;
        d.render_with(&region_of, &choices, &mut out);
        assert_eq!(level(&out, 1, 1), auto, "the wing is clipped on the left: Include cannot use it there");
    }

    /// A real bracket through the whole engine: not run by default. The Base first, then the wings:
    /// `STORYLIGHT_HDR_RAWS="<base.CR3>;<wing.CR3>;<wing.CR3>" cargo test -p storylight-pipeline --lib
    /// a_real_bracket -- --ignored --nocapture`. Read-only on the raws; prints the numbers.
    #[test]
    #[ignore = "needs the raws of one bracket in STORYLIGHT_HDR_RAWS"]
    fn a_real_bracket_makes_a_mosaic_a_fast_draft_and_a_refine_that_leaves_it_alone() {
        use std::time::Instant;
        let Some(list) = std::env::var_os("STORYLIGHT_HDR_RAWS") else {
            eprintln!("STORYLIGHT_HDR_RAWS is not set");
            return;
        };
        let paths: Vec<std::path::PathBuf> = list.to_string_lossy().split(';').map(Into::into).collect();
        let frames: Vec<hdr::Src> = paths
            .iter()
            .map(|p| {
                let facts = storylight_ingest::capture::read_exif(p).expect("header facts");
                let ev = storylight_library::rawcheck::ev100(&facts).expect("exposure");
                let raw = rawler::decode_file(p).expect("decode");
                let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
                let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
                hdr::Src { name: p.file_name().unwrap().to_string_lossy().into_owned(), raw, ev, black, white }
            })
            .collect();
        let n = frames.len();
        let mut run = hdr::merge_set(frames, 0, false, &crate::CancelFlag::default(), &mut |_, _| {}).unwrap();
        let samples = std::mem::take(&mut run.merged.e);
        let merged_raw = hdr::merged_raw(&run.frames[0].raw, samples);
        let t = Instant::now();
        let mut m = mosaic_of(&run, &merged_raw).unwrap();
        let made = t.elapsed().as_secs_f64();
        let active = m.active().count();
        let biggest = m.active().map(|r| m.region_px(r)).max().unwrap_or(0) as f64 / (m.w * m.h) as f64;
        eprintln!("mosaic: {} tiles, {} regions, the largest {:.0}% of the picture, made in {made:.2} s; label map {} x {}", m.tiles, active, 100.0 * biggest, m.w, m.h);
        assert!((500..2500).contains(&m.tiles), "{} tiles", m.tiles);
        assert!((1..=40).contains(&active), "{active} regions");
        eprintln!("persisted: {} bytes of meta, {} of regions, {} of label map", m.meta_json().len(), m.regions_json().len(), m.label_bytes().len());
        assert_eq!(Mosaic::from_parts(&m.meta_json(), &m.regions_json(), &m.label_bytes()).unwrap(), m);

        let t = Instant::now();
        let d = Draft::from_run(&run, 4);
        eprintln!("draft {} x {} of {n} exposures prepared in {:.2} s", d.w, d.h, t.elapsed().as_secs_f64());
        let before = d.render(&m);
        let mut times = Vec::new();
        for k in 0..20 {
            let id = m.active().nth(k % active).unwrap().id;
            let source = 1 % n;
            let choice = [Choice::Exclude, Choice::Include, Choice::Auto][k % 3];
            let _ = m.set_choice(id, source, choice);
            let t = Instant::now();
            let _ = d.render(&m);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.total_cmp(b));
        eprintln!("an edit re-renders the Draft in {:.0} ms (median of 20, worst {:.0}; target 300)", times[10], times[19]);
        assert!(times[10] < 300.0);
        // Refine the largest region that has tiles to split along: the Draft does not change
        let mut m2 = mosaic_of(&run, &merged_raw).unwrap();
        let reference = d.render(&m2);
        assert_eq!(reference, before, "the same mosaic, the same Draft");
        let id = m2.active().filter(|r| r.tiles.len() > 1).max_by_key(|r| m2.region_px(r)).map(|r| r.id).expect("a region of several tiles");
        let kids = m2.refine(id).unwrap();
        eprintln!("refined region {id} into {} parts", kids.len());
        assert!(kids.len() <= MAX_CHILDREN);
        assert_eq!(d.render(&m2), reference, "Refine leaves the Draft as it was");
        m2.recombine(id).unwrap();
        assert_eq!(d.render(&m2), reference);
    }
}

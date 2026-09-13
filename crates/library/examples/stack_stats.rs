//! How tight are the stacks? For TODO #580 (JW 2026-09-12: stacks must be VERY
//! similar; the 12-frame cap acts as a chunk size, so stacks come out as runs of
//! 12). A measurement tool, no product code: every folder is opened for reading
//! only (fingerprints come from, and go to, the signature cache, as a scan's do).
//!
//! For each folder: the stack-size histogram under the clustering as it is, how
//! many stacks sit at the cap, and then, over all the folders, 20 stacks drawn at
//! random (a fixed seed): each frame's distance to its stack's centroid and to the
//! frame before it, on the 0..64 scale the join threshold (22) is in.
//!
//! `cargo run --release -p storylight-library --example stack_stats -- [--max-distance 22] [--sample 20] FOLDER...`

use std::path::PathBuf;

use rayon::prelude::*;
use storylight_library::{centroid, cluster_with_reps, distance, fingerprint_one, Frame, GroupingParams, Signature, MAX_STACK};

fn is_media(p: &std::path::Path) -> bool {
    storylight_ingest::is_media_path(p)
}

/// The same tiny generator everywhere, so a sample is the same sample next time.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

fn main() -> anyhow::Result<()> {
    let mut max_distance = GroupingParams::default().max_distance;
    let mut sample = 20usize;
    let mut folders: Vec<String> = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--max-distance" => max_distance = args.next().expect("a number").parse()?,
            "--sample" => sample = args.next().expect("a number").parse()?,
            _ => folders.push(a),
        }
    }
    let params = GroupingParams { max_distance, ..GroupingParams::default() };
    println!("join threshold {} (centroid or neighbour), cap {MAX_STACK}, identical 4", params.max_distance);

    // (folder, size, per-frame (to centroid, to previous), first frame)
    let mut stacks: Vec<(String, usize, Vec<(f32, f32)>, String)> = vec![];
    for dir in &folders {
        let name = PathBuf::from(dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let paths: Vec<PathBuf> = walkdir::WalkDir::new(dir)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_media(e.path()))
            .map(|e| e.into_path())
            .collect();
        let items: Vec<(Frame, Signature)> = paths.par_iter().filter_map(fingerprint_one).collect();
        let groupings = cluster_with_reps(dir, items, &params);

        // Sizes are in pictures: a bracket (3 raws and a JPG) is one, as the cap counts it.
        let mut hist = [0usize; 14]; // 1..=12, 13+
        let (mut multi, mut at_cap, mut over_cap, mut largest, mut frames) = (0usize, 0usize, 0usize, 0usize, 0usize);
        for (g, reps) in &groupings {
            let n = reps.len();
            frames += g.frames.len();
            largest = largest.max(n);
            hist[(n.min(13)) - 1] += 1;
            if n >= 2 {
                multi += 1;
            }
            if n == MAX_STACK {
                at_cap += 1;
            }
            if n > MAX_STACK {
                over_cap += 1;
            }
            if n >= 3 {
                let c = centroid(reps);
                let per: Vec<(f32, f32)> = reps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (distance(&c, s), if i == 0 { 0.0 } else { distance(&reps[i - 1], s) }))
                    .collect();
                stacks.push((name.clone(), n, per, g.frames[0].filename.clone()));
            }
        }
        println!("\n{name}: {frames} frames, {} groupings, {multi} stacks of 2 or more pictures, largest {largest} pictures", groupings.len());
        println!(
            "  sizes: {}",
            hist.iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| format!("{}{}:{n}", i + 1, if i == 13 - 1 { "+" } else { "" }))
                .collect::<Vec<_>>()
                .join(" ")
        );
        println!(
            "  at the cap ({MAX_STACK}): {at_cap} = {:.0}% of the stacks of 2 or more; above it (true duplicates): {over_cap}",
            100.0 * at_cap as f64 / multi.max(1) as f64
        );
    }

    println!("\n{sample} random stacks of 3 or more frames (distance to centroid / to the frame before, max and mean):");
    println!("{:<34} {:<14} {:>4}  {:>14}  {:>14}", "collection", "first frame", "n", "to centroid", "to previous");
    let mut rng = Lcg(580);
    let mut pool: Vec<usize> = (0..stacks.len()).collect();
    for _ in 0..sample.min(pool.len()) {
        let at = pool.swap_remove(rng.next() as usize % pool.len());
        let (name, n, per, first) = &stacks[at];
        let stat = |f: fn(&(f32, f32)) -> f32, skip: usize| {
            let v: Vec<f32> = per.iter().skip(skip).map(f).collect();
            (v.iter().cloned().fold(0.0, f32::max), v.iter().sum::<f32>() / v.len().max(1) as f32)
        };
        let (cm, ca) = stat(|p| p.0, 0);
        let (pm, pa) = stat(|p| p.1, 1);
        println!("{:<34} {first:<14} {n:>4}  {cm:>6.1} / {ca:>5.1}  {pm:>6.1} / {pa:>5.1}", name.chars().take(34).collect::<String>());
    }
    Ok(())
}

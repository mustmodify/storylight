//! #369: sharpness and blown area before and after the shared downscale, over whole shoots. Read only.
//!
//!   cargo run -p storylight-library --example shrink_refit_probe --release -- [--out file.csv] <folder>...
//!
//! For every raw directly in each folder: the preview decoded once, then both ways measured: from the full-size picture
//! (each with its own Triangle resize, what the analysis did) and from the shared box-averaged downscale (what it does now).
//! Prints per shoot: the counts of the sharpness buckets (the badge's 0..4 grades) and of blown-area issues before and
//! after, how many frames change bucket, the spread of the ratio of the two best_region values, the rank correlation of
//! the two orders over the shoot, and, over each run of 10 consecutive frames (a burst's worth), how often the frame
//! ranked sharpest is the same one both ways. `--out` writes every frame's numbers.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use storylight_library as lib;

struct Row {
    name: String,
    old_best: f64,
    new_best: f64,
    old_blown: Option<(f32, f32)>,
    new_blown: Option<(f32, f32)>,
    old_issue: bool,
    new_issue: bool,
    old_ms: f64,
    new_ms: f64,
}

fn ranks(v: &[f64]) -> Vec<f64> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&a, &b| v[a].partial_cmp(&v[b]).unwrap());
    let mut r = vec![0.0; v.len()];
    for (rank, &i) in idx.iter().enumerate() {
        r[i] = rank as f64;
    }
    r
}

fn spearman(a: &[f64], b: &[f64]) -> f64 {
    let (ra, rb) = (ranks(a), ranks(b));
    let n = a.len() as f64;
    let d2: f64 = ra.iter().zip(&rb).map(|(x, y)| (x - y) * (x - y)).sum();
    1.0 - 6.0 * d2 / (n * (n * n - 1.0))
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.iter().position(|a| a == "--out").map(|i| {
        let p = args.remove(i + 1);
        args.remove(i);
        PathBuf::from(p)
    });
    let mut csv = out.as_ref().map(|p| std::fs::File::create(p).expect("create csv"));
    if let Some(f) = csv.as_mut() {
        writeln!(f, "shoot,frame,old_best,new_best,old_bucket,new_bucket,old_blown,new_blown,old_largest,new_largest,old_issue,new_issue,old_ms,new_ms").unwrap();
    }
    for dir in &args {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("folder")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3")))
            .collect();
        files.sort();
        let rows: Mutex<Vec<(usize, Row)>> = Mutex::new(Vec::new());
        let next = Mutex::new(0usize);
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        let i = *n;
                        *n += 1;
                        i
                    };
                    let Some(p) = files.get(i) else { break };
                    let path = p.to_string_lossy().into_owned();
                    let Some(rgb) = lib::measure_decode(&path) else { continue };
                    let t = std::time::Instant::now();
                    let (os, ob) = lib::measure_full_size(&path, &rgb);
                    let old_ms = t.elapsed().as_secs_f64() * 1000.0;
                    let t = std::time::Instant::now();
                    let (ns, nb) = lib::measure_shrunk(&path, &rgb);
                    let new_ms = t.elapsed().as_secs_f64() * 1000.0;
                    let (Some(os), Some(ns)) = (os, ns) else { continue };
                    let row = Row {
                        name: p.file_name().unwrap().to_string_lossy().into_owned(),
                        old_best: os.best_region,
                        new_best: ns.best_region,
                        old_blown: ob.as_ref().map(|b| (b.blown, b.largest_blown)),
                        new_blown: nb.as_ref().map(|b| (b.blown, b.largest_blown)),
                        old_issue: ob.as_ref().is_some_and(lib::blown_is_issue),
                        new_issue: nb.as_ref().is_some_and(lib::blown_is_issue),
                        old_ms,
                        new_ms,
                    };
                    rows.lock().unwrap().push((i, row));
                });
            }
        });
        let mut rows = rows.into_inner().unwrap();
        rows.sort_by_key(|(i, _)| *i);
        let rows: Vec<Row> = rows.into_iter().map(|(_, r)| r).collect();
        let n = rows.len();
        println!("\n== {dir}: {n} frames");
        let bucket = |v: f64| lib::sharpness_bucket(v) as usize;
        let (mut ob, mut nb) = ([0usize; 5], [0usize; 5]);
        let mut changed = 0;
        for r in &rows {
            ob[bucket(r.old_best)] += 1;
            nb[bucket(r.new_best)] += 1;
            if bucket(r.old_best) != bucket(r.new_best) {
                changed += 1;
            }
        }
        println!("sharpness buckets 0..4 (0 = probably too soft ... 4 = sharp):");
        println!("  before {ob:?}\n  after  {nb:?}\n  {changed} frames ({:.1}%) change bucket", 100.0 * changed as f64 / n as f64);
        let mut ratio: Vec<f64> = rows.iter().map(|r| r.new_best / r.old_best.max(1e-9)).collect();
        ratio.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |f: f64| ratio[((n as f64 - 1.0) * f) as usize];
        println!("best_region new/old: min {:.2}  p10 {:.2}  median {:.2}  p90 {:.2}  max {:.2}", q(0.0), q(0.1), q(0.5), q(0.9), q(1.0));
        let (oi, ni) = (rows.iter().filter(|r| r.old_issue).count(), rows.iter().filter(|r| r.new_issue).count());
        let flipped = rows.iter().filter(|r| r.old_issue != r.new_issue).count();
        println!("blown-area issues: before {oi}, after {ni} ({flipped} frames flip)");
        let (ob_f, nb_f): (Vec<f32>, Vec<f32>) = rows.iter().filter_map(|r| Some((r.old_blown?.0, r.new_blown?.0))).unzip();
        let mean = |v: &[f32]| v.iter().map(|x| *x as f64).sum::<f64>() / v.len().max(1) as f64;
        let worst = ob_f.iter().zip(&nb_f).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        println!("blown fraction: mean before {:.4}, after {:.4}; largest per-frame change {:.4}", mean(&ob_f), mean(&nb_f), worst);
        let (a, b): (Vec<f64>, Vec<f64>) = rows.iter().map(|r| (r.old_best, r.new_best)).unzip();
        println!("rank correlation of best_region over the shoot: {:.4}", spearman(&a, &b));
        let (mut same, mut windows) = (0, 0);
        let mut moved: Vec<String> = Vec::new();
        for (i, (wa, wb)) in a.chunks(10).zip(b.chunks(10)).enumerate() {
            if wa.len() < 5 {
                continue;
            }
            windows += 1;
            let top = |v: &[f64]| v.iter().enumerate().max_by(|x, y| x.1.partial_cmp(y.1).unwrap()).unwrap().0;
            if top(wa) == top(wb) {
                same += 1;
            } else {
                moved.push(format!("frames {}..{}: sharpest {} -> {}", rows[i * 10].name, rows[i * 10 + wa.len() - 1].name, rows[i * 10 + top(wa)].name, rows[i * 10 + top(wb)].name));
            }
        }
        println!("runs of 10 consecutive frames: the sharpest is the same frame in {same} of {windows}");
        for m in moved.iter().take(8) {
            println!("  {m}");
        }
        let (om, nm): (f64, f64) = (rows.iter().map(|r| r.old_ms).sum::<f64>() / n as f64, rows.iter().map(|r| r.new_ms).sum::<f64>() / n as f64);
        println!("time of the two measures per frame (3 threads at once, dev): before {om:.0} ms, after {nm:.0} ms");
        if let Some(f) = csv.as_mut() {
            for r in &rows {
                writeln!(
                    f,
                    "{dir},{},{:.1},{:.1},{},{},{},{},{},{},{},{},{:.0},{:.0}",
                    r.name,
                    r.old_best,
                    r.new_best,
                    bucket(r.old_best),
                    bucket(r.new_best),
                    r.old_blown.map_or(-1.0, |b| b.0 as f64),
                    r.new_blown.map_or(-1.0, |b| b.0 as f64),
                    r.old_blown.map_or(-1.0, |b| b.1 as f64),
                    r.new_blown.map_or(-1.0, |b| b.1 as f64),
                    r.old_issue as u8,
                    r.new_issue as u8,
                    r.old_ms,
                    r.new_ms
                )
                .unwrap();
            }
        }
    }
}

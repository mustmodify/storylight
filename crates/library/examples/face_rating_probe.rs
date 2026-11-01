//! F5 (#788): does the face rating predict JW's picks? Read-only on the shoot (the originals and their sidecars are only
//! read; nothing is stored), no catalog.
//!
//! ```text
//! face_rating_probe measure <features.csv> <folder> [--every K] [--all]   measure each frame's judged face, resuming
//! face_rating_probe report  <features.csv>...                     the F5 tables for the csv(s), one shoot each
//! face_rating_probe regroup <features.csv> <stacks.csv>           the same tables, with the stacks of the file given (JW's own,
//!                                                                 read through the app) instead of the automatic ones
//! ```
//!
//! `measure` clusters the folder as the app does (`scan_collection`, default grouping parameters, so the stacks are the
//! automatic ones, not JW's hand edits), reads each frame's pick or reject from its `.xmp` sidecar (`storylight:Flag`),
//! and appends one line per frame of a stack of 2 or more: stack, flag, and the judged face's parts. `report` takes the
//! stacks with 2 or more frames that have a judged face, at least one pick and at least one frame that is not, and asks
//! how often the frame with the top score is a pick, against what chance gives (the share of picks in that stack).
//!
//! `--all` measures EVERY frame of the folder (a frame the automatic clustering left single included): a hand-merged stack can hold
//! frames the clustering did not group. The per-frame numbers do not depend on any stack, so one `measure --all` serves any grouping
//! of the same frames. `regroup` reads `stack,photo` lines (the photo's file name, one line a frame, stacks of 2+ only needed) and
//! scores those stacks with the same rule; a frame that is in no listed stack, or has no measured row, is left out.

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::path::Path;

use storylight_library::face_rating::{parts_of, rating, Weights, DEFAULT_WEIGHTS};
use storylight_library::rubric::face;
use storylight_library::{scan_collection, GroupingParams};

const HEADER: &str = "stack,photo,flag,eyes_open,eye_sharp,smile";

fn flag_of(folder: &Path, filename: &str) -> i32 {
    let stem = Path::new(filename).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let Ok(text) = std::fs::read_to_string(folder.join(format!("{stem}.xmp"))) else { return 0 };
    text.split("storylight:Flag=\"").nth(1).and_then(|t| t.split('"').next()).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn measure(csv: &Path, folder: &str, every: usize, all: bool) {
    if let Err(why) = storylight_library::subjects::availability() {
        eprintln!("detectors not available: {why}");
        std::process::exit(2);
    }
    let done: HashSet<String> = std::fs::read_to_string(csv)
        .map(|t| t.lines().skip(1).filter_map(|l| l.split(',').nth(1).map(str::to_string)).collect())
        .unwrap_or_default();
    let fresh = !csv.exists();
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(csv).expect("open csv");
    if fresh {
        writeln!(out, "{HEADER}").unwrap();
    }
    let groups = scan_collection(folder, GroupingParams::default()).expect("scan");
    eprintln!("{} groupings, {} frames", groups.len(), groups.iter().map(|g| g.count).sum::<usize>());
    let mut n = 0usize;
    for g in groups.iter().filter(|g| all || g.count >= 2) {
        for fr in &g.frames {
            n += 1;
            if n % every.max(1) != 0 || done.contains(&fr.filename) {
                continue;
            }
            let flag = flag_of(Path::new(folder), &fr.filename);
            let (e, s, m) = match storylight_library::subjects::subjects_probe(&fr.path) {
                Some((Some(s), _, _)) => match face::judged(&s) {
                    Some(f) => {
                        let p = parts_of(f);
                        (p.eyes_open, p.eye_sharp, p.smile)
                    }
                    None => (None, None, None),
                },
                _ => (None, None, None),
            };
            let f = |v: Option<f64>| v.map(|v| format!("{v:.4}")).unwrap_or_default();
            writeln!(out, "{},{},{flag},{},{},{}", g.anchor_file, fr.filename, f(e.map(f64::from)), f(s), f(m.map(f64::from))).unwrap();
            out.flush().unwrap();
        }
    }
}

#[derive(Clone, Debug)]
struct Row {
    flag: i32,
    eyes: Option<f32>,
    sharp: Option<f64>,
    smile: Option<f32>,
}

fn load(csv: &Path) -> BTreeMap<String, Vec<Row>> {
    let mut by: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for l in std::fs::read_to_string(csv).expect("read csv").lines().skip(1) {
        let c: Vec<&str> = l.split(',').collect();
        if c.len() < 6 {
            continue;
        }
        let p = |s: &str| s.parse::<f64>().ok();
        by.entry(c[0].to_string()).or_default().push(Row { flag: c[2].parse().unwrap_or(0), eyes: p(c[3]).map(|v| v as f32), sharp: p(c[4]), smile: p(c[5]).map(|v| v as f32) });
    }
    by
}

/// (stacks tested, hits, hits expected by chance, standard deviation of the chance count) for a scoring of a row.
fn test(by: &BTreeMap<String, Vec<Row>>, score: &dyn Fn(&Row, Option<f64>) -> Option<f32>) -> (usize, f64, f64, f64) {
    let (mut n, mut hits, mut exp, mut var) = (0usize, 0.0f64, 0.0f64, 0.0f64);
    for rows in by.values() {
        let best = rows.iter().filter_map(|r| r.sharp).fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
        let scored: Vec<(f32, bool)> = rows.iter().filter_map(|r| score(r, best).map(|s| (s, r.flag == 1))).collect();
        let picks = scored.iter().filter(|s| s.1).count();
        if scored.len() < 2 || picks == 0 || picks == scored.len() {
            continue;
        }
        let top = scored.iter().map(|s| s.0).fold(f32::MIN, f32::max);
        let tied: Vec<&(f32, bool)> = scored.iter().filter(|s| (s.0 - top).abs() < 1e-4).collect();
        n += 1;
        hits += tied.iter().filter(|s| s.1).count() as f64 / tied.len() as f64;
        let c = picks as f64 / scored.len() as f64;
        exp += c;
        var += c * (1.0 - c);
    }
    (n, hits, exp, var.sqrt())
}

fn report(csvs: &[String]) {
    let shoots: Vec<(String, BTreeMap<String, Vec<Row>>)> = csvs.iter().map(|c| (c.clone(), load(Path::new(c)))).collect();
    print_tables(&shoots);
}

/// The features of `features` regrouped into the stacks of `stacks` (`stack,photo` per line).
fn regroup(features: &Path, stacks: &Path) -> BTreeMap<String, Vec<Row>> {
    let mut row_of: BTreeMap<String, Row> = BTreeMap::new();
    for l in std::fs::read_to_string(features).expect("read features").lines().skip(1) {
        let c: Vec<&str> = l.split(',').collect();
        if c.len() < 6 {
            continue;
        }
        let p = |s: &str| s.parse::<f64>().ok();
        row_of.insert(c[1].to_string(), Row { flag: c[2].parse().unwrap_or(0), eyes: p(c[3]).map(|v| v as f32), sharp: p(c[4]), smile: p(c[5]).map(|v| v as f32) });
    }
    let mut by: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for l in std::fs::read_to_string(stacks).expect("read stacks").lines() {
        let Some((stack, photo)) = l.split_once(',') else { continue };
        if let Some(r) = row_of.get(photo.trim()) {
            by.entry(stack.trim().to_string()).or_default().push(r.clone());
        }
    }
    by.retain(|_, rows| rows.len() >= 2);
    by
}

fn print_tables(shoots: &[(String, BTreeMap<String, Vec<Row>>)]) {
    let w = |e: f32, s: f32, m: f32| Weights { eyes_open: e, eye_sharp: s, smile: m };
    let variants: Vec<(&str, Weights)> = vec![
        ("rating (.4 eyes, .4 sharp, .2 smile)", DEFAULT_WEIGHTS),
        ("eyes open alone", w(1.0, 0.0, 0.0)),
        ("eye sharpness alone", w(0.0, 1.0, 0.0)),
        ("smile alone", w(0.0, 0.0, 1.0)),
        ("eyes + sharp (.5/.5)", w(0.5, 0.5, 0.0)),
        ("equal thirds", w(1.0, 1.0, 1.0)),
        ("sharp heavy (.2/.6/.2)", w(0.2, 0.6, 0.2)),
    ];
    for (name, by) in shoots {
        let frames: usize = by.values().map(Vec::len).sum();
        let judged: usize = by.values().flatten().filter(|r| r.eyes.is_some() || r.sharp.is_some() || r.smile.is_some()).count();
        let picks: usize = by.values().flatten().filter(|r| r.flag == 1).count();
        println!("\n{name}: {} stacks of 2+, {frames} frames, {judged} with a judged face read, {picks} picks", by.len());
        println!("{:<40} {:>7} {:>6} {:>9} {:>6}", "scoring", "stacks", "hits", "by chance", "z");
        for (label, wt) in &variants {
            let (n, hits, exp, sd) = test(by, &|r, best| rating(&storylight_library::face_rating::Parts { eyes_open: r.eyes, eye_sharp: r.sharp, smile: r.smile }, best, wt));
            let z = if sd > 0.0 { (hits - exp) / sd } else { 0.0 };
            println!("{label:<40} {n:>7} {hits:>6.1} {exp:>9.1} {z:>6.2}");
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("measure") if a.len() >= 3 => {
            let every = a.iter().position(|x| x == "--every").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
            measure(Path::new(&a[1]), &a[2], every, a.iter().any(|x| x == "--all"))
        }
        Some("regroup") if a.len() >= 3 => {
            let by = regroup(Path::new(&a[1]), Path::new(&a[2]));
            print_tables(&[(format!("{} regrouped by {}", a[1], a[2]), by)]);
        }
        Some("report") if a.len() >= 2 => report(&a[1..]),
        _ => eprintln!("usage: face_rating_probe measure <features.csv> <folder> [--every K] [--all] | report <features.csv>... | regroup <features.csv> <stacks.csv>"),
    }
}

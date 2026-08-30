//! What the standard analysis chore costs over a whole folder, with and without
//! person and face detection, and every frame's resulting numbers.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example first_pass_bench -- \
//!       <folder> [--steps base,add,full] [--csv out.csv]
//!
//! Runs `analyse_folder` (the post-import / open-collection chore: the chore
//! pool, lowest priority, one decode per frame) with the caches in a throwaway
//! folder, never the app's:
//! - `base`: cold, detectors off (STORYLIGHT_MODELS pointed at an empty folder):
//!   the pass as it was before subjects;
//! - `add`: the same caches, detectors on: what a collection already measured
//!   costs the first time a chore reaches it (one more decode per frame, plus
//!   detection);
//! - `full`: fresh caches, detectors on: a new import's first pass.
//! The models are found as the app finds them unless STORYLIGHT_MODELS is set
//! before the run. `--csv` writes each frame's record after the last step.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use storylight_library as lib;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: first_pass_bench <folder> [--steps base,add,full] [--csv out.csv]");
    let (mut steps, mut csv) = (vec!["base".to_string(), "add".into(), "full".into()], None::<String>);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--steps" => steps = args.next().unwrap().split(',').map(str::to_string).collect(),
            "--csv" => csv = args.next(),
            _ => panic!("unknown argument {a}"),
        }
    }
    let models = std::env::var("STORYLIGHT_MODELS").ok();
    let root = std::env::temp_dir().join(format!("sl-first-pass-{}", std::process::id()));
    let set_models = |on: bool| match (on, &models) {
        (true, Some(m)) => std::env::set_var("STORYLIGHT_MODELS", m),
        (true, None) => std::env::remove_var("STORYLIGHT_MODELS"),
        (false, _) => std::env::set_var("STORYLIGHT_MODELS", root.join("no-models")),
    };
    let mut cache = 0;
    let mut fresh = || {
        cache += 1;
        let c = root.join(format!("cache{cache}"));
        std::fs::create_dir_all(&c).unwrap();
        std::env::set_var("LOCALAPPDATA", &c);
    };
    for step in &steps {
        match step.as_str() {
            "base" => {
                fresh();
                set_models(false);
            }
            "add" => set_models(true),
            "full" => {
                fresh();
                set_models(true);
            }
            s => panic!("unknown step {s}"),
        }
        let avail = lib::subjects::availability();
        let t = Instant::now();
        let n = lib::analyse_folder(&dir);
        let s = t.elapsed().as_secs_f64();
        eprintln!(
            "{step:>5}: {n} frames in {s:.1} s ({:.0} ms/frame wall), detectors {}",
            s * 1000.0 / n.max(1) as f64,
            match &avail {
                Ok(id) => format!("on ({id}, {} session pair(s))", lib::subjects::sessions_open()),
                Err(_) => "off".into(),
            }
        );
    }
    let Some(out) = csv else { return };
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p)).collect();
    files.sort();
    let mut s = String::from("file,persons,faces,tiled,p1_score,p1_area,p1_blown,p1_largest_blown,p1_near_white,p1_largest_near_white,frame_blown,frame_largest_blown,f1_score,f1_tiled,f1_height,f1_px_h,f1_luma,f1_vs_rest_ev,f1_spread_ev,f1_left_right_ev,f1_top_bottom_ev,f1_sharp,best_region,rank,issues,person_scores,face_scores\n");
    let o = |v: Option<f32>| v.map(|x| format!("{x:.4}")).unwrap_or_default();
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy();
        let Some((subj, sharp, blown, issues, rank)) = lib::stored_record_probe(&p.to_string_lossy()) else {
            let _ = writeln!(s, "{name},norecord");
            continue;
        };
        let Some(sb) = subj else {
            let _ = writeln!(s, "{name},nosubjects");
            continue;
        };
        let p0 = sb.persons.first();
        let pb = p0.and_then(|p| p.blown);
        let f = sb.faces.first();
        let _ = writeln!(
            s,
            "{name},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.3},{},{},{}",
            sb.persons.len(),
            sb.faces.len(),
            sb.tiled as u8,
            o(p0.map(|p| p.score)),
            o(p0.map(|p| p.rect.area())),
            o(pb.map(|b| b.blown)),
            o(pb.map(|b| b.largest_blown)),
            o(pb.map(|b| b.near_white)),
            o(pb.map(|b| b.largest_near_white)),
            o(blown.map(|b| b.blown)),
            o(blown.map(|b| b.largest_blown)),
            o(f.map(|f| f.score)),
            f.map(|f| (f.tiled as u8).to_string()).unwrap_or_default(),
            o(f.map(|f| f.rect.height())),
            f.map(|f| f.px.1.to_string()).unwrap_or_default(),
            o(f.and_then(|f| f.luma)),
            o(f.and_then(|f| f.vs_rest_ev)),
            o(f.and_then(|f| f.spread_ev)),
            o(f.and_then(|f| f.left_right_ev)),
            o(f.and_then(|f| f.top_bottom_ev)),
            f.and_then(|f| f.sharp).map(|v| format!("{v:.1}")).unwrap_or_default(),
            sharp.map(|v| format!("{:.1}", v.best_region)).unwrap_or_default(),
            rank,
            issues.iter().map(|i| format!("{}:{:.1}", i.kind, i.score)).collect::<Vec<_>>().join(" "),
            sb.persons.iter().map(|p| format!("{:.2}", p.score)).collect::<Vec<_>>().join(" "),
            sb.faces.iter().map(|f| format!("{:.2}", f.score)).collect::<Vec<_>>().join(" "),
        );
    }
    std::fs::write(&out, s).unwrap();
    eprintln!("wrote {out}");
    let _ = std::fs::remove_dir_all(&root);
}

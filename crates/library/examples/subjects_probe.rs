//! Person and face measures for real frames, and what detecting them costs.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example subjects_probe -- \
//!       [--workers N] [--every K] [--out file.csv] <folder> [name-prefix ...]
//!
//! Decodes each frame's preview (the analysis decode, with its guards), then
//! runs `subjects::measure` on it from `--workers` threads at once (default 5,
//! the chore pool's size on a 12-thread machine), writing one CSV row per frame
//! with the first person's and the largest face's measures and every stage's
//! milliseconds. Prints medians, the wall time, the session pairs opened and the
//! process's peak memory. `--every K` takes every Kth frame. The models are
//! found as the app finds them (`STORYLIGHT_MODELS`, else a models folder above
//! the exe); `STORYLIGHT_VISION_SESSIONS` / `STORYLIGHT_VISION_THREADS` change
//! the session pool for comparing shapes, and `STORYLIGHT_PERSON_DETECTOR=off`
//! measures without the person model.

use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::Instant;

use rayon::prelude::*;
use storylight_library as lib;

fn opt(v: Option<f32>) -> String {
    v.map(|x| format!("{x:.3}")).unwrap_or_default()
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let (mut workers, mut every, mut out) = (5usize, 1usize, None::<String>);
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--workers" => workers = args.next().unwrap().parse().unwrap(),
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--out" => out = args.next(),
            _ => rest.push(a),
        }
    }
    let dir = rest.first().expect("usage: subjects_probe [--workers N] [--every K] [--out f.csv] <dir> [prefix ...]").clone();
    let names: Vec<String> = rest[1..].to_vec();
    let t_open = Instant::now();
    match lib::subjects::availability() {
        Ok(id) => eprintln!("detectors: {id} (found, hashed and first sessions opened in {:.0} ms)", t_open.elapsed().as_secs_f64() * 1000.0),
        Err(why) => {
            eprintln!("detectors not available: {why}");
            std::process::exit(2);
        }
    }
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && lib::is_media_path(p))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            names.is_empty() || names.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    let files: Vec<_> = files.into_iter().step_by(every.max(1)).collect();
    eprintln!("{} frames, {workers} workers", files.len());

    let rows = Mutex::new(Vec::<(String, String)>::new());
    let stages = Mutex::new(Vec::<[f64; 9]>::new());
    let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).build().unwrap();
    let wall = Instant::now();
    pool.install(|| {
        files.par_iter().for_each(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Some((s, decode, st)) = lib::subjects::subjects_probe(&p.to_string_lossy()) else {
                rows.lock().unwrap().push((name, "undecodable".into()));
                return;
            };
            let total = st.downscale + st.orient + st.person + st.face + st.tiles + st.measure + st.eyes;
            stages.lock().unwrap().push([decode, st.downscale, st.orient, st.person, st.face, st.tiles, st.measure, st.eyes, total]);
            let mut line = format!("{decode:.0},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},", st.downscale, st.orient, st.person, st.face, st.tiles, st.measure, st.eyes, st.wait);
            match s {
                None => line.push_str("none"),
                Some(s) => {
                    let p0 = s.persons.first();
                    let b = p0.and_then(|p| p.blown);
                    let f = s.faces.first();
                    let _ = write!(
                        line,
                        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                        s.persons_searched as u8,
                        s.faces.iter().filter(|f| f.tiled).count(),
                        f.and_then(|f| f.eyes.as_ref()).map(|e| format!("{:.2}/{:.2}", e.blink[0], e.blink[1])).unwrap_or_default(),
                        f.and_then(|f| f.eyes.as_ref()).map(|e| format!("{:.2}", e.mesh_face)).unwrap_or_default(),
                        s.persons.len(),
                        s.faces.len(),
                        s.tiled as u8,
                        p0.map(|p| format!("{:.3}", p.score)).unwrap_or_default(),
                        p0.map(|p| format!("{:.4}", p.rect.area())).unwrap_or_default(),
                        opt(b.map(|b| b.blown)),
                        opt(b.map(|b| b.largest_blown)),
                        opt(b.map(|b| b.near_white)),
                        opt(b.map(|b| b.largest_near_white)),
                        f.map(|f| format!("{:.3}", f.score)).unwrap_or_default(),
                        f.map(|f| f.tiled as u8).map(|v| v.to_string()).unwrap_or_default(),
                        f.map(|f| format!("{:.5}", f.rect.area())).unwrap_or_default(),
                        f.map(|f| f.px.1.to_string()).unwrap_or_default(),
                        opt(f.and_then(|f| f.luma)),
                        opt(f.and_then(|f| f.vs_rest_ev)),
                        opt(f.and_then(|f| f.spread_ev)),
                        opt(f.and_then(|f| f.left_right_ev)),
                        opt(f.and_then(|f| f.top_bottom_ev)),
                        f.and_then(|f| f.sharp).map(|v| format!("{v:.1}")).unwrap_or_default(),
                        s.persons.iter().map(|p| format!("{:.2}", p.score)).collect::<Vec<_>>().join(" "),
                    );
                }
            }
            rows.lock().unwrap().push((name, line));
        })
    });
    let wall_s = wall.elapsed().as_secs_f64();
    let mut rows = rows.into_inner().unwrap();
    rows.sort();
    let mut csv = String::from("file,decode_ms,downscale_ms,orient_ms,person_ms,face_ms,tiles_ms,measure_ms,eyes_ms,wait_ms,persons_searched,tiled_faces,f1_blink,f1_mesh,persons,faces,tiled,p1_score,p1_area,p1_blown,p1_largest_blown,p1_near_white,p1_largest_near_white,f1_score,f1_tiled,f1_area,f1_px_h,f1_luma,f1_vs_rest_ev,f1_spread_ev,f1_left_right_ev,f1_top_bottom_ev,f1_sharp,person_scores\n");
    for (n, l) in &rows {
        let _ = writeln!(csv, "{n},{l}");
    }
    match &out {
        Some(f) => std::fs::write(f, &csv).unwrap(),
        None => print!("{csv}"),
    }
    let st = stages.into_inner().unwrap();
    let med = |i: usize| {
        let mut v: Vec<f64> = st.iter().map(|s| s[i]).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        let p = |q: f64| v.get(((v.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(0.0);
        (p(0.5), p(0.9), v.iter().sum::<f64>() / v.len().max(1) as f64)
    };
    for (i, n) in ["decode", "downscale", "orient", "person", "face", "tiles", "measure", "eyes", "subjects total"].iter().enumerate() {
        let (m, p90, mean) = med(i);
        eprintln!("{n:>15}: median {m:.1} ms, p90 {p90:.1}, mean {mean:.1}");
    }
    eprintln!("wall {wall_s:.1} s for {} frames ({:.0} ms/frame), {} session pair(s) open", rows.len(), wall_s * 1000.0 / rows.len().max(1) as f64, lib::subjects::sessions_open());
    #[cfg(windows)]
    {
        let pid = std::process::id();
        if let Ok(o) = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-Process -Id {pid}).PeakWorkingSet64 / 1MB")]).output() {
            eprintln!("peak working set: {} MB", String::from_utf8_lossy(&o.stdout).trim());
        }
    }
}

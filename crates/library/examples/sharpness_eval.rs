//! Calibrate the quality metric against known-soft frames.
//! cargo run -p storylight-library --example sharpness_eval -- "<collection dir>"

use storylight_library::assess_sharpness;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: sharpness_eval <dir>");
    let soft = ["7569", "7570", "7670", "7671", "7675", "7699"];
    let interesting: Vec<i64> = vec![7569, 7570, 7670, 7671, 7675, 7699];
    let window: Vec<String> = (7560..=7710).map(|n| format!("_T1A{n}.CR3")).collect();

    let mut rows: Vec<(String, f64, f64, bool)> = Vec::new();
    for f in &window {
        let p = std::path::Path::new(&dir).join(f).to_string_lossy().into_owned();
        if !std::path::Path::new(&p).exists() { continue; }
        if let Some(s) = assess_sharpness(&p) {
            let is_soft = soft.iter().any(|n| f.contains(n));
            rows.push((f.clone(), s.overall, s.best_region, is_soft));
        }
    }
    let maxo = rows.iter().map(|r| r.1).fold(0.0, f64::max);
    let maxr = rows.iter().map(|r| r.2).fold(0.0, f64::max);
    println!("frames: {}  maxOverall: {:.0}  maxRegion: {:.0}", rows.len(), maxo, maxr);
    println!("{:<15} {:>8} {:>8} {:>7} {:>7} {:>6}", "file", "overall", "region", "o%", "r%", "soft");
    for (f, o, r, soft) in &rows {
        let num: i64 = f[4..f.len()-4].parse().unwrap_or(0);
        let near = interesting.iter().any(|b| (num - b).abs() <= 1);
        if near {
            println!("{:<15} {:>8.0} {:>8.0} {:>6.0}% {:>6.0}% {:>6}{}",
                f, o, r, o/maxo*100.0, r/maxr*100.0, soft, if *soft {"  <--"} else {""});
        }
    }
}

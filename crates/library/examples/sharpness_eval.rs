//! Calibrate the sharpness metric against known-soft frames.
//! cargo run -p storylight-library --example sharpness_eval -- "<collection dir>"

use storylight_library::sharpness;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: sharpness_eval <dir>");
    // JW flagged these as soft; the rest of the run should score higher.
    let soft = ["7569", "7570", "7670", "7671", "7675"];
    let window: Vec<String> = (7560..=7680).map(|n| format!("_T1A{n}.CR3")).collect();

    let mut rows: Vec<(String, f64, bool)> = Vec::new();
    for f in &window {
        let p = std::path::Path::new(&dir).join(f).to_string_lossy().into_owned();
        if !std::path::Path::new(&p).exists() {
            continue;
        }
        if let Some(s) = sharpness(&p) {
            let is_soft = soft.iter().any(|n| f.contains(n));
            rows.push((f.clone(), s, is_soft));
        }
    }
    let vals: Vec<f64> = rows.iter().map(|r| r.1).collect();
    let max = vals.iter().cloned().fold(0.0, f64::max);
    let mut sorted = vals.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    println!("frames: {}  median VoL: {:.0}  max VoL: {:.0}", rows.len(), median, max);
    println!("{:<16} {:>10} {:>8} {:>6}", "file", "VoL", "%ofmax", "soft?");
    // Print the flagged ones and a few neighbours around each.
    for (f, s, soft) in &rows {
        let star = if *soft { "  <-- JW" } else { "" };
        // Only print soft ones and their immediate neighbours to keep it short.
        let num: i64 = f[4..f.len()-4].parse().unwrap_or(0);
        let near = ["7569","7570","7670","7671","7675"].iter().any(|n| {
            let base: i64 = n.parse().unwrap();
            (num - base).abs() <= 2
        });
        if near {
            println!("{:<16} {:>10.0} {:>7.0}% {:>6}{}", f, s, s / max * 100.0, soft, star);
        }
    }
}

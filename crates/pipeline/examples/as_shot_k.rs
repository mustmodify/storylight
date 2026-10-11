//! #739, measure-first: can the as-shot colour temperature be had at run time from the camera's own data?
//!
//!   cargo run -p storylight-pipeline --release --example as_shot_k -- <auto_wb_pairs.tsv>
//!
//! For each raw in the pairs file (tools/lr-calibration/auto_set.py): `color::daylight_weight` (where the as-shot light sits between the
//! camera's tungsten and daylight matrices, solved from the as-shot multipliers; linear in mired, clamped to 0..1), and the Kelvin that
//! weight stands for (2856 K at 0, 6504 K at 1). The python side holds it against Lightroom's as-shot Temperature.
use storylight_pipeline::color::daylight_weight;

fn main() -> anyhow::Result<()> {
    let tsv = std::fs::read_to_string(std::env::args().nth(1).expect("usage: as_shot_k <auto_wb_pairs.tsv>"))?;
    println!("photo\tweight\tkelvin\twb_coeffs");
    for line in tsv.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let raw = rawler::decode_file(std::path::Path::new(f[0]))?;
        let w = daylight_weight(&raw);
        let (a, d) = (1.0e6 / 2856.0f32, 1.0e6 / 6504.0f32);
        let k = 1.0e6 / (a + w * (d - a));
        let name = f[2].rsplit('/').next().unwrap_or(f[2]);
        println!("{name}\t{w:.3}\t{k:.0}\t{:?}", raw.wb_coeffs);
    }
    Ok(())
}

//! #828 slice 1a: measure what each built-in vibe DOES, over a fixed set of varied photos, and write the numbers.
//!
//!   run with --release --example builtin_vibes -- <candidates.txt> <out: builtin_vibes_deltas.rs>
//!
//! `candidates.txt`: one raw path per line (a few dozen from different shoots). Each is decoded and rendered neutral at 256 px and its
//! look measured (a frame that is all dark is left out: it changes nothing); the TWELVE that differ most in tone and colour are chosen (farthest point first, from the one nearest the middle).
//! For each built-in, the look of every chosen photo with its numbers on, less that photo's neutral look, is a change; the MEDIAN of the
//! twelve changes is the built-in's delta (`builtin_vibes::LookDelta`), written as a Rust file of numbers only: no photo, no picture, no path.
//! Reads the raws only. GPU needed.
use storylight_pipeline::builtin_vibes::{LookDelta, BUILTINS, COUNT};
use storylight_pipeline::look::{measure, LookTargets};
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;
const PICK: usize = 12;

fn features(t: &LookTargets) -> [f32; 5] {
    [t.light.lstar_p[4] / 25.0, t.light.lstar_p[1] / 15.0, t.light.lstar_p[7] / 15.0, t.colour.chroma_mean / 15.0, t.colour.cast_b / 4.0]
}

fn dist(a: &[f32; 5], b: &[f32; 5]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

fn main() -> anyhow::Result<()> {
    let mut argv = std::env::args().skip(1);
    let list = std::fs::read_to_string(argv.next().expect("usage: builtin_vibes <candidates.txt> <out.rs>"))?;
    let out_path = argv.next().expect("usage: builtin_vibes <candidates.txt> <out.rs>");
    let paths: Vec<String> = list.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    // pass 1: every candidate, neutral
    let mut seen: Vec<(String, LookTargets)> = Vec::new();
    for p in &paths {
        let decoded = match Viewport::decode_raw(std::path::Path::new(p), None, &CancelFlag::default(), true) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("skipped {p}: {e}");
                continue;
            }
        };
        vp.load_decoded(&decoded)?;
        vp.params = PipelineParams::default();
        let img = vp.export_fit_rgb8(EDGE)?;
        let look = measure(&img.rgb, img.w, img.h, None);
        if look.light.lstar_p[7] < 20.0 {
            eprintln!("skipped {p}: all dark (L95 {:.0}); a black frame changes nothing, and would only pull every median toward zero", look.light.lstar_p[7]);
            continue;
        }
        seen.push((p.clone(), look));
    }
    anyhow::ensure!(seen.len() >= PICK, "only {} of the candidates could be read; at least {PICK} are needed", seen.len());
    // the twelve that differ most
    let feats: Vec<[f32; 5]> = seen.iter().map(|(_, t)| features(t)).collect();
    let mean: [f32; 5] = std::array::from_fn(|k| feats.iter().map(|f| f[k]).sum::<f32>() / feats.len() as f32);
    let first = (0..feats.len()).min_by(|&a, &b| dist(&feats[a], &mean).total_cmp(&dist(&feats[b], &mean))).unwrap();
    let mut chosen = vec![first];
    while chosen.len() < PICK {
        let next = (0..feats.len())
            .filter(|i| !chosen.contains(i))
            .max_by(|&a, &b| {
                let da = chosen.iter().map(|&c| dist(&feats[a], &feats[c])).fold(f32::MAX, f32::min);
                let db = chosen.iter().map(|&c| dist(&feats[b], &feats[c])).fold(f32::MAX, f32::min);
                da.total_cmp(&db)
            })
            .unwrap();
        chosen.push(next);
    }
    chosen.sort();
    println!("chosen {PICK} of {}:", seen.len());
    for &i in &chosen {
        let t = &seen[i].1;
        println!("  {}  L50 {:.0}  L5 {:.0}  L95 {:.0}  chroma {:.0}  cast_b {:+.1}", std::path::Path::new(&seen[i].0).file_stem().unwrap().to_string_lossy(), t.light.lstar_p[4], t.light.lstar_p[1], t.light.lstar_p[7], t.colour.chroma_mean, t.colour.cast_b);
    }
    // pass 2: every built-in on every chosen photo
    let mut changes: Vec<Vec<LookDelta>> = vec![Vec::new(); COUNT];
    for &i in &chosen {
        let decoded = Viewport::decode_raw(std::path::Path::new(&seen[i].0), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&decoded)?;
        for (n, b) in BUILTINS.iter().enumerate() {
            vp.params = b.params_on(PipelineParams::default());
            let img = vp.export_fit_rgb8(EDGE)?;
            changes[n].push(LookDelta::between(&seen[i].1, &measure(&img.rgb, img.w, img.h, None)));
        }
    }
    let mut text = String::new();
    text.push_str("//! The measured deltas of the built-in vibes (#828 1a): WRITTEN by the builtin_vibes example; not edited by hand.\n");
    text.push_str(&format!("//! The median of each built-in's change in look over {PICK} varied photos (neutral render to render with its numbers on, 256 px).\n//! Numbers only.\n\n"));
    text.push_str(&format!("use crate::builtin_vibes::LookDelta;\n\npub const DELTAS: [LookDelta; {COUNT}] = [\n"));
    println!("\n{:<18} {:>7} {:>7} {:>7} {:>7}   L* change at p5 / p50 / p95   (spread of p50: min..max)", "built-in", "cast_a", "cast_b", "chroma", "p90");
    for (n, b) in BUILTINS.iter().enumerate() {
        let m = LookDelta::median(&changes[n]);
        let mut p50: Vec<f32> = changes[n].iter().map(|d| d.lstar_p[4]).collect();
        p50.sort_by(f32::total_cmp);
        println!("{:<18} {:>+7.2} {:>+7.2} {:>+7.2} {:>+7.2}   {:>+6.1} {:>+6.1} {:>+6.1}   ({:+.1}..{:+.1})", b.name, m.cast_a, m.cast_b, m.chroma_mean, m.chroma_p90, m.lstar_p[1], m.lstar_p[4], m.lstar_p[7], p50[0], p50[p50.len() - 1]);
        text.push_str(&format!("    // {}\n    LookDelta {{ cast_a: {:?}, cast_b: {:?}, chroma_mean: {:?}, chroma_p90: {:?}, lstar_p: {:?}, clip_white: {:?} }},\n", b.name, m.cast_a, m.cast_b, m.chroma_mean, m.chroma_p90, m.lstar_p, m.clip_white));
    }
    text.push_str("];\n");
    std::fs::write(&out_path, text)?;
    println!("\nwrote {out_path}");
    Ok(())
}

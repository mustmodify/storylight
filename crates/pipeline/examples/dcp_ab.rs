//! Our rawler-derived profile vs Adobe's own, side by side.
//!   cargo run -p storylight-pipeline --example dcp_ab -- <raw> [out.jpg]
use anyhow::Result;
use storylight_pipeline::color::{camera_neutral, ColorProfile};
use storylight_pipeline::{dcp, demosaic_half_with};

fn encode(v: f32) -> u8 { (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8 }

fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("usage: dcp_ab <raw> [out.jpg]");
    let out_path = std::env::args().nth(2).unwrap_or_else(|| "dcp_ab.jpg".into());
    let raw = rawler::decode_file(std::path::Path::new(&path))?;

    let ours = camera_neutral(&raw);
    let model = format!("{} {}", raw.clean_make, raw.clean_model);
    let profiles = dcp::for_camera(&model);
    println!("camera: {model}");
    let mut names: Vec<_> = profiles.keys().cloned().collect();
    names.sort();
    println!("adobe profiles found: {names:?}");

    let want = std::env::var("DCP_PROFILE").unwrap_or_else(|_| "Adobe Standard".into());
    let Some(p) = profiles.get(&want) else {
        println!("no profile named {want:?}");
        return Ok(());
    };
    let d = dcp::read(p)?;
    println!("hue/sat map: {:?}  look table: {:?}  tone curve pts: {:?}",
        d.hue_sat_map[0].as_ref().map(|t| t.dims),
        d.look_table.as_ref().map(|t| t.dims),
        d.tone_curve.as_ref().map(|c| c.len()));
    let adobe = ColorProfile { name: d.name.clone(), cam_to_srgb: d.cam_to_srgb(0).expect("fm") };

    println!("ours  : {:?}", ours.cam_to_srgb);
    println!("adobe : {:?}", adobe.cam_to_srgb);
    let worst = (0..3).flat_map(|i| (0..3).map(move |j| (i, j)))
        .map(|(i, j)| (ours.cam_to_srgb[i][j] - adobe.cam_to_srgb[i][j]).abs())
        .fold(0.0f32, f32::max);
    println!("worst cell difference: {worst:.4}");
    for probe in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.5, 0.5, 0.5]] {
        let a = ours.apply(probe);
        let b = adobe.apply(probe);
        let full = d.render(probe, 0).unwrap_or(b);
        let d8 = (0..3).map(|i| ((a[i] - full[i]) * 255.0).abs()).fold(0.0f32, f32::max);
        println!("  probe {probe:?}: ours {a:?}  adobe-full {full:?}  differ {d8:.1}/255");
    }

    let (l, w, h) = demosaic_half_with(&raw, &ours)?;
    let (mut r, _, _) = demosaic_half_with(&raw, &ColorProfile::passthrough())?;
    for px in r.chunks_exact_mut(3) {
        if let Some(o) = d.render([px[0], px[1], px[2]], 0) {
            px.copy_from_slice(&o);
        }
    }
    let step = ((w / 700).max(1)) as usize;
    let (sw, sh) = ((w as usize).div_ceil(step), (h as usize).div_ceil(step));
    let gap = 8usize;
    let mut img = image::RgbImage::from_pixel((sw * 2 + gap) as u32, sh as u32, image::Rgb([20, 20, 22]));
    for (pane, src) in [(0usize, &l), (sw + gap, &r)] {
        for y in 0..sh { for x in 0..sw {
            let i = ((y * step) * w as usize + x * step) * 3;
            if i + 2 >= src.len() { continue }
            img.put_pixel((pane + x) as u32, y as u32,
                image::Rgb([encode(src[i]), encode(src[i + 1]), encode(src[i + 2])]));
        }}
    }
    img.save(&out_path)?;
    println!("wrote {out_path}  (left = ours, right = {})", d.name);
    Ok(())
}

//! Pictures for two review pages (#489 Clarity strength, #856 heat-map look). Reads raws only; writes JPEG/PNG files and prints numbers.
//!
//!   pages_probe clarity <outdir> <tag> <raw> [<raw> ...]   each raw at fit view (EDGE px) with Clarity 0 and +100 -> <stem>_neutral.jpg, <stem>_<tag>.jpg; prints dE76 and the luma spread change against Clarity 0
//!   pages_probe heat <outdir> <raw> [<raw> ...]            each raw neutral -> <stem>_neutral.jpg and <stem>_detail.png (the Auto Texture detail weight, `sharp_map`, 0..255)
//! "Gain" for the Clarity pages is CLARITY_GAIN in pipeline_common.wgsl, edited in a scratch copy for the 2x and 3x builds (the tag names it); never committed.
use storylight_pipeline::auto_texture::sharp_map;
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 900;

fn stem(p: &std::path::Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn luma(rgb: &[u8]) -> Vec<f32> {
    rgb.chunks_exact(3).map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32).collect()
}

fn mean_de(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() / 3;
    let mut sum = 0.0f64;
    for i in 0..n {
        let x = srgb8_to_lab(a[i * 3], a[i * 3 + 1], a[i * 3 + 2]);
        let y = srgb8_to_lab(b[i * 3], b[i * 3 + 1], b[i * 3 + 2]);
        sum += (((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)) as f64).sqrt();
    }
    (sum / n as f64) as f32
}

fn spread(rgb: &[u8]) -> f32 {
    let mut ys = luma(rgb);
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f32| ys[((ys.len() - 1) as f32 * q) as usize];
    at(0.95) - at(0.05)
}

fn main() -> anyhow::Result<()> {
    let mut a = std::env::args().skip(1);
    let mode = a.next().expect("usage: pages_probe clarity|heat <outdir> ...");
    let out = std::path::PathBuf::from(a.next().expect("outdir"));
    std::fs::create_dir_all(&out)?;
    let tag = if mode == "clarity" { a.next().expect("tag") } else { String::new() };
    let raws: Vec<std::path::PathBuf> = a.map(std::path::PathBuf::from).collect();
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    for raw in &raws {
        let decoded = Viewport::decode_raw(raw, None, &CancelFlag::default(), true)?;
        vp.load_decoded(&decoded)?;
        vp.params = PipelineParams::default();
        let base = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (base.w, base.h);
        let name = stem(raw);
        let save = |rgb: &[u8], file: String| -> anyhow::Result<()> {
            image::RgbImage::from_raw(w, h, rgb.to_vec()).ok_or_else(|| anyhow::anyhow!("bad size"))?.save(out.join(file))?;
            Ok(())
        };
        match mode.as_str() {
            "clarity" => {
                save(&base.rgb, format!("{name}_neutral.jpg"))?;
                let mut p = PipelineParams::default();
                p.clarity = 1.0;
                vp.params = p;
                let img = vp.export_fit_rgb8(EDGE)?;
                save(&img.rgb, format!("{name}_{tag}.jpg"))?;
                println!("{name}\t{tag}\t{w}x{h}\tdE\t{:.2}\tspread\t{:+.1}", mean_de(&img.rgb, &base.rgb), spread(&img.rgb) - spread(&base.rgb));
            }
            "heat" => {
                save(&base.rgb, format!("{name}_neutral.jpg"))?;
                let cell = ((24.0 * w as f32 / 1500.0).round() as usize).max(8);
                let m = sharp_map(&luma(&base.rgb), w as usize, h as usize, cell);
                let g: Vec<u8> = m.iter().map(|v| (v * 255.0).round() as u8).collect();
                image::GrayImage::from_raw(w, h, g).ok_or_else(|| anyhow::anyhow!("bad size"))?.save(out.join(format!("{name}_detail.png")))?;
                println!("{name}\t{w}x{h}\tcell {cell}\tshare over 0.6: {:.2}", storylight_pipeline::auto_texture::sharp_share(&m));
            }
            other => anyhow::bail!("unknown mode {other}"),
        }
    }
    Ok(())
}

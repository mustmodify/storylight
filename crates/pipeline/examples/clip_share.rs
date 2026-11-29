//! #1020 E (measurement only, not for main): per raw, the share of the working image's pixels that the Develop histogram puts in the top bucket
//! (the graded, encoded value >= 255/256) in R, G, B and luma, with the default edit. Beside the gap table of lamp_pair, to choose the "can clip" test.
//! Usage (through build.ps1): run --release -p storylight-pipeline --example clip_share -- <raw>...

use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(1600, 1600, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tshare_r\tshare_g\tshare_b\tshare_luma\tshare_max_rgb\ttotal");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        let _ = vp.export_fit_rgb8(256)?; // draws once so the params and the working image are in place
        let mut h = None;
        for _ in 0..200 {
            match vp.histogram() {
                Ok(x) => {
                    h = Some(x);
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        let h = h.ok_or_else(|| anyhow::anyhow!("no histogram"))?;
        let total: u64 = h.luma.iter().map(|&v| v as u64).sum();
        let s = |a: &[u32; 256]| a[255] as f64 / total.max(1) as f64;
        let (r, g, b, l) = (s(&h.r), s(&h.g), s(&h.b), s(&h.luma));
        println!("{name}\t{r:.5}\t{g:.5}\t{b:.5}\t{l:.5}\t{:.5}\t{total}", r.max(g).max(b));
    }
    Ok(())
}

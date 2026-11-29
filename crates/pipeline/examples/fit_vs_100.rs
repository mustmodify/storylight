//! #1020 (measurement only, not for main): why is the fit picture 2-4% brighter than the 100% render of a dark frame?
//!
//! The same raw, default parameters, drawn as the fit picture (one pass, `export_fit_rgb8`) and at full size (`export_rgb8`), each with MHC
//! and RCD. NO resampling is used to compare them: each picture is cut into the same 32 x 32 grid of cells (by fraction of the frame) and
//! every cell is summed twice, as the 8-bit values the screen shows (`enc`) and as light (`lin`, the sRGB curve undone). Cells are binned
//! by the fit picture's cell brightness, so the table says whether the gap grows with darkness, and whether it is a gap in light or only in
//! the encoded numbers (averaging encoded values of a high-contrast cell is darker than averaging its light).
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example fit_vs_100 -- <raw>...

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport};

const FIT: u32 = 1600;
const G: usize = 32;
/// Cell brightness bins on the fit picture (encoded luma, 0-255).
const BINS: [(f64, f64); 5] = [(0.0, 8.0), (8.0, 24.0), (24.0, 64.0), (64.0, 128.0), (128.0, 256.0)];

fn lin(v: u8) -> f64 {
    let c = v as f64 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn enc(l: f64) -> f64 {
    let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    c * 255.0
}

/// Per cell: (sum of encoded G channel... no: of luma, sum of linear luma, pixel count).
fn cells(rgb: &[u8], w: usize, h: usize) -> Vec<(f64, f64, f64)> {
    let mut out = vec![(0.0, 0.0, 0.0); G * G];
    for y in 0..h {
        let cy = y * G / h;
        for x in 0..w {
            let p = &rgb[(y * w + x) * 3..][..3];
            let e = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
            let l = 0.2126 * lin(p[0]) + 0.7152 * lin(p[1]) + 0.0722 * lin(p[2]);
            let c = &mut out[cy * G + x * G / w];
            c.0 += e;
            c.1 += l;
            c.2 += 1.0;
        }
    }
    out
}

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(FIT, FIT, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tdemosaic\tbin_enc_luma\tcells\tfit_enc\tfull_enc\tenc_ratio\tfit_light\tfull_light\tlight_ratio\twhole_fit_enc\twhole_full_enc\twhole_fit_light\twhole_full_light");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let mut d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        if std::env::var("NOTONE").is_ok() {
            d.set_base_look(false); // no default look: scene-linear straight to the sRGB encode
        }
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        if let Ok(ev) = std::env::var("EV") {
            vp.params.exposure_ev = ev.parse().unwrap_or(0.0); // darken both renders so nothing clips
        }
        for (label, m) in [("mhc", DemosaicMethod::Mhc), ("rcd", DemosaicMethod::Rcd)] {
            vp.demosaic_method = m;
            let fit = vp.export_fit_rgb8(FIT)?;
            let fc = cells(&fit.rgb, fit.w as usize, fit.h as usize);
            let full = vp.export_rgb8(2048, storylight_pipeline::EXPORT_TILE_MARGIN, &mut |_, _| true)?;
            let uc = cells(&full.rgb, full.w as usize, full.h as usize);
            if std::env::var("SWEEP").is_ok() {
                // the fit picture at growing sizes: where does it meet the full-size render? (bright cells = fit-size cell luma >= 128)
                let bright: Vec<usize> = (0..G * G).filter(|&i| fc[i].0 / fc[i].2 >= 128.0).collect();
                let (mut u_light, mut u_n) = (0.0f64, 0.0f64);
                for &i in &bright {
                    u_light += uc[i].1 / uc[i].2;
                    u_n += 1.0;
                }
                for long in [400u32, 800, 1600, 3200, 5000] {
                    let f = vp.export_fit_rgb8(long)?;
                    let c = cells(&f.rgb, f.w as usize, f.h as usize);
                    let (mut l, mut all) = (0.0, 0.0);
                    for &i in &bright {
                        l += c[i].1 / c[i].2;
                    }
                    for i in 0..G * G {
                        all += c[i].1 / c[i].2;
                    }
                    let whole_u: f64 = (0..G * G).map(|i| uc[i].1 / uc[i].2).sum();
                    println!("SWEEP\t{name}\t{label}\t{long}\t{}x{}\tbright_cells={}\tlight_vs_full_bright={:.4}\tlight_vs_full_whole={:.4}", f.w, f.h, bright.len(), (l / bright.len().max(1) as f64) / (u_light / u_n.max(1.0)), all / whole_u);
                }
                continue;
            }
            let (mut wfe, mut wue, mut wfl, mut wul, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for i in 0..G * G {
                wfe += fc[i].0 / fc[i].2;
                wue += uc[i].0 / uc[i].2;
                wfl += fc[i].1 / fc[i].2;
                wul += uc[i].1 / uc[i].2;
                n += 1.0;
            }
            for (lo, hi) in BINS {
                let (mut a, mut b, mut c2, mut d2, mut k) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for i in 0..G * G {
                    let fe = fc[i].0 / fc[i].2;
                    if fe >= lo && fe < hi {
                        a += fe;
                        b += uc[i].0 / uc[i].2;
                        c2 += fc[i].1 / fc[i].2;
                        d2 += uc[i].1 / uc[i].2;
                        k += 1.0;
                    }
                }
                if k == 0.0 {
                    continue;
                }
                println!(
                    "{name}\t{label}\t{lo}-{hi}\t{k}\t{:.2}\t{:.2}\t{:.4}\t{:.5}\t{:.5}\t{:.4}\t{:.2}\t{:.2}\t{:.5}\t{:.5}",
                    a / k, b / k, b / a, c2 / k, d2 / k, d2 / c2, wfe / n, wue / n, wfl / n, wul / n
                );
            }
            let _ = enc(0.5);
        }
    }
    Ok(())
}

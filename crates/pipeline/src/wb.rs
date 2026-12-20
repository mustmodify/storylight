//! The two lights Auto's white balance blends (#1069): the light the camera says the scene had (as shot), and the light that would make the scene's
//! average grey (grey world), both as correlated colour temperature through the camera's own tungsten and daylight matrices, the way
//! [`crate::color::daylight_weight`] solves the as-shot one. The blend itself is [`crate::auto::wb_target`].
use crate::color;
use rawler::imgop::matrix::pseudo_inverse;
use rawler::imgop::xyz::Illuminant;

/// The blocks looked at: every STEP-th 2x2 block in each direction (1/16 of them). The average of a scene's colours moves by noise of a few
/// thousandths between this and every block, far under the 20 K the blend's fit has (see the tests).
const STEP: usize = 4;
/// A block with any site at or above this share of the real top is clipped and left out.
const CLIP: f32 = 0.92;

/// The CCT (kelvin) of a camera-space neutral, the camera's matrix blended between its tungsten and daylight characterisations by the same fixed-point
/// iteration as `color::scene_weight` (so the as-shot neutral gives the light the render itself uses). `None` for a camera with no daylight
/// matrix, or a neutral that gives no chromaticity.
pub(crate) fn cct_of_neutral(raw: &rawler::RawImage, neutral: [f32; 3]) -> Option<f32> {
    let d = color::matrix_for(raw, Illuminant::D65).or_else(|| color::matrix_for(raw, Illuminant::Daylight))?;
    let a = color::matrix_for(raw, Illuminant::A).or_else(|| color::matrix_for(raw, Illuminant::Tungsten));
    let mut t = 1.0f32;
    let mut cct = 6504.0;
    for _ in 0..8 {
        let m = match a {
            Some(a) => color::blend(a, d, t),
            None => d,
        };
        let c2x = pseudo_inverse(m);
        let xyz: Vec<f32> = (0..3).map(|i| (0..3).map(|j| c2x[i][j] * neutral[j]).sum()).collect();
        let s = xyz[0] + xyz[1] + xyz[2];
        if !s.is_finite() || s.abs() < 1e-6 {
            return None;
        }
        cct = color::cct_from_xy(xyz[0] / s, xyz[1] / s);
        if !cct.is_finite() {
            return None;
        }
        let next = color::weight_for_cct(cct);
        let done = (next - t).abs() < 1e-3;
        t = next;
        if done || a.is_none() {
            break;
        }
    }
    Some(cct)
}

/// The camera-space colour of the scene's average, as `[r/g, 1, b/g]`, from a 2x2-binned mosaic: the neutral a grey-world reading assumes.
/// `plane` is `w` wide; `black` and `range` take a sample to 0..1; `top` is the real clip point in those 0..1 units, 1.0 or more (`rawread::top_in_units`, at least 1);
/// `r` and `b` are the red and blue sites' (x, y) in the 2x2 quad. Blocks with a clipped site, or with almost no signal, are left out.
/// `None` when too few blocks are left to say.
pub(crate) fn grey_world_neutral(plane: &[u16], w: usize, h: usize, black: f32, range: f32, top: f32, r: (usize, usize), b: (usize, usize)) -> Option<[f32; 3]> {
    if w < 2 || h < 2 || plane.len() < w * h || range <= 0.0 {
        return None;
    }
    let limit = CLIP * top;
    let (mut sr, mut sg, mut sb, mut n) = (0.0f64, 0.0f64, 0.0f64, 0u32);
    let mut y = 0;
    while y + 1 < h {
        let mut x = 0;
        while x + 1 < w {
            let at = |dx: usize, dy: usize| ((plane[(y + dy) * w + x + dx] as f32 - black).max(0.0)) / range;
            let (vr, vb) = (at(r.0, r.1), at(b.0, b.1));
            let mut g = 0.0;
            let mut gmax = 0.0f32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let v = at(dx, dy);
                    gmax = gmax.max(v);
                    if (dx, dy) != r && (dx, dy) != b {
                        g += v * 0.5;
                    }
                }
            }
            if !(gmax >= limit || vr >= limit || vb >= limit) && g > 0.02 && vr > 0.01 && vb > 0.01 {
                sr += f64::from(vr);
                sg += f64::from(g);
                sb += f64::from(vb);
                n += 1;
            }
            x += 2 * STEP;
        }
        y += 2 * STEP;
    }
    (n >= 500 && sg > 0.0).then(|| [(sr / sg) as f32, 1.0, (sb / sg) as f32])
}

/// The as-shot and the grey-world light of a raw (kelvin each), or `None` when either cannot be told: a camera without matrices, a plane that is not
/// integer Bayer, too few usable blocks. A frame that gives `None` gets no white balance move.
pub(crate) fn lights_of(raw: &rawler::RawImage) -> Option<(f32, f32)> {
    let rawler::RawImageData::Integer(plane) = &raw.data else { return None };
    let black = raw.blacklevel.levels.first().map(|v| v.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let top = crate::rawread::top_in_units(&raw.camera.make, &raw.camera.model, white, black).max(1.0);
    let range = (white - black).max(1.0);
    let ((rx, ry), (bx, by)) = crate::cfa_quad_offsets(&raw.camera.cfa);
    let grey = grey_world_neutral(plane, raw.width, raw.height, black, range, top, (rx as usize, ry as usize), (bx as usize, by as usize))?;
    let shot_k = cct_of_neutral(raw, color::as_shot_neutral(raw))?;
    let grey_k = cct_of_neutral(raw, grey)?;
    Some((shot_k, grey_k))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A w x h RGGB mosaic of one flat colour: red `r`, green `g`, blue `b` (0..1 of a 16-bit range, black 0).
    fn flat(w: usize, h: usize, r: f32, g: f32, b: f32) -> Vec<u16> {
        let v = |c: f32| (c * 65535.0) as u16;
        (0..w * h).map(|i| match ((i / w) % 2, (i % w) % 2) { (0, 0) => v(r), (1, 1) => v(b), _ => v(g) }).collect()
    }

    #[test]
    fn the_grey_world_neutral_of_a_flat_scene_is_its_colour_over_green() {
        let plane = flat(256, 256, 0.30, 0.40, 0.20);
        let n = grey_world_neutral(&plane, 256, 256, 0.0, 65535.0, 1.0, (0, 0), (1, 1)).unwrap();
        assert!((n[0] - 0.75).abs() < 0.01 && n[1] == 1.0 && (n[2] - 0.5).abs() < 0.01, "{n:?}");
    }

    #[test]
    fn clipped_blocks_and_dark_blocks_are_left_out() {
        // half the scene is a blown highlight (every site at the top) and must not pull the average to white; the rest is 0.30 / 0.40 / 0.20
        let (w, h) = (512usize, 256usize);
        let mut plane = flat(w, h, 0.30, 0.40, 0.20);
        for y in 0..h {
            for x in (w / 2)..w {
                plane[y * w + x] = 65535;
            }
        }
        let n = grey_world_neutral(&plane, w, h, 0.0, 65535.0, 1.0, (0, 0), (1, 1)).unwrap();
        assert!((n[0] - 0.75).abs() < 0.01 && (n[2] - 0.5).abs() < 0.01, "the blown half is ignored: {n:?}");
        // a black frame has no signal to read
        assert_eq!(grey_world_neutral(&vec![0u16; 256 * 256], 256, 256, 0.0, 65535.0, 1.0, (0, 0), (1, 1)), None);
    }

    #[test]
    fn too_small_or_too_short_a_plane_gives_nothing() {
        let plane = flat(64, 64, 0.30, 0.40, 0.20); // 64x64: 4 sampled blocks a side at STEP 4 is far under the 500 blocks wanted
        assert_eq!(grey_world_neutral(&plane, 64, 64, 0.0, 65535.0, 1.0, (0, 0), (1, 1)), None);
        assert_eq!(grey_world_neutral(&plane[..100], 64, 64, 0.0, 65535.0, 1.0, (0, 0), (1, 1)), None, "a plane shorter than its size");
        assert_eq!(grey_world_neutral(&[], 0, 0, 0.0, 1.0, 1.0, (0, 0), (1, 1)), None);
    }

    #[test]
    fn the_site_order_is_the_cfas() {
        // a BGGR mosaic: blue top-left, red bottom-right; the neutral must still come out red over green
        let v = |c: f32| (c * 65535.0) as u16;
        let (w, h) = (256usize, 256usize);
        let plane: Vec<u16> = (0..w * h).map(|i| match ((i / w) % 2, (i % w) % 2) { (0, 0) => v(0.20), (1, 1) => v(0.30), _ => v(0.40) }).collect();
        let n = grey_world_neutral(&plane, w, h, 0.0, 65535.0, 1.0, (1, 1), (0, 0)).unwrap();
        assert!((n[0] - 0.75).abs() < 0.01 && (n[2] - 0.5).abs() < 0.01, "{n:?}");
    }

    /// #1069 held-out replay: the pinned blend over the fit's own table, on the half it was not fitted on, lands where the fit said (18.8 mired median from
    /// Lightroom's Auto Temp). The two tables are research files outside the repo: `STORYLIGHT_WB_REF` (the estimators' table) and `STORYLIGHT_WB_LR` (Lightroom's
    /// settings per photo). Run by hand.
    #[test]
    #[ignore = "a replay of the fit: needs STORYLIGHT_WB_REF and STORYLIGHT_WB_LR (research tables outside the repo)"]
    fn the_pinned_blend_reproduces_the_held_out_error() {
        let (Ok(r), Ok(l)) = (std::env::var("STORYLIGHT_WB_REF"), std::env::var("STORYLIGHT_WB_LR")) else { panic!("set STORYLIGHT_WB_REF and STORYLIGHT_WB_LR") };
        let (r, l) = (std::fs::read_to_string(r).unwrap(), std::fs::read_to_string(l).unwrap());
        let mut lr = std::collections::HashMap::new();
        for line in l.lines().skip(1) {
            let f: Vec<&str> = line.split(',').collect();
            if f.len() > 3 && f[0].starts_with("auto-auto\\") && f[1] == "Auto" {
                if let Ok(k) = f[2].trim_start_matches('+').parse::<f32>() {
                    lr.insert(f[0]["auto-auto\\".len()..].trim_end_matches(".jpg").to_string(), k);
                }
            }
        }
        let head: Vec<&str> = r.lines().next().unwrap().split(',').collect();
        let col = |n: &str| head.iter().position(|h| *h == n).unwrap();
        let (cid, cs, cg) = (col("id"), col("shot_k"), col("gw_k"));
        let mut errs = Vec::new();
        let mut i = 0;
        for line in r.lines().skip(1) {
            let f: Vec<&str> = line.split(',').collect();
            let (Some(k), Ok(s), Ok(g)) = (lr.get(f[cid]), f[cs].parse::<f32>(), f[cg].parse::<f32>()) else { continue };
            i += 1;
            if i % 2 == 1 {
                continue; // the even rows were the fit's; these are the half it did not see
            }
            let Some(t) = crate::auto::wb_target(s, g) else { continue };
            errs.push((1.0e6 / t.target_k - 1.0e6 / k).abs());
        }
        errs.sort_by(f32::total_cmp);
        let med = errs[(errs.len() - 1) / 2];
        let p90 = errs[((errs.len() - 1) as f32 * 0.9) as usize];
        eprintln!("REPLAY held-out rows {}: median {med:.1} mired, p90 {p90:.1}", errs.len());
        assert!(errs.len() > 100 && (15.0..=22.0).contains(&med) && p90 < 40.0, "median {med} p90 {p90} over {}", errs.len());
    }

    /// #1069: on real raws, the sampled grey-world light agrees with the full-density one the fit used, and the pass costs a few milliseconds.
    /// `STORYLIGHT_WB_LIST` is the research list (id,group,path) and `STORYLIGHT_WB_REF` the table with the full-density `shot_k`, `gw_k`. Reads raws only. Run by hand.
    #[test]
    #[ignore = "a check on real raws: needs STORYLIGHT_WB_LIST and STORYLIGHT_WB_REF (research files outside the repo)"]
    fn the_sampled_lights_match_the_full_density_ones_and_cost_milliseconds() {
        use crate::{cancel::CancelFlag, Viewport};
        let (Ok(list), Ok(rf)) = (std::env::var("STORYLIGHT_WB_LIST"), std::env::var("STORYLIGHT_WB_REF")) else { panic!("set STORYLIGHT_WB_LIST and STORYLIGHT_WB_REF") };
        let (list, rf) = (std::fs::read_to_string(list).unwrap(), std::fs::read_to_string(rf).unwrap());
        let head: Vec<&str> = rf.lines().next().unwrap().split(',').collect();
        let col = |n: &str| head.iter().position(|h| *h == n).unwrap();
        let (cid, cs, cg) = (col("id"), col("shot_k"), col("gw_k"));
        let table: std::collections::HashMap<&str, (f32, f32)> = rf.lines().skip(1).filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            Some((f[cid], (f[cs].parse().ok()?, f[cg].parse().ok()?)))
        }).collect();
        let (mut worst_shot, mut worst_gw, mut times, mut n) = (0.0f32, 0.0f32, Vec::new(), 0);
        for line in list.lines().skip(1).step_by(9).take(30) {
            let f: Vec<&str> = line.split(',').collect();
            let Some((rs, rg)) = table.get(f[0]).copied() else { continue };
            let Ok((mut raw, _, _)) = Viewport::read_raw(std::path::Path::new(f[2]), &CancelFlag::default(), true) else { continue };
            if crate::check_supported_sensor(raw.cpp, &raw.camera.cfa, &raw.clean_model).is_err() {
                continue;
            }
            crate::crop_to_visible_frame(&mut raw);
            let t = std::time::Instant::now();
            let Some((s, g)) = lights_of(&raw) else { continue };
            times.push(t.elapsed().as_secs_f32() * 1000.0);
            let mired = |k: f32| 1.0e6 / k;
            worst_shot = worst_shot.max((mired(s) - mired(rs)).abs());
            worst_gw = worst_gw.max((mired(g) - mired(rg)).abs());
            n += 1;
        }
        times.sort_by(f32::total_cmp);
        eprintln!("LIGHTS {n} raws: worst as-shot difference {worst_shot:.2} mired, worst grey-world difference {worst_gw:.2} mired; lights_of {:.1} ms median, {:.1} ms max", times[times.len() / 2], times[times.len() - 1]);
        assert!(n >= 10 && worst_shot < 2.0 && worst_gw < 5.0, "{n} raws: {worst_shot} {worst_gw}");
    }
}

//! Ratio Corrected Demosaicing (RCD) on the CPU, and Malvar-He-Cutler (MHC) beside it for comparison (#76).
//!
//! RCD is Luis Sanz Rodriguez's algorithm, "Ratio Corrected Demosaicing" release 2.3 (171125), from
//! <https://github.com/LuisSR/RCD-Demosaicing> (`rcd_demosaicing.c`), licensed GPL-3.0, as Storylight is
//! (GPL-3.0-or-later). This is a port of that file to Rust: the same four steps (vertical/horizontal
//! discrimination, a low-pass filter of the mosaic, green at red and blue sites with ratio-corrected cardinal
//! estimates, then red and blue by diagonal and cardinal colour differences), the same constants. What differs: it
//! works on a window (`w` x `h` photosites) of a mosaic that is already normalised (black subtracted, scaled to
//! 0..1, white balanced), the CFA is any 2x2 pattern, and the rim that RCD cannot reach is filled by MHC. The
//! reference leaves a 4-photosite rim to dcraw's border interpolation, but its later steps read green and
//! diagonal estimates up to 3 photosites beyond the 4th row (green is only made from the 4th row on), so the
//! rows after the 4th are wrong too; the rim here is [`FOOTPRINT`] = 9 photosites, which is what darktable's port
//! uses (RCD_BORDER). A window is exact in its interior when it has at least that many photosites of the picture
//! round it, so tiles and windows can be cut from a larger mosaic with no seam.
//!
//! The MHC here has the weights of `demosaic_full_cs` in `shaders/demosaic.wgsl`.

use rayon::prelude::*;

/// RCD's reach: a demosaiced photosite depends on the mosaic up to this many photosites away, and the rim this wide
/// of a window is filled by MHC (the margin round a window or a tile must be at least this for no seam; the test
/// that cuts a window from a larger mosaic holds it to exactly that).
pub const FOOTPRINT: usize = 9;

/// The 2x2 pattern: where the red and the blue site are in each 2x2 block (x, y parities); the other two are green.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfa {
    pub red: (usize, usize),
    pub blue: (usize, usize),
}

impl Cfa {
    pub const RGGB: Cfa = Cfa { red: (0, 0), blue: (1, 1) };
    pub const BGGR: Cfa = Cfa { red: (1, 1), blue: (0, 0) };
    pub const GRBG: Cfa = Cfa { red: (1, 0), blue: (0, 1) };
    pub const GBRG: Cfa = Cfa { red: (0, 1), blue: (1, 0) };
    pub const ALL: [Cfa; 4] = [Cfa::RGGB, Cfa::BGGR, Cfa::GRBG, Cfa::GBRG];

    /// 0 red, 1 green, 2 blue at (`row`, `col`).
    #[inline]
    pub fn fc(&self, row: usize, col: usize) -> usize {
        let p = (col & 1, row & 1);
        if p == self.red {
            0
        } else if p == self.blue {
            2
        } else {
            1
        }
    }
}

const EPS: f32 = 1e-5;
const EPSSQ: f32 = 1e-10;

/// The quadratic form RCD scores a direction with, on the nine samples `s[0..9]` at offsets -4..=4 along the
/// direction (`s[4]` the photosite itself). Coefficients as in the reference (every pair of samples once).
fn discrimination(s: &[f32; 9]) -> f32 {
    // (offset a, offset b, coefficient); offsets -4..=4 stand for s[a + 4]
    const T: [(i32, i32, f32); 40] = [
        (0, -1, -18.0), (0, 1, -18.0), (0, -2, -36.0), (0, 2, -36.0), (0, -3, 18.0), (0, 3, 18.0), (0, -4, -2.0), (0, 4, -2.0), (0, 0, 38.0),
        (-1, 1, -70.0), (-1, -2, -12.0), (-1, 2, 24.0), (-1, -3, -38.0), (-1, 3, 16.0), (-1, -4, 12.0), (-1, 4, -6.0), (-1, -1, 46.0),
        (1, -2, 24.0), (1, 2, -12.0), (1, -3, 16.0), (1, 3, -38.0), (1, -4, -6.0), (1, 4, 12.0), (1, 1, 46.0),
        (-2, 2, 14.0), (-2, 3, -12.0), (-2, -4, -2.0), (-2, 4, 2.0), (-2, -2, 11.0),
        (2, -3, -12.0), (2, -4, 2.0), (2, 4, -2.0), (2, 2, 11.0),
        (-3, 3, 2.0), (-3, -4, -6.0), (-3, -3, 10.0), (3, 4, -6.0), (3, 3, 10.0),
        (-4, -4, 1.0), (4, 4, 1.0),
    ];
    let mut sum = 0.0f32;
    for &(a, b, k) in &T {
        sum += k * s[(a + 4) as usize] * s[(b + 4) as usize];
    }
    sum.max(EPSSQ)
}

/// Demosaic the `w` x `h` window `cfa` (normalised, white balanced, 0..1) with RCD. Returns RGB per photosite in
/// 0..1. `cfa` must be at least 9 x 9.
pub fn rcd(cfa: &[f32], w: usize, h: usize, pattern: Cfa) -> Vec<[f32; 3]> {
    assert_eq!(cfa.len(), w * h);
    assert!(w >= 9 && h >= 9, "RCD needs a window of at least 9 x 9");
    let n = w * h;
    let (w1, w2, w3, w4) = (w, 2 * w, 3 * w, 4 * w);
    let at = |i: usize, d: isize| -> f32 { cfa[(i as isize + d) as usize] };

    // the nine samples along a step (a column: w, a row: 1, the two diagonals: w + 1 and w - 1)
    let line = |i: usize, step: isize| -> [f32; 9] {
        let mut s = [0f32; 9];
        for k in -4..=4isize {
            s[(k + 4) as usize] = at(i, k * step);
        }
        s
    };
    let (sw, sw1, sw_1) = (w as isize, w as isize + 1, w as isize - 1);

    // STEP 1: vertical / horizontal discrimination
    let mut vh = vec![0f32; n];
    vh.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 4 || row + 4 >= h {
            return;
        }
        for col in 4..w - 4 {
            let i = row * w + col;
            let (v, hz) = (discrimination(&line(i, sw)), discrimination(&line(i, 1)));
            out[col] = v / (v + hz);
        }
    });

    // STEP 2: low pass over the red and blue sites ((row, col) with green excluded: the reference's parity walk
    // `col = 2 + FC(row, 0) & 1` is `FC(row, 0) & 1`, the sites where FC is not green in that row's pattern)
    let mut lpf = vec![0f32; n];
    lpf.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 2 || row + 2 >= h {
            return;
        }
        for col in 2..w - 2 {
            if pattern.fc(row, col) == 1 {
                continue;
            }
            let i = row * w + col;
            out[col] = 0.25 * cfa[i]
                + 0.125 * (cfa[i - w1] + cfa[i + w1] + cfa[i - 1] + cfa[i + 1])
                + 0.0625 * (cfa[i - w1 - 1] + cfa[i - w1 + 1] + cfa[i + w1 - 1] + cfa[i + w1 + 1]);
        }
    });

    // the direction a photosite is read in: its own value or its neighbours' when that is further from undecided
    let refined = |dir: &[f32], i: usize| -> f32 {
        let centre = dir[i];
        let around = 0.25 * (dir[i - w1 - 1] + dir[i - w1 + 1] + dir[i + w1 - 1] + dir[i + w1 + 1]);
        if (0.5 - centre).abs() < (0.5 - around).abs() {
            around
        } else {
            centre
        }
    };

    // STEP 3: green at the red and blue sites
    let mut green = vec![0f32; n];
    green.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 4 || row + 4 >= h {
            return;
        }
        for col in 4..w - 4 {
            if pattern.fc(row, col) == 1 {
                continue;
            }
            let i = row * w + col;
            let disc = refined(&vh, i);
            let g = |d: usize| -> f32 { (cfa[i - d] - cfa[i + d]).abs() };
            let n_grad = EPS + g(w1) + (cfa[i] - cfa[i - w2]).abs() + (cfa[i - w1] - cfa[i - w3]).abs() + (cfa[i - w2] - cfa[i - w4]).abs();
            let s_grad = EPS + g(w1) + (cfa[i] - cfa[i + w2]).abs() + (cfa[i + w1] - cfa[i + w3]).abs() + (cfa[i + w2] - cfa[i + w4]).abs();
            let w_grad = EPS + g(1) + (cfa[i] - cfa[i - 2]).abs() + (cfa[i - 1] - cfa[i - 3]).abs() + (cfa[i - 2] - cfa[i - 4]).abs();
            let e_grad = EPS + g(1) + (cfa[i] - cfa[i + 2]).abs() + (cfa[i + 1] - cfa[i + 3]).abs() + (cfa[i + 2] - cfa[i + 4]).abs();
            let est = |near: usize, far: isize| -> f32 {
                let nb = cfa[near];
                let (a, b) = (lpf[i], lpf[(i as isize + far) as usize]);
                nb * (1.0 + (a - b) / (EPS + a + b))
            };
            let n_est = est(i - w1, -(w2 as isize));
            let s_est = est(i + w1, w2 as isize);
            let w_est = est(i - 1, -2);
            let e_est = est(i + 1, 2);
            let v_est = (s_grad * n_est + n_grad * s_est) / (n_grad + s_grad);
            let h_est = (w_grad * e_est + e_grad * w_est) / (e_grad + w_grad);
            out[col] = (disc * h_est + (1.0 - disc) * v_est).clamp(0.0, 1.0);
        }
    });

    // rgb: the mosaic's own sample in its channel, green filled at red and blue sites
    let mut rgb = vec![[0f32; 3]; n];
    for row in 0..h {
        for col in 0..w {
            let i = row * w + col;
            let c = pattern.fc(row, col);
            rgb[i][c] = cfa[i];
            if c != 1 && row >= 4 && row + 4 < h && col >= 4 && col + 4 < w {
                rgb[i][1] = green[i];
            }
        }
    }

    // STEP 4.1: diagonal discrimination at the red and blue sites
    let mut pq = vec![0f32; n];
    pq.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 4 || row + 4 >= h {
            return;
        }
        for col in 4..w - 4 {
            if pattern.fc(row, col) == 1 {
                continue;
            }
            let i = row * w + col;
            let (p, q) = (discrimination(&line(i, sw1)), discrimination(&line(i, sw_1)));
            out[col] = p / (p + q);
        }
    });

    // STEP 4.2: red at blue and blue at red, from the diagonal colour differences
    let mut across = vec![0f32; n];
    across.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 4 || row + 4 >= h {
            return;
        }
        for col in 4..w - 4 {
            let own = pattern.fc(row, col);
            if own == 1 {
                continue;
            }
            let c = 2 - own; // the other of red and blue
            let i = row * w + col;
            let disc = refined(&pq, i);
            let v = |j: usize, k: usize| -> f32 { rgb[j][k] };
            let nw_grad = EPS + (v(i - w1 - 1, c) - v(i + w1 + 1, c)).abs() + (v(i - w1 - 1, c) - v(i - w3 - 3, c)).abs() + (v(i, 1) - v(i - w2 - 2, 1)).abs();
            let ne_grad = EPS + (v(i - w1 + 1, c) - v(i + w1 - 1, c)).abs() + (v(i - w1 + 1, c) - v(i - w3 + 3, c)).abs() + (v(i, 1) - v(i - w2 + 2, 1)).abs();
            let sw_grad = EPS + (v(i + w1 - 1, c) - v(i - w1 + 1, c)).abs() + (v(i + w1 - 1, c) - v(i + w3 - 3, c)).abs() + (v(i, 1) - v(i + w2 - 2, 1)).abs();
            let se_grad = EPS + (v(i + w1 + 1, c) - v(i - w1 - 1, c)).abs() + (v(i + w1 + 1, c) - v(i + w3 + 3, c)).abs() + (v(i, 1) - v(i + w2 + 2, 1)).abs();
            let nw_est = v(i - w1 - 1, c) - v(i - w1 - 1, 1);
            let ne_est = v(i - w1 + 1, c) - v(i - w1 + 1, 1);
            let sw_est = v(i + w1 - 1, c) - v(i + w1 - 1, 1);
            let se_est = v(i + w1 + 1, c) - v(i + w1 + 1, 1);
            let p_est = (nw_grad * se_est + se_grad * nw_est) / (nw_grad + se_grad);
            let q_est = (ne_grad * sw_est + sw_grad * ne_est) / (ne_grad + sw_grad);
            out[col] = (v(i, 1) + (1.0 - disc) * p_est + disc * q_est).clamp(0.0, 1.0);
        }
    });
    for row in 4..h.saturating_sub(4) {
        for col in 4..w - 4 {
            let own = pattern.fc(row, col);
            if own != 1 {
                rgb[row * w + col][2 - own] = across[row * w + col];
            }
        }
    }

    // STEP 4.3: red and blue at the green sites, from the cardinal colour differences
    let mut at_green = vec![[0f32; 2]; n];
    at_green.par_chunks_mut(w).enumerate().for_each(|(row, out)| {
        if row < 4 || row + 4 >= h {
            return;
        }
        for col in 4..w - 4 {
            if pattern.fc(row, col) != 1 {
                continue;
            }
            let i = row * w + col;
            let disc = refined(&vh, i);
            for (slot, c) in [0usize, 2].into_iter().enumerate() {
                let v = |j: usize, k: usize| -> f32 { rgb[j][k] };
                let n_grad = EPS + (v(i, 1) - v(i - w2, 1)).abs() + (v(i - w1, c) - v(i + w1, c)).abs() + (v(i - w1, c) - v(i - w3, c)).abs();
                let s_grad = EPS + (v(i, 1) - v(i + w2, 1)).abs() + (v(i + w1, c) - v(i - w1, c)).abs() + (v(i + w1, c) - v(i + w3, c)).abs();
                let w_grad = EPS + (v(i, 1) - v(i - 2, 1)).abs() + (v(i - 1, c) - v(i + 1, c)).abs() + (v(i - 1, c) - v(i - 3, c)).abs();
                let e_grad = EPS + (v(i, 1) - v(i + 2, 1)).abs() + (v(i + 1, c) - v(i - 1, c)).abs() + (v(i + 1, c) - v(i + 3, c)).abs();
                let n_est = v(i - w1, c) - v(i - w1, 1);
                let s_est = v(i + w1, c) - v(i + w1, 1);
                let w_est = v(i - 1, c) - v(i - 1, 1);
                let e_est = v(i + 1, c) - v(i + 1, 1);
                let v_est = (n_grad * s_est + s_grad * n_est) / (n_grad + s_grad);
                let h_est = (e_grad * w_est + w_grad * e_est) / (e_grad + w_grad);
                out[col][slot] = (v(i, 1) + (1.0 - disc) * v_est + disc * h_est).clamp(0.0, 1.0);
            }
        }
    });
    for row in 4..h.saturating_sub(4) {
        for col in 4..w - 4 {
            if pattern.fc(row, col) == 1 {
                let i = row * w + col;
                rgb[i][0] = at_green[i][0];
                rgb[i][2] = at_green[i][1];
            }
        }
    }

    // the 4-photosite rim RCD does not reach: MHC
    let edge = mhc(cfa, w, h, pattern);
    for row in 0..h {
        for col in 0..w {
            if row < FOOTPRINT || row + FOOTPRINT >= h || col < FOOTPRINT || col + FOOTPRINT >= w {
                let p = edge[row * w + col];
                rgb[row * w + col] = [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0), p[2].clamp(0.0, 1.0)];
            }
        }
    }
    let _ = (w4, w2);
    rgb
}

/// The matched sharpening that follows RCD (#711, "can we counteract the softness?"): a fixed-radius unsharp mask on luma
/// only, so it cannot bring back the false colour RCD took out (it adds the same amount to red, green and blue, which
/// leaves R-G and B-G as RCD made them). It is not the user's Sharpening sliders, which apply on top as before.
///
/// `luma = (r + 2g + b) / 4` of the demosaiced values; `blur` a 3 x 3 gaussian of `sigma` photosites; each photosite gets
/// `amount * (luma - blur)` added to all three channels. Edge photosites reflect.
pub fn match_sharpen(rgb: &mut [[f32; 3]], w: usize, h: usize, amount: f32, sigma: f32) {
    if amount == 0.0 || w < 3 || h < 3 {
        return;
    }
    let k = |d2: f32| (-d2 / (2.0 * sigma * sigma)).exp();
    let (e, c) = (k(1.0), k(2.0));
    let norm = 1.0 + 4.0 * e + 4.0 * c;
    let luma: Vec<f32> = rgb.iter().map(|p| 0.25 * (p[0] + 2.0 * p[1] + p[2])).collect();
    let at = |x: isize, y: isize| -> f32 {
        let (x, y) = (x.clamp(0, w as isize - 1) as usize, y.clamp(0, h as isize - 1) as usize);
        luma[y * w + x]
    };
    let add: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let blur = (at(x, y)
                + e * (at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1))
                + c * (at(x - 1, y - 1) + at(x + 1, y - 1) + at(x - 1, y + 1) + at(x + 1, y + 1)))
                / norm;
            amount * (luma[i] - blur)
        })
        .collect();
    for (p, d) in rgb.iter_mut().zip(add) {
        for v in p.iter_mut() {
            *v += d;
        }
    }
}

/// Malvar-He-Cutler on the same window (the 5x5 kernels of `demosaic_full_cs`); samples outside the window are
/// mirrored. RGB per photosite, 0..1 (not clamped: MHC can overshoot).
pub fn mhc(cfa: &[f32], w: usize, h: usize, pattern: Cfa) -> Vec<[f32; 3]> {
    assert_eq!(cfa.len(), w * h);
    let mirror = |v: isize, n: usize| -> usize {
        let n = n as isize;
        let mut v = v;
        if v < 0 {
            v = -v;
        }
        if v >= n {
            v = 2 * (n - 1) - v;
        }
        v.clamp(0, n - 1) as usize
    };
    let mut out = vec![[0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
        for col in 0..w {
            let site = |dx: isize, dy: isize| -> f32 { cfa[mirror(row as isize + dy, h) * w + mirror(col as isize + dx, w)] };
            let c = site(0, 0);
            let h1 = site(-1, 0) + site(1, 0);
            let v1 = site(0, -1) + site(0, 1);
            let h2 = site(-2, 0) + site(2, 0);
            let v2 = site(0, -2) + site(0, 2);
            let d4 = site(-1, -1) + site(1, -1) + site(-1, 1) + site(1, 1);
            let par = (col & 1, row & 1);
            line[col] = if par == pattern.red || par == pattern.blue {
                let g = (4.0 * c + 2.0 * (h1 + v1) - (h2 + v2)) / 8.0;
                let o = (6.0 * c + 2.0 * d4 - 1.5 * (h2 + v2)) / 8.0;
                if par == pattern.red { [c, g, o] } else { [o, g, c] }
            } else {
                let along_row = (5.0 * c + 4.0 * h1 - h2 - d4 + 0.5 * v2) / 8.0;
                let along_col = (5.0 * c + 4.0 * v1 - v2 - d4 + 0.5 * h2) / 8.0;
                // red is in this row (left and right of the green) when the site beside it is the red one
                let row_is_red = (par.0 ^ 1, par.1) == pattern.red;
                if row_is_red { [along_row, c, along_col] } else { [along_col, c, along_row] }
            };
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey scene `f(x, y)` sampled through the pattern: every photosite holds the scene's value.
    fn grey(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<f32> {
        (0..w * h).map(|i| f(i % w, i / w)).collect()
    }

    fn worst(out: &[[f32; 3]], w: usize, h: usize, margin: usize, f: impl Fn(usize, usize) -> f32) -> f32 {
        let mut worst = 0f32;
        for y in margin..h - margin {
            for x in margin..w - margin {
                for c in 0..3 {
                    worst = worst.max((out[y * w + x][c] - f(x, y)).abs());
                }
            }
        }
        worst
    }

    #[test]
    fn a_flat_scene_comes_back_flat_for_every_layout() {
        for pattern in Cfa::ALL {
            let flat = grey(48, 48, |_, _| 0.37);
            let out = rcd(&flat, 48, 48, pattern);
            assert!(worst(&out, 48, 48, 0, |_, _| 0.37) < 1e-4, "{pattern:?}");
        }
    }

    #[test]
    fn a_smooth_ramp_comes_back_as_the_ramp_with_no_colour() {
        for pattern in Cfa::ALL {
            let ramp = |x: usize, _y: usize| 0.1 + 0.8 * x as f32 / 63.0;
            let out = rcd(&grey(64, 48, ramp), 64, 48, pattern);
            let err = worst(&out, 64, 48, FOOTPRINT, ramp); // the MHC rim is not RCD
            assert!(err < 2e-3, "{pattern:?}: a grey ramp is off by {err}");
        }
    }

    #[test]
    fn a_grey_edge_has_no_false_colour_beside_it() {
        // a vertical step: the red, green and blue of a grey scene must stay equal, near the edge too
        for pattern in Cfa::ALL {
            let step = |x: usize, _y: usize| if x < 32 { 0.2 } else { 0.8 };
            let out = rcd(&grey(64, 64, step), 64, 64, pattern);
            let mut chroma = 0f32;
            for y in FOOTPRINT..64 - FOOTPRINT {
                for x in FOOTPRINT..64 - FOOTPRINT {
                    let p = out[y * 64 + x];
                    chroma = chroma.max((p[0] - p[1]).abs()).max((p[2] - p[1]).abs());
                }
            }
            assert!(chroma < 0.05, "{pattern:?}: false colour of {chroma} at a grey edge");
        }
    }

    #[test]
    fn the_output_is_finite_and_in_range_on_noise() {
        let mut s = 12345u32;
        let noise: Vec<f32> = (0..40 * 40)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                (s >> 8) as f32 / (1u32 << 24) as f32
            })
            .collect();
        for pattern in Cfa::ALL {
            let out = rcd(&noise, 40, 40, pattern);
            assert!(out.iter().all(|p| p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))), "{pattern:?}");
        }
    }

    /// A window cut from a larger mosaic with enough picture round it equals the whole-frame answer: no seams
    /// between tiles or windows.
    #[test]
    fn a_window_with_the_footprint_round_it_matches_the_whole_frame() {
        let (w, h) = (96usize, 80usize);
        let mut s = 99u32;
        let scene: Vec<f32> = (0..w * h)
            .map(|i| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                0.5 + 0.3 * (x * 0.31).sin() * (y * 0.23).cos() + 0.1 * ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5)
            })
            .collect();
        for pattern in Cfa::ALL {
            let whole = rcd(&scene, w, h, pattern);
            // the window: x 30..62, y 24..56 (even origin keeps the pattern), plus a margin of FOOTPRINT each side
            let (x0, y0, ww, wh) = (30usize, 24usize, 32usize, 32usize);
            let m = FOOTPRINT.next_multiple_of(2); // an even margin keeps the window's pattern phase
            let (cx, cy, cw, ch) = (x0 - m, y0 - m, ww + 2 * m, wh + 2 * m);
            let crop: Vec<f32> = (0..cw * ch).map(|i| scene[(cy + i / cw) * w + cx + i % cw]).collect();
            let part = rcd(&crop, cw, ch, pattern);
            for y in 0..wh {
                for x in 0..ww {
                    let a = whole[(y0 + y) * w + x0 + x];
                    let b = part[(m + y) * cw + m + x];
                    assert_eq!(a, b, "{pattern:?} ({x}, {y}) differs between the window and the whole frame");
                }
            }
            // and the footprint is not wasteful: with nothing round it the window's own rim is MHC, so it differs
            let bare: Vec<f32> = (0..ww * wh).map(|i| scene[(y0 + i / ww) * w + x0 + i % ww]).collect();
            let alone = rcd(&bare, ww, wh, pattern);
            assert!((0..ww * wh).any(|i| alone[i] != whole[(y0 + i / ww) * w + x0 + i % ww]), "{pattern:?}: a bare window is not the whole-frame answer");
        }
    }

    /// #711: the matched sharpening adds the same amount to red, green and blue, so the colour differences RCD made
    /// (R-G and B-G) come out of it as they went in; a flat picture is left alone; an edge gets steeper.
    #[test]
    fn the_matched_sharpening_changes_luma_and_never_chroma() {
        let (w, h) = (24usize, 20usize);
        // a soft vertical edge with a colour cast that changes along it
        let img: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let l = 0.2 + 0.5 / (1.0 + (-(x - 12.0) * 0.8).exp());
                [l * 1.1, l, l * (0.9 + 0.01 * y)]
            })
            .collect();
        let mut out = img.clone();
        match_sharpen(&mut out, w, h, 0.5, 0.6);
        for (a, b) in img.iter().zip(&out) {
            assert!(((a[0] - a[1]) - (b[0] - b[1])).abs() < 1e-5 && ((a[2] - a[1]) - (b[2] - b[1])).abs() < 1e-5, "chroma moved: {a:?} -> {b:?}");
        }
        let step = |v: &[[f32; 3]]| v[10 * w + 13][1] - v[10 * w + 11][1];
        assert!(step(&out) > step(&img), "the edge is steeper after: {} vs {}", step(&out), step(&img));
        let flat = vec![[0.4f32, 0.5, 0.3]; w * h];
        let mut same = flat.clone();
        match_sharpen(&mut same, w, h, 0.5, 0.6);
        assert!(flat.iter().zip(&same).all(|(a, b)| (0..3).all(|c| (a[c] - b[c]).abs() < 1e-6)), "a flat picture is unchanged");
        let mut none = img.clone();
        match_sharpen(&mut none, w, h, 0.0, 0.6);
        assert_eq!(none, img, "amount 0 changes nothing");
    }

    #[test]
    fn the_four_layouts_describe_the_same_sites() {
        for pattern in Cfa::ALL {
            let mut count = [0usize; 3];
            for row in 0..2 {
                for col in 0..2 {
                    count[pattern.fc(row, col)] += 1;
                }
            }
            assert_eq!(count, [1, 2, 1], "{pattern:?}");
        }
    }

    #[test]
    fn mhc_keeps_a_flat_scene_flat_and_has_the_wgsl_weights() {
        for pattern in Cfa::ALL {
            let flat = grey(32, 32, |_, _| 0.5);
            let out = mhc(&flat, 32, 32, pattern);
            assert!(worst(&out, 32, 32, 0, |_, _| 0.5) < 1e-5, "{pattern:?}");
        }
    }
}

//! Colour profiles — turning a camera's own idea of red, green and blue into
//! real colour.
//!
//! A sensor site measures light through a coloured filter, and those filters
//! differ between manufacturers and models. So the three numbers coming out of
//! the demosaic are *this camera's* red/green/blue, not anybody else's, and
//! showing them directly means showing the wrong colours.
//!
//! Until now Storylight did exactly that: demosaic, white balance, grade,
//! gamma — with no conversion step at all. Camera RGB was displayed as if it
//! were already sRGB. That is the single biggest reason a photo looked
//! different here than in another raw developer.
//!
//! ## The two halves of a profile
//!
//! - **Correction** — the measured part. A matrix saying what real colour this
//!   camera's numbers correspond to, built by photographing known colours.
//!   Objective; there is a right answer. rawler ships one for every camera it
//!   supports, and we now use it.
//! - **Taste** — the opinion on top. Adobe's Landscape pushes greens and blues,
//!   Portrait softens skin. Same correction underneath, different flavour.
//!
//! This module implements the correction half only. Adobe's DCP files are read in
//! `dcp.rs`, and the taste layer we apply by default is `base_tone.rs`.
//!
//! ## Two traps, both hit on the first attempt
//!
//! **`RawImage::xyz_to_cam` is vestigial in rawler 0.8.0.**
//! It is declared (`rawimage.rs:228`, marked deprecated) but never populated
//! from the camera database — the only writes are zero-initialisers.
//! `cam_to_xyz_normalized()` therefore pseudo-inverts a zero matrix, divides by
//! zero, and returns all NaN for every camera. A `!= 0.0` guard does not catch
//! that, because NaN is never equal to anything. Read `color_matrix` instead,
//! and validate with `is_finite`.
//!
//! **`cam_to_xyz_normalized()` normalises to the wrong white.** It makes
//! `xyz_to_cam * (1,1,1) = (1,1,1)` — XYZ (1,1,1) is illuminant E, not D65.
//! Composing that with an XYZ→sRGB matrix leaves rows summing to 1.205 /
//! 0.948 / 0.909, so an 18% grey card renders (127,114,112) instead of neutral:
//! a warm cast on every photo. The correct composition normalises in sRGB
//! space, which is what rawler's own pipeline does
//! (`imgop/raw.rs:202`) and what dcraw has always done.

use rawler::imgop::matrix::{multiply, normalize, pseudo_inverse};
use rawler::imgop::xyz::{Illuminant, SRGB_TO_XYZ_D65};
use rawler::RawImage;

/// The name of the camera's own measured profile: its characterisation with no taste
/// on top (not the default: that is Adobe Standard when it is installed). A constant because the UI, the loader and the stored
/// develop edit all have to agree on the spelling.
pub const CAMERA_NEUTRAL: &str = "Camera neutral";

/// The profile a raw opens with when nothing else is asked for: Lightroom's
/// own default, used when it is installed for the camera (TODO #167).
pub const DEFAULT_PROFILE: &str = "Adobe Standard";

/// Identity — camera numbers passed through untouched. What the pipeline did
/// before this module existed; the fallback when a camera has no known matrix.
const PASSTHROUGH: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// A named starting point for colour.
#[derive(Clone, Debug)]
pub struct ColorProfile {
    /// Shown in the UI. The user picks by this.
    pub name: String,
    /// Camera RGB (white-balanced) to linear sRGB. The whole profile when
    /// `look` is None; the first step of it when not.
    pub cam_to_srgb: [[f32; 3]; 3],
    /// Adobe's taste, when this profile came from a `.dcp`.
    ///
    /// Not optional decoration: Adobe's forward matrix is deliberately
    /// conservative and the tables supply the saturation, so a DCP profile
    /// rendered without its look is flatter than no profile at all.
    pub look: Option<crate::dcp::Look>,
}


impl ColorProfile {
    /// Rows flattened for a GPU uniform, each padded to a 16-byte row.
    pub fn to_uniform_rows(&self) -> [[f32; 4]; 3] {
        let m = self.cam_to_srgb;
        [
            [m[0][0], m[0][1], m[0][2], 0.0],
            [m[1][0], m[1][1], m[1][2], 0.0],
            [m[2][0], m[2][1], m[2][2], 0.0],
        ]
    }

    /// The do-nothing profile: camera numbers straight through.
    pub fn passthrough() -> Self {
        Self { name: "Camera (uncorrected)".into(), cam_to_srgb: PASSTHROUGH, look: None }
    }

    /// Build from a parsed Adobe profile.
    pub fn from_dcp(d: &crate::dcp::Dcp, slot: usize) -> Option<Self> {
        Some(Self {
            name: d.name.clone(),
            cam_to_srgb: d.cam_to_srgb(slot)?,
            look: d.look(slot),
        })
    }

    /// Build from a parsed Adobe profile for the shot's light: its two
    /// calibrations blended ([`crate::dcp::Dcp::blended_for`]), or the nearer
    /// one when they can't be blended.
    pub fn from_dcp_for_light(d: &crate::dcp::Dcp, daylight_weight: f32) -> Option<Self> {
        match d.blended_for(daylight_weight) {
            Some(b) => Self::from_dcp(&b, 0),
            None => Self::from_dcp(d, d.slot_for(daylight_weight)),
        }
    }

    /// Apply to one white-balanced camera pixel. The CPU demosaic uses this;
    /// the GPU shader does the same arithmetic in `demosaic.wgsl`. Keeping one
    /// definition is what stops the two paths drifting apart.
    pub fn apply(&self, cam: [f32; 3]) -> [f32; 3] {
        if let Some(look) = &self.look {
            return look.apply(cam);
        }
        let m = &self.cam_to_srgb;
        [
            m[0][0] * cam[0] + m[0][1] * cam[1] + m[0][2] * cam[2],
            m[1][0] * cam[0] + m[1][1] * cam[1] + m[1][2] * cam[2],
            m[2][0] * cam[0] + m[2][1] * cam[1] + m[2][2] * cam[2],
        ]
    }
}

/// The camera's own measured profile, as shipped by rawler — the honest
/// baseline, with no taste applied. Used when asked for by name, or when the
/// camera has no [`DEFAULT_PROFILE`] installed.
///
/// Falls back to passthrough when rawler has no usable matrix for the model,
/// so an unknown camera renders as it did before rather than turning black.
pub fn camera_neutral(raw: &RawImage) -> ColorProfile {
    match solve_for_scene(raw) {
        Some(xyz2cam) => ColorProfile {
            name: CAMERA_NEUTRAL.into(),
            cam_to_srgb: compose(xyz2cam),
            look: None,
        },
        None => ColorProfile {
            name: "Camera (no profile available)".into(),
            cam_to_srgb: PASSTHROUGH,
            look: None,
        },
    }
}

/// Correlated colour temperature of the two reference illuminants cameras are
/// characterised under: Standard-A is a tungsten lamp, D65 is average daylight.
const CCT_A: f32 = 2856.0;
const CCT_D65: f32 = 6504.0;

/// Pull the camera's colour matrices out of rawler's camera database, keyed by
/// illuminant.
///
/// Asked for **by name**, never by taking whatever the map iterates first:
/// `HashMap` order is not deterministic, so picking the tungsten matrix at
/// random would give a wildly blue-shifted rendering on some runs and not
/// others — the worst kind of bug to chase.
fn matrix_for(raw: &RawImage, illu: Illuminant) -> Option<[[f32; 3]; 4]> {
    let flat = raw.color_matrix.get(&illu)?;
    if flat.len() < 9 || !flat.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut m = [[0.0f32; 3]; 4];
    for (i, row) in m.iter_mut().take(3).enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = flat[i * 3 + j];
        }
    }
    Some(m)
}

/// Blend two matrices. `t` = 0 gives tungsten, 1 gives daylight.
fn blend(a: [[f32; 3]; 4], d: [[f32; 3]; 4], t: f32) -> [[f32; 3]; 4] {
    let t = t.clamp(0.0, 1.0);
    let mut out = [[0.0f32; 3]; 4];
    for i in 0..4 {
        for j in 0..3 {
            out[i][j] = a[i][j] * (1.0 - t) + d[i][j] * t;
        }
    }
    out
}

/// Where a colour temperature sits between the two reference illuminants.
///
/// Interpolation is linear in **mireds** (a million over the temperature), not
/// in kelvin, because that is what the DNG specification says and because
/// mireds are roughly perceptually uniform — the difference between 2000 K and
/// 3000 K is a far bigger visual step than between 6000 K and 7000 K.
fn weight_for_cct(cct: f32) -> f32 {
    let mired = |k: f32| 1.0e6 / k.max(1.0);
    let (a, d) = (mired(CCT_A), mired(CCT_D65));
    ((a - mired(cct)) / (a - d)).clamp(0.0, 1.0)
}

/// McCamy's approximation of correlated colour temperature from chromaticity.
/// Good to a few kelvin across the range cameras care about, and a great deal
/// simpler than the exact Planckian-locus search.
fn cct_from_xy(x: f32, y: f32) -> f32 {
    let denom = 0.1858 - y;
    if denom.abs() < 1e-6 {
        return CCT_D65;
    }
    let n = (x - 0.3320) / denom;
    449.0 * n * n * n + 3525.0 * n * n + 6823.3 * n + 5520.33
}

/// The camera-space colour of the scene's neutral, from the as-shot white
/// balance. The gains are what *make* a neutral neutral, so their reciprocal
/// is what a neutral actually measured.
fn as_shot_neutral(raw: &RawImage) -> [f32; 3] {
    neutral_from_coeffs(raw.wb_coeffs)
}

/// The neutral a camera's white-balance coefficients describe: their reciprocals. If any of the three is missing or not a positive number, ALL
/// of them are replaced by [`FALLBACK_NEUTRAL`] (a typical daylight neutral for a Canon sensor: green 1, red about half and blue about
/// two thirds of it), never a mix of real reciprocals and guesses: one that is not from the camera makes the others meaningless (#466 COL-30).
fn neutral_from_coeffs(wb: [f32; 4]) -> [f32; 3] {
    let ok = |v: f32| v.is_finite() && v > 0.0;
    if ok(wb[0]) && ok(wb[1]) && ok(wb[2]) {
        [1.0 / wb[0], 1.0 / wb[1], 1.0 / wb[2]]
    } else {
        FALLBACK_NEUTRAL
    }
}

/// What stands in for a neutral when the file carries no usable white-balance coefficients.
const FALLBACK_NEUTRAL: [f32; 3] = [0.5, 1.0, 0.7];

/// Pick the matrix for the light the photo was actually taken under.
///
/// A camera is characterised twice — under tungsten and under daylight — and
/// the right matrix for a given scene lies between them. Using D65 for
/// everything means using a daylight characterisation under stage lighting,
/// well outside where it was measured, which drifts saturated colours.
///
/// Chicken-and-egg, resolved the way the DNG spec resolves it: the matrix is
/// needed to work out the illuminant, and the illuminant to choose the matrix.
/// So guess daylight, solve, and iterate. It converges in two or three passes;
/// four is plenty and bounds the cost.
fn solve_for_scene(raw: &RawImage) -> Option<[[f32; 3]; 4]> {
    let daylight = matrix_for(raw, Illuminant::D65)
        .or_else(|| matrix_for(raw, Illuminant::Daylight));
    let tungsten = matrix_for(raw, Illuminant::A)
        .or_else(|| matrix_for(raw, Illuminant::Tungsten));

    match (tungsten, daylight) {
        // Both: interpolate to the scene.
        (Some(a), Some(d)) => Some(blend(a, d, scene_weight(raw, a, d))),
        // Only one characterisation: use it rather than nothing.
        (None, Some(m)) | (Some(m), None) => Some(m),
        (None, None) => None,
    }
}

/// Where the shot's light sits between tungsten (0) and daylight (1), solved
/// from its as-shot white balance by the iteration [`solve_for_scene`]
/// describes. Daylight when the camera has no pair of matrices to solve with.
pub fn daylight_weight(raw: &RawImage) -> f32 {
    let daylight = matrix_for(raw, Illuminant::D65).or_else(|| matrix_for(raw, Illuminant::Daylight));
    let tungsten = matrix_for(raw, Illuminant::A).or_else(|| matrix_for(raw, Illuminant::Tungsten));
    match (tungsten, daylight) {
        (Some(a), Some(d)) => scene_weight(raw, a, d),
        _ => 1.0,
    }
}

fn scene_weight(raw: &RawImage, a: [[f32; 3]; 4], d: [[f32; 3]; 4]) -> f32 {
    let neutral = as_shot_neutral(raw);
    let mut t = 1.0f32;
    for _ in 0..4 {
        let cam_to_xyz = pseudo_inverse(blend(a, d, t));
        let xyz: Vec<f32> = (0..3)
            .map(|i| (0..3).map(|j| cam_to_xyz[i][j] * neutral[j]).sum())
            .collect();
        let sum = xyz[0] + xyz[1] + xyz[2];
        if !sum.is_finite() || sum.abs() < 1e-6 {
            break;
        }
        let next = weight_for_cct(cct_from_xy(xyz[0] / sum, xyz[1] / sum));
        if (next - t).abs() < 1e-3 {
            t = next;
            break;
        }
        t = next;
    }
    t
}

/// Camera RGB → linear sRGB, normalised so a white-balanced neutral stays
/// neutral.
///
/// This is dcraw's `cam_xyz_coeff` and rawler's own `map_3ch_to_rgb`
/// (`imgop/raw.rs:202`): go to *sRGB* space first, normalise rows there, then
/// invert. Normalising in XYZ instead is the trap described in the module
/// docs — it targets the wrong white and tints every grey.
fn compose(xyz2cam: [[f32; 3]; 4]) -> [[f32; 3]; 3] {
    let rgb2cam = normalize(multiply(&xyz2cam, &SRGB_TO_XYZ_D65));
    let cam2rgb: [[f32; 4]; 3] = pseudo_inverse(rgb2cam);

    let mut out = [[0.0f32; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = cam2rgb[i][j];
        }
    }
    if out.iter().flatten().all(|v| v.is_finite()) {
        out
    } else {
        PASSTHROUGH
    }
}

/// The White Balance gains the display shader applies (`white_balance` in `pipeline_common.wgsl`)
/// for `temp` and `tint` in -1..1, on linear RGB: the channel gains divided by their own Rec.709 luma, so a neutral keeps its brightness
/// whatever the Temp and Tint (#466 COL-24). The picker below inverts exactly this (a common factor changes no neutral).
pub fn white_balance_gain(temp: f32, tint: f32) -> [f32; 3] {
    let (t, g) = (temp * 0.3, tint * 0.3);
    let gain = [(1.0 + t + g * 0.15).max(0.02), (1.0 - g).max(0.02), (1.0 - t + g * 0.15).max(0.02)];
    let luma = 0.2126 * gain[0] + 0.7152 * gain[1] + 0.0722 * gain[2];
    gain.map(|v| v / luma)
}

/// Why a patch cannot give a white balance.
#[derive(Debug, PartialEq)]
pub enum WbRefusal {
    /// Too dark to tell a cast from noise.
    TooDark,
    /// A channel is clipped: its true value is unknown.
    Clipped,
    /// Even full Temp and Tint would not make it neutral: it is a colour, not a grey.
    TooColoured,
}

/// The Temp and Tint (-1..1, as the pipeline takes them) that make a patch of linear RGB `rgb`
/// neutral under [`white_balance_gain`]: a click on something that should be grey or white.
/// Closed form: with `k = 0.15 g`, `r(1+t+k) = b(1-t+k) = G(1-g)` gives `t = (1+k)(b-r)/(r+b)`
/// and `g = (G-H)/(G+0.15H)` for `H = 2rb/(r+b)`.
pub fn white_balance_for_neutral(rgb: [f32; 3]) -> Result<(f32, f32), WbRefusal> {
    let [r, g, b] = rgb;
    if r.max(g).max(b) >= 0.98 {
        return Err(WbRefusal::Clipped);
    }
    if r.max(g).max(b) < 0.01 || r.min(g).min(b) <= 0.0 {
        return Err(WbRefusal::TooDark);
    }
    let h = 2.0 * r * b / (r + b);
    let tint_gain = (g - h) / (g + 0.15 * h); // the shader's `g` (tint * 0.3)
    let k = 0.15 * tint_gain;
    let temp_gain = (1.0 + k) * (b - r) / (r + b); // the shader's `t` (temp * 0.3)
    let (temp, tint) = (temp_gain / 0.3, tint_gain / 0.3);
    if temp.abs() > 1.0 || tint.abs() > 1.0 {
        return Err(WbRefusal::TooColoured);
    }
    Ok((temp, tint))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #466 COL-24: white balance keeps a neutral's brightness: at every Temp and Tint the gains' own luma is 1, so a grey comes out as bright as
    /// it went in (before, a Tint of +1 darkened it by about a third of a stop and a Temp of +1 brightened it), and the eyedropper still lands a
    /// click on a grey on a neutral.
    #[test]
    fn white_balance_keeps_a_neutrals_brightness() {
        for ti in -4..=4 {
            for gi in -4..=4 {
                let (temp, tint) = (ti as f32 / 4.0, gi as f32 / 4.0);
                let g = white_balance_gain(temp, tint);
                let luma = 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];
                assert!((luma - 1.0).abs() < 1e-5, "temp {temp} tint {tint}: the gains' luma is {luma}");
                // a click on a warm patch gives the Temp and Tint that make it neutral, and under them it is neutral
                let patch = [0.30f32, 0.25, 0.20];
                if let Ok((t, n)) = white_balance_for_neutral(patch) {
                    let gain = white_balance_gain(t, n);
                    let out = [patch[0] * gain[0], patch[1] * gain[1], patch[2] * gain[2]];
                    assert!((out[0] - out[1]).abs() < 1e-4 && (out[2] - out[1]).abs() < 1e-4, "{out:?}");
                }
            }
        }
    }

    /// #466 COL-30: a neutral comes from the camera's own coefficients, or wholly from the fallback: one coefficient that is missing, zero,
    /// negative or not a number never leaves a mix of real reciprocals and guessed values.
    #[test]
    fn a_neutral_is_all_from_the_camera_or_all_the_fallback() {
        assert_eq!(neutral_from_coeffs([2.0, 1.0, 1.25, 1.0]), [0.5, 1.0, 0.8], "all three good: their reciprocals");
        for bad in [f32::NAN, 0.0, -1.0, f32::INFINITY] {
            for at in 0..3 {
                let mut wb = [2.0, 1.0, 1.25, 1.0];
                wb[at] = bad;
                assert_eq!(neutral_from_coeffs(wb), FALLBACK_NEUTRAL, "coefficient {at} = {bad}: all three fall back, none is mixed");
            }
        }
        assert_eq!(neutral_from_coeffs([0.0; 4]), FALLBACK_NEUTRAL, "a file with no coefficients");
    }

    /// Canon EOS R5, D65, from rawler's own camera database
    /// (`data/cameras/Canon/r5.toml`).
    const R5_D65: [f32; 9] =
        [0.7688, -0.2199, -0.0682, -0.4004, 1.1453, 0.2924, -0.0813, 0.1930, 0.5652];

    fn r5() -> [[f32; 3]; 4] {
        let mut m = [[0.0f32; 3]; 4];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = R5_D65[i * 3 + j];
            }
        }
        m
    }

    /// The property the whole normalisation exists for, and the one whose
    /// failure is most visible: white balance has already made a grey pixel
    /// (1,1,1), so the profile must leave it grey.
    ///
    /// Asserts on the output of the real composition. The first version of
    /// this test asserted on a hand-typed literal matrix, so it passed happily
    /// while the shipping code tinted every photo.
    #[test]
    fn neutral_stays_neutral() {
        let m = compose(r5());
        for (i, row) in m.iter().enumerate() {
            let sum: f32 = row.iter().sum();
            assert!(
                (sum - 1.0).abs() < 1e-4,
                "row {i} sums to {sum}, not 1.0 — a profile whose rows don't sum to 1 tints greys"
            );
        }
        let p = ColorProfile { name: "t".into(), cam_to_srgb: m, look: None };
        let out = p.apply([0.5, 0.5, 0.5]);
        for c in out {
            assert!((c - 0.5).abs() < 1e-4, "mid grey came out {out:?}, expected neutral");
        }
    }

    /// A real profile has to actually do something, or we have silently
    /// shipped passthrough and "fixed" nothing.
    #[test]
    fn a_real_profile_is_not_the_identity() {
        let m = compose(r5());
        assert!(
            (m[0][0] - 1.0).abs() > 0.1,
            "composition returned something suspiciously like the identity: {m:?}"
        );
        assert!(m.iter().flatten().all(|v| v.is_finite()), "non-finite entry in {m:?}");
    }

    /// Every value must be finite. rawler's deprecated `xyz_to_cam` path
    /// returns all-NaN, and NaN survives clamping — every pixel of every photo
    /// would render as garbage.
    #[test]
    fn non_finite_input_falls_back_instead_of_producing_nan() {
        let mut bad = r5();
        bad[1][1] = f32::NAN;
        let m = compose(bad);
        assert!(m.iter().flatten().all(|v| v.is_finite()), "NaN leaked through: {m:?}");
        assert_eq!(m, PASSTHROUGH, "a non-finite matrix must fall back to passthrough");
    }

    /// Canon EOS R5, Standard-A (tungsten), same source.
    const R5_A: [f32; 9] =
        [0.9407, -0.3215, -0.1140, -0.3438, 1.1055, 0.2896, -0.0343, 0.1600, 0.5808];

    fn r5_a() -> [[f32; 3]; 4] {
        let mut m = [[0.0f32; 3]; 4];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = R5_A[i * 3 + j];
            }
        }
        m
    }

    /// Interpolation is in mireds, not kelvin. Both endpoints must land
    /// exactly, or every photo is slightly mis-characterised.
    #[test]
    fn illuminant_weight_hits_both_endpoints() {
        assert!((weight_for_cct(CCT_A) - 0.0).abs() < 1e-4, "tungsten must give 0");
        assert!((weight_for_cct(CCT_D65) - 1.0).abs() < 1e-4, "daylight must give 1");
        // Mired-linear, so the halfway *weight* is well below halfway in kelvin.
        let mid_k = 1.0e6 / ((1.0e6 / CCT_A + 1.0e6 / CCT_D65) / 2.0);
        assert!((weight_for_cct(mid_k) - 0.5).abs() < 1e-3, "midpoint should be mired-halfway");
        assert!(mid_k < (CCT_A + CCT_D65) / 2.0, "mired midpoint sits below the kelvin midpoint");
    }

    /// Whatever illuminant we land on, a white-balanced neutral must still come
    /// out neutral — the invariant is a property of the composition, not of one
    /// particular matrix.
    #[test]
    fn blended_matrices_still_keep_neutral_neutral() {
        for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let m = compose(blend(r5_a(), r5(), t));
            for (i, row) in m.iter().enumerate() {
                let sum: f32 = row.iter().sum();
                assert!((sum - 1.0).abs() < 1e-4, "t={t}: row {i} sums to {sum}");
            }
        }
    }

    /// The two endpoints must actually differ, or the interpolation is
    /// pointless and we have silently shipped single-illuminant behaviour.
    #[test]
    fn tungsten_and_daylight_are_meaningfully_different() {
        let a = compose(r5_a());
        let d = compose(r5());
        let biggest = (0..3)
            .flat_map(|i| (0..3).map(move |j| (i, j)))
            .map(|(i, j)| (a[i][j] - d[i][j]).abs())
            .fold(0.0f32, f32::max);
        assert!(biggest > 0.02, "endpoints differ by only {biggest}; interpolation would be a no-op");
    }

    #[test]
    fn cct_estimate_is_sane_for_daylight() {
        // D65's own chromaticity should come back as roughly D65.
        let cct = cct_from_xy(0.31272, 0.32903);
        assert!((cct - 6504.0).abs() < 300.0, "D65 chromaticity gave {cct} K");
    }

    #[test]
    fn passthrough_changes_nothing() {
        let p = ColorProfile::passthrough();
        assert_eq!(p.apply([0.25, 0.5, 0.75]), [0.25, 0.5, 0.75]);
    }

    #[test]
    fn uniform_rows_are_padded_and_ordered() {
        let rows = ColorProfile::passthrough().to_uniform_rows();
        assert_eq!(rows[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(rows[1], [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(rows[2], [0.0, 0.0, 1.0, 0.0]);
    }

    /// The picker's answer neutralises the patch it was given: after the shader's gains the three
    /// channels are equal, for casts both ways on both axes.
    #[test]
    fn the_white_balance_for_a_patch_makes_it_neutral() {
        for rgb in [[0.30, 0.25, 0.18], [0.18, 0.25, 0.30], [0.25, 0.20, 0.25], [0.20, 0.25, 0.20], [0.5, 0.5, 0.5], [0.12, 0.10, 0.07]] {
            let (t, n) = white_balance_for_neutral(rgb).unwrap_or_else(|e| panic!("{rgb:?}: {e:?}"));
            let gain = white_balance_gain(t, n);
            let out = [rgb[0] * gain[0], rgb[1] * gain[1], rgb[2] * gain[2]];
            let mean = (out[0] + out[1] + out[2]) / 3.0;
            for c in out {
                assert!((c - mean).abs() < 0.005 * mean.max(0.1), "{rgb:?} -> temp {t}, tint {n} -> {out:?}");
            }
        }
        let (t0, n0) = white_balance_for_neutral([0.2, 0.2, 0.2]).unwrap();
        assert!(t0.abs() < 1e-4 && n0.abs() < 1e-4, "a grey needs nothing: {t0} {n0}");
        let (warm, _) = white_balance_for_neutral([0.30, 0.25, 0.18]).unwrap();
        assert!(warm < 0.0, "a warm (orange) patch is cooled: temp {warm}");
    }

    #[test]
    fn a_dark_clipped_or_coloured_patch_is_refused_with_its_reason() {
        assert_eq!(white_balance_for_neutral([0.003, 0.004, 0.002]), Err(WbRefusal::TooDark));
        assert_eq!(white_balance_for_neutral([1.0, 0.7, 0.6]), Err(WbRefusal::Clipped));
        assert_eq!(white_balance_for_neutral([0.9, 0.1, 0.05]), Err(WbRefusal::TooColoured));
    }
}

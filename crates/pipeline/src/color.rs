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
//! This module implements the correction half only. Taste layers (ours) and
//! reading Adobe's DCP files are TODO #123.
//!
//! ## Two traps, both hit on the first attempt
//!
//! **`RawImage::xyz_to_cam` is vestigial in rawler 0.6.0.** It is declared
//! (`rawimage.rs:221`, marked deprecated) but never populated from the camera
//! database — the only writes are zero-initialisers. `cam_to_xyz_normalized()`
//! therefore pseudo-inverts a zero matrix, divides by zero, and returns all
//! NaN for every camera. A `!= 0.0` guard does not catch that, because NaN is
//! never equal to anything. Read `color_matrix` instead, and validate with
//! `is_finite`.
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

/// Identity — camera numbers passed through untouched. What the pipeline did
/// before this module existed; the fallback when a camera has no known matrix.
const PASSTHROUGH: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// A named starting point for colour.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorProfile {
    /// Shown in the UI. The user picks by this.
    pub name: String,
    /// Camera RGB (white-balanced) to linear sRGB.
    pub cam_to_srgb: [[f32; 3]; 3],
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
        Self { name: "Camera (uncorrected)".into(), cam_to_srgb: PASSTHROUGH }
    }

    /// Apply to one white-balanced camera pixel. The CPU demosaic uses this;
    /// the GPU shader does the same arithmetic in `demosaic.wgsl`. Keeping one
    /// definition is what stops the two paths drifting apart.
    pub fn apply(&self, cam: [f32; 3]) -> [f32; 3] {
        let m = &self.cam_to_srgb;
        [
            m[0][0] * cam[0] + m[0][1] * cam[1] + m[0][2] * cam[2],
            m[1][0] * cam[0] + m[1][1] * cam[1] + m[1][2] * cam[2],
            m[2][0] * cam[0] + m[2][1] * cam[1] + m[2][2] * cam[2],
        ]
    }
}

/// The camera's own measured profile, as shipped by rawler — the honest
/// baseline, with no taste applied. This is the default.
///
/// Falls back to passthrough when rawler has no usable matrix for the model,
/// so an unknown camera renders as it did before rather than turning black.
pub fn camera_neutral(raw: &RawImage) -> ColorProfile {
    match xyz_to_cam(raw) {
        Some(xyz2cam) => ColorProfile { name: "Camera neutral".into(), cam_to_srgb: compose(xyz2cam) },
        None => ColorProfile {
            name: "Camera (no profile available)".into(),
            cam_to_srgb: PASSTHROUGH,
        },
    }
}

/// Pull the D65 colour matrix out of rawler's camera database.
///
/// D65 is requested **by name**, never by taking whatever the map iterates
/// first: many cameras ship both a Standard-A (tungsten) and a D65 (daylight)
/// matrix, `HashMap` order is not deterministic, and picking A at random would
/// give a wildly blue-shifted rendering on some runs and not others — the
/// worst kind of bug to chase.
///
/// KNOWN LIMITATION: we always take D65 and ignore A. The correct treatment
/// interpolates between the two by the scene's actual white balance, which is
/// what the DNG spec describes and what Adobe does. Under heavy tungsten or
/// stage lighting the D65 matrix is being used well outside where it was
/// measured, so saturated colours drift. Visible but not wrong-looking — white
/// balance still neutralises greys, which is what the eye checks first.
/// Fixing it is TODO #123's dual-illuminant work.
fn xyz_to_cam(raw: &RawImage) -> Option<[[f32; 3]; 4]> {
    let flat = raw
        .color_matrix
        .get(&Illuminant::D65)
        .or_else(|| raw.color_matrix.get(&Illuminant::A))?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let p = ColorProfile { name: "t".into(), cam_to_srgb: m };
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
}

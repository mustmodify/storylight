//! What a lens profile does to one photo (#604): the numbers the display shader
//! reads, and the same maths on the CPU (so `FrameGeometry` can tell which part
//! of the image a pane needs, and tests can build and measure distorted images).
//!
//! The profile itself comes from [`crate::lensfun`]. Three corrections, all in
//! the sensor-oriented texture's own coordinates:
//!
//! - distortion: the output pixel at undistorted radius `Ru` reads the source at
//!   `Rd = Ru * g(Ru)` (lensfun's `Rd = f(Ru)`, so no inversion is needed);
//! - lateral CA: red and blue read at their own radial scale of `Ru`;
//! - vignetting: the source pixel is divided by the lens's falloff.
//!
//! Distortion and TCA radii are 1 at half the shorter side of the frame, times
//! `norm_scale` (the lens's crop factor over the camera's); vignetting radii are
//! 1 at the frame's corner (lensfun's documentation).

use crate::lensfun::{Correction, DistModel, Distortion, Tca, Vignetting};

/// Floats `LensCorrection::rows` hands the Params uniform: five vec4.
pub(crate) const LENS_FLOATS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LensCorrection {
    pub distortion: Option<Distortion>,
    pub tca: Option<Tca>,
    pub vignetting: Option<Vignetting>,
    /// Lens crop factor over camera crop factor: 1 on the body the lens was
    /// measured on.
    pub norm_scale: f32,
    /// At least 1: how far the corrected picture is enlarged about its centre so
    /// no output pixel reads past the source's edge (pincushion corrections would
    /// otherwise leave empty corners).
    pub zoom: f32,
    /// The frame's width over its height, in the texture's own orientation.
    pub aspect: f32,
}

impl LensCorrection {
    /// The correction `c` makes on a camera of `camera_crop` with a lens measured
    /// at `lens_crop`, for a frame `aspect` (width over height, sensor-oriented).
    /// None when the profile has nothing to apply.
    pub fn new(c: &Correction, lens_crop: f32, camera_crop: f32, aspect: f32) -> Option<Self> {
        if c.distortion.is_none() && c.tca.is_none() && c.vignetting.is_none() {
            return None;
        }
        let mut out = LensCorrection {
            distortion: c.distortion,
            tca: c.tca,
            vignetting: c.vignetting,
            norm_scale: if lens_crop > 0.0 && camera_crop > 0.0 { lens_crop / camera_crop } else { 1.0 },
            zoom: 1.0,
            aspect: aspect.max(1e-3),
        };
        out.zoom = out.fit_zoom();
        Some(out)
    }

    /// The smallest zoom >= 1 at which every point of the frame's border reads
    /// inside the source.
    fn fit_zoom(&self) -> f32 {
        let Some(_) = self.distortion else { return 1.0 };
        let inside = |zoom: f32| {
            let probe = LensCorrection { zoom, ..*self };
            let steps = 64;
            (0..=steps).all(|i| {
                let t = i as f32 / steps as f32;
                [[t, 0.0], [t, 1.0], [0.0, t], [1.0, t]].iter().all(|&uv| {
                    let s = probe.source_uv(uv);
                    s.iter().all(|v| (-1e-4..=1.0 + 1e-4).contains(v))
                })
            })
        };
        if inside(1.0) {
            return 1.0;
        }
        let (mut lo, mut hi) = (1.0f32, 4.0f32);
        if !inside(hi) {
            return hi;
        }
        for _ in 0..30 {
            let mid = 0.5 * (lo + hi);
            if inside(mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    }

    /// Normalised-radius vector of a texture coordinate: (0, 0) at the centre, 1
    /// at half the shorter side.
    fn norm_of(&self, uv: [f32; 2]) -> [f32; 2] {
        // Texture units to half-shorter-side units: the shorter side spans 1 and
        // the longer `aspect` (or its inverse) of it, so the shorter is exactly 2.
        let (sx, sy) = if self.aspect >= 1.0 { (self.aspect, 1.0) } else { (1.0, 1.0 / self.aspect) };
        [(uv[0] - 0.5) * sx * 2.0 * self.norm_scale, (uv[1] - 0.5) * sy * 2.0 * self.norm_scale]
    }

    fn uv_of(&self, n: [f32; 2]) -> [f32; 2] {
        let (sx, sy) = if self.aspect >= 1.0 { (self.aspect, 1.0) } else { (1.0, 1.0 / self.aspect) };
        [0.5 + n[0] / (sx * 2.0 * self.norm_scale), 0.5 + n[1] / (sy * 2.0 * self.norm_scale)]
    }

    /// Where the green channel of the output pixel at texture coordinate `uv`
    /// reads the source.
    pub fn source_uv(&self, uv: [f32; 2]) -> [f32; 2] {
        self.read_at(uv, None)
    }

    /// Where the red (`Some(true)`) or blue (`Some(false)`) channel reads.
    pub fn source_uv_channel(&self, uv: [f32; 2], red: bool) -> [f32; 2] {
        self.read_at(uv, Some(red))
    }

    fn read_at(&self, uv: [f32; 2], channel: Option<bool>) -> [f32; 2] {
        let n = self.norm_of(uv);
        let z = self.zoom.max(1e-3);
        let mut nu = [n[0] / z, n[1] / z];
        if let (Some(t), Some(red)) = (&self.tca, channel) {
            let r = nu[0].hypot(nu[1]);
            let [v, c, b] = if red { t.red } else { t.blue };
            let s = v + c * r + b * r * r;
            nu = [nu[0] * s, nu[1] * s];
        }
        if let Some(d) = &self.distortion {
            let r = nu[0].hypot(nu[1]);
            let g = distortion_gain(d, r);
            nu = [nu[0] * g, nu[1] * g];
        }
        self.uv_of(nu)
    }

    /// The factor the source pixel read at texture coordinate `src` is multiplied
    /// by to undo the lens's falloff.
    pub fn vignette_gain(&self, src: [f32; 2]) -> f32 {
        let Some(v) = &self.vignetting else { return 1.0 };
        let (sx, sy) = if self.aspect >= 1.0 { (self.aspect, 1.0) } else { (1.0, 1.0 / self.aspect) };
        let (dx, dy) = ((src[0] - 0.5) * sx * 2.0, (src[1] - 0.5) * sy * 2.0);
        let corner = (sx * sx + sy * sy).sqrt();
        let r2 = (dx * dx + dy * dy) / (corner * corner);
        let falloff = 1.0 + v.k[0] * r2 + v.k[1] * r2 * r2 + v.k[2] * r2 * r2 * r2;
        1.0 / falloff.max(0.05)
    }

    /// The five vec4 of the Params uniform (`lens_dist`, `lens_geom`, `lens_tca_r`,
    /// `lens_tca_b`, `lens_vig`). All zero is "no correction".
    pub(crate) fn rows(c: Option<&LensCorrection>) -> [f32; LENS_FLOATS] {
        let Some(c) = c else { return [0.0; LENS_FLOATS] };
        let (kind, k) = match &c.distortion {
            Some(d) => (
                match d.model {
                    DistModel::Poly3 => 1.0,
                    DistModel::Poly5 => 2.0,
                    DistModel::PtLens => 3.0,
                },
                d.k,
            ),
            None => (0.0, [0.0; 3]),
        };
        let (red, blue) = match &c.tca {
            Some(t) => (t.red, t.blue),
            None => ([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        };
        let vk = c.vignetting.as_ref().map_or([0.0; 3], |v| v.k);
        [
            kind, k[0], k[1], k[2],
            c.norm_scale, c.zoom, c.aspect,
            (c.tca.is_some() as u32 + 2 * c.vignetting.is_some() as u32 + 4 * c.distortion.is_some() as u32) as f32,
            red[0], red[1], red[2], 0.0,
            blue[0], blue[1], blue[2], 0.0,
            vk[0], vk[1], vk[2], 0.0,
        ]
    }
}

/// `g(R)` of `Rd = R * g(R)` for a distortion entry.
pub fn distortion_gain(d: &Distortion, r: f32) -> f32 {
    let r2 = r * r;
    match d.model {
        DistModel::Poly3 => 1.0 - d.k[0] + d.k[0] * r2,
        DistModel::Poly5 => 1.0 + d.k[0] * r2 + d.k[1] * r2 * r2,
        DistModel::PtLens => {
            let [a, b, c] = d.k;
            a * r * r2 + b * r2 + c * r + 1.0 - a - b - c
        }
    }
}

/// The undistorted radius `Ru` whose distorted radius is `rd`, by bisection
/// (the inverse of `Rd = Ru * g(Ru)` on the frame, which is monotonic there). For
/// tests that bend a straight-line picture the way a lens would.
pub fn undistorted_radius(d: &Distortion, rd: f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, 4.0f32);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if mid * distortion_gain(d, mid) < rd {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist(model: DistModel, k: [f32; 3]) -> Distortion {
        Distortion { focal: 24.0, model, k }
    }

    fn only(d: Distortion) -> LensCorrection {
        LensCorrection::new(&Correction { distortion: Some(d), ..Correction::default() }, 1.0, 1.0, 1.5).unwrap()
    }

    #[test]
    fn a_profile_with_nothing_in_it_corrects_nothing() {
        assert!(LensCorrection::new(&Correction::default(), 1.0, 1.0, 1.5).is_none());
        assert_eq!(LensCorrection::rows(None), [0.0; LENS_FLOATS]);
    }

    #[test]
    fn the_centre_reads_the_centre() {
        let c = only(dist(DistModel::PtLens, [0.02, -0.04, 0.03]));
        let s = c.source_uv([0.5, 0.5]);
        assert!((s[0] - 0.5).abs() < 1e-6 && (s[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_zero_profile_is_the_identity() {
        let c = only(dist(DistModel::PtLens, [0.0; 3]));
        assert_eq!(c.zoom, 1.0);
        for uv in [[0.1, 0.2], [0.9, 0.7], [0.0, 1.0]] {
            let s = c.source_uv(uv);
            assert!((s[0] - uv[0]).abs() < 1e-5 && (s[1] - uv[1]).abs() < 1e-5, "{uv:?} -> {s:?}");
        }
    }

    #[test]
    fn a_pincushion_correction_enlarges_the_picture_until_the_border_reads_inside() {
        // g > 1 at the corner: the output corner would read past the source.
        let c = only(dist(DistModel::Poly5, [0.08, 0.0, 0.0]));
        assert!(c.zoom > 1.0, "zoom {}", c.zoom);
        for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            for uv in [[t, 0.0], [t, 1.0], [0.0, t], [1.0, t]] {
                let s = c.source_uv(uv);
                assert!(s.iter().all(|v| (-1e-3..=1.001).contains(v)), "{uv:?} reads {s:?}");
            }
        }
        // And not more than it has to: a little less zoom reads outside.
        let tighter = LensCorrection { zoom: c.zoom * 0.99, ..c };
        let out = tighter.source_uv([1.0, 1.0]);
        assert!(out.iter().any(|v| *v > 1.0), "{out:?}");
    }

    #[test]
    fn a_barrel_correction_needs_no_enlargement() {
        let c = only(dist(DistModel::Poly5, [-0.08, 0.0, 0.0]));
        assert_eq!(c.zoom, 1.0);
    }

    #[test]
    fn undistorting_a_radius_undoes_the_lens() {
        for d in [
            dist(DistModel::Poly3, [0.03, 0.0, 0.0]),
            dist(DistModel::Poly5, [-0.06, 0.01, 0.0]),
            dist(DistModel::PtLens, [0.02, -0.04, 0.03]),
        ] {
            for ru in [0.1f32, 0.5, 1.0, 1.6] {
                let rd = ru * distortion_gain(&d, ru);
                assert!((undistorted_radius(&d, rd) - ru).abs() < 1e-4, "{:?} {ru}", d.model);
            }
        }
    }

    #[test]
    fn red_and_blue_read_at_their_own_scale_and_green_does_not() {
        let tca = Tca { focal: 24.0, red: [1.001, 0.0, 0.0], blue: [0.999, 0.0, 0.0] };
        let c = LensCorrection::new(&Correction { tca: Some(tca), ..Correction::default() }, 1.0, 1.0, 1.5).unwrap();
        let uv = [0.9, 0.8];
        let (g, r, b) = (c.source_uv(uv), c.source_uv_channel(uv, true), c.source_uv_channel(uv, false));
        assert_eq!(g, uv);
        assert!(r[0] > uv[0] && r[1] > uv[1], "red reads further out: {r:?}");
        assert!(b[0] < uv[0] && b[1] < uv[1], "blue reads further in: {b:?}");
    }

    #[test]
    fn vignetting_lifts_the_corners_more_than_the_middle() {
        let v = Vignetting { focal: 24.0, aperture: 2.8, distance: 1000.0, k: [-0.5, 0.0, 0.0] };
        let c = LensCorrection::new(&Correction { vignetting: Some(v), ..Correction::default() }, 1.0, 1.0, 1.5).unwrap();
        assert!((c.vignette_gain([0.5, 0.5]) - 1.0).abs() < 1e-6);
        // At the corner r = 1: falloff 1 - 0.5, so the gain is 2.
        assert!((c.vignette_gain([1.0, 1.0]) - 2.0).abs() < 1e-4);
        assert!(c.vignette_gain([0.75, 0.75]) > 1.0);
        assert!(c.vignette_gain([0.75, 0.75]) < c.vignette_gain([1.0, 1.0]));
    }

    #[test]
    fn a_tall_frame_has_the_same_radius_along_its_shorter_side() {
        // 2:3 portrait: half the shorter side (the width) is r = 1.
        let wide = LensCorrection::new(&Correction { distortion: Some(dist(DistModel::Poly3, [0.0, 0.0, 0.0])), ..Correction::default() }, 1.0, 1.0, 1.5).unwrap();
        let tall = LensCorrection { aspect: 1.0 / 1.5, ..wide };
        assert!((wide.norm_of([1.0, 0.5])[0] - 1.5).abs() < 1e-6);
        assert!((tall.norm_of([1.0, 0.5])[0] - 1.0).abs() < 1e-6);
        assert!((tall.norm_of([0.5, 1.0])[1] - 1.5).abs() < 1e-6);
    }

    #[test]
    fn the_uniform_rows_say_which_corrections_are_on() {
        let v = Vignetting { focal: 24.0, aperture: 2.8, distance: 1000.0, k: [-0.5, 0.1, 0.0] };
        let c = LensCorrection::new(
            &Correction { distortion: Some(dist(DistModel::PtLens, [0.01, 0.02, 0.03])), vignetting: Some(v), ..Correction::default() },
            1.0,
            1.0,
            1.5,
        )
        .unwrap();
        let rows = LensCorrection::rows(Some(&c));
        assert_eq!(&rows[0..4], &[3.0, 0.01, 0.02, 0.03]);
        assert_eq!(rows[7], 6.0, "distortion and vignetting on, TCA off");
        assert_eq!(&rows[16..19], &[-0.5, 0.1, 0.0]);
    }
}

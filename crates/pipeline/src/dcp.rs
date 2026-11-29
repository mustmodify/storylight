//! Reading Adobe DCP camera profiles.
//!
//! A `.dcp` is a TIFF container with a private magic number (0x4352), one IFD
//! and no image data. rawler's TIFF reader parses one once its magic is
//! rewritten — see the warning below — and rawler's `DngTag` enum already names
//! every tag we need, so this costs no new dependency.
//!
//! ## Why bother
//!
//! JW's whole reason: photos he edited in Lightroom must arrive looking as he
//! left them. Lightroom stores *slider positions*, chosen while looking at
//! Adobe's rendering; applied to a different starting picture they give a
//! different result. Reading the profile makes the starting picture match.
//!
//! Confirmed against his actual library before building this: **all 5,461 of
//! his sidecars name `crs:CameraProfile="Adobe Standard"`**, which is a real
//! `.dcp` file. That matters, because Lightroom's *default* profile since 2018
//! is "Adobe Color", which is **not** a DCP at all — it is an XMP Look. Had he
//! used the default, reading DCPs would not have reproduced his edits and this
//! whole approach would have been the wrong tool.
//!
//! ## ⚠ rawler refuses a DCP's magic
//!
//! `formats/tiff/reader.rs` accepts only the TIFF magic 42 (and a few camera
//! makers' own), and a DCP's is 0x4352. [`tiff_of`] reads the file into memory,
//! overwrites bytes 2..4 with `2A 00`, and parses that copy. If a rawler
//! upgrade stops that working, profile loading breaks silently, so
//! `parses_a_real_adobe_profile` exists to fail loudly instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use rawler::formats::tiff::{reader::TiffReader, GenericTiffReader, Value};
use rawler::tags::DngTag;

/// Adobe's PCS (D50) to linear sRGB.
///
/// Not a Bradford adaptation of the usual sRGB matrix. Adobe composes this from
/// a fixed four-decimal primaries seed, diagonal-normalised so that the output
/// space's own white maps to the PCS white (`dng_color_space::SetMatrixToPCS`).
/// Reproducing that exactly is what makes our render match theirs; a Bradford
/// step here would not match Adobe's output.
const PCS_D50_TO_SRGB: [[f32; 3]; 3] = [
    [3.133_616_6, -1.616_821_4, -0.490_739_7],
    [-0.978_654_7, 1.916_061_0, 0.033_512_7],
    [0.072_076_9, -0.229_065_5, 1.405_351_7],
];

/// Adobe's PCS (D50) to linear ProPhoto — the reference space the hue/sat
/// tables operate in — and back out to sRGB afterwards. Same provenance as
/// `PCS_D50_TO_SRGB`: Adobe's fixed primaries seed, diagonal-normalised.
const PCS_D50_TO_PROPHOTO: [[f32; 3]; 3] = [
    [1.345_753_0, -0.255_603_1, -0.051_024_7],
    [-0.544_426_0, 1.508_096_2, 0.020_471_8],
    [0.0, 0.0, 1.211_967_5],
];
const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.034_289_5, -0.727_308_1, -0.306_981_3],
    [-0.228_924_8, 1.231_716_6, -0.002_791_8],
    [-0.008_469_4, -0.153_326_0, 1.161_795_4],
];

/// A hue/saturation/value grid of `(hue shift in degrees, saturation scale,
/// value scale)`.
///
/// Saturation varies fastest, then hue, then value: `(v*H + h)*S + s`. Getting
/// that order wrong is a subtle wrong-colour bug rather than a crash, which is
/// why `tables_are_not_transposed` pins it against a real profile.
#[derive(Clone, Debug)]
pub struct Table {
    pub dims: [usize; 3],
    pub data: Vec<f32>,
}

impl Table {
    fn at(&self, h: usize, s: usize, v: usize) -> [f32; 3] {
        let [hd, sd, _] = self.dims;
        let i = ((v * hd + h) * sd + s) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    /// Trilinearly sample for an HSV colour: hue in [0,6), saturation and
    /// value in [0,1].
    ///
    /// Hue wraps; saturation and value clamp. The hue *shift* is interpolated
    /// **linearly**, deliberately — not around the shortest arc. Adjacent
    /// entries can be 180 degrees apart (Canon's Monochrome profile has 285
    /// such pairs), and the "obviously correct" shortest-arc wrap diverges from
    /// Lightroom exactly where it would be noticed. The DNG SDK and
    /// RawTherapee both interpolate the stored scalar.
    fn sample(&self, h: f32, s: f32, v: f32) -> [f32; 3] {
        let [hd, sd, vd] = self.dims;
        let hf = (h / 6.0).rem_euclid(1.0) * hd as f32;
        let h0 = (hf.floor() as usize) % hd;
        let h1 = (h0 + 1) % hd;
        let ht = hf - hf.floor();

        let sf = (s.clamp(0.0, 1.0)) * (sd - 1) as f32;
        let s0 = (sf.floor() as usize).min(sd.saturating_sub(1));
        let s1 = (s0 + 1).min(sd - 1);
        let st = sf - sf.floor();

        let (v0, v1, vt) = if vd <= 1 {
            (0, 0, 0.0)
        } else {
            let vf = v.clamp(0.0, 1.0) * (vd - 1) as f32;
            let a = (vf.floor() as usize).min(vd - 1);
            (a, (a + 1).min(vd - 1), vf - vf.floor())
        };

        let mut out = [0.0f32; 3];
        for (vi, vw) in [(v0, 1.0 - vt), (v1, vt)] {
            if vw == 0.0 {
                continue;
            }
            for (hi, hw) in [(h0, 1.0 - ht), (h1, ht)] {
                for (si, sw) in [(s0, 1.0 - st), (s1, st)] {
                    let w = vw * hw * sw;
                    if w == 0.0 {
                        continue;
                    }
                    let e = self.at(hi, si, vi);
                    for c in 0..3 {
                        out[c] += e[c] * w;
                    }
                }
            }
        }
        out
    }

    /// Apply to a linear ProPhoto colour.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let (h, s, v) = rgb_to_hsv(rgb);
        // A neutral has no hue to shift and no saturation to scale, and every
        // real profile has valScale == 1 at saturation 0, so it is left alone.
        if s <= 0.0 {
            return rgb;
        }
        let [hue_shift, sat_scale, val_scale] = self.sample(h, s, v);
        let h2 = (h + hue_shift / 60.0).rem_euclid(6.0);
        let s2 = (s * sat_scale).clamp(0.0, 1.0);
        let v2 = (v * val_scale).max(0.0);
        hsv_to_rgb(h2, s2, v2)
    }
}

/// Hue in [0,6), saturation and value in [0,1] — the DNG SDK's convention,
/// with value as the maximum channel.
fn rgb_to_hsv(rgb: [f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let range = max - min;
    if range <= 0.0 || max <= 0.0 {
        return (0.0, 0.0, max.max(0.0));
    }
    let h = if max == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if max == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    (h.rem_euclid(6.0), range / max, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    if s <= 0.0 {
        return [v, v, v];
    }
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// One parsed profile. Every taste field is optional and genuinely varies:
/// Adobe Standard for the R5 carries a hue/sat map and no tone curve, while its
/// Camera Matching profiles carry a tone curve and no hue/sat map.
#[derive(Clone, Debug, Default)]
pub struct Dcp {
    pub name: String,
    pub camera_model: String,
    /// Camera RGB to PCS(D50), per illuminant slot. Preferred over
    /// `color_matrix` where present: it maps in the useful direction and
    /// already carries the neutral invariant.
    pub forward_matrix: [Option<[[f32; 3]; 3]>; 2],
    /// XYZ to camera RGB, the fallback when there is no forward matrix
    /// (14 of the 4,373 profiles installed here).
    pub color_matrix: [Option<[[f32; 3]; 3]>; 2],
    pub illuminant: [Option<u16>; 2],
    /// 128-ish (x, y) points, monotonic from (0,0) to (1,1). Absent on Adobe
    /// Standard; present on the Camera Matching profiles.
    pub tone_curve: Option<Vec<[f32; 2]>>,
    /// The taste. Per illuminant slot, like the matrices — the two can differ
    /// substantially (up to 79 in the corpus), so blending the wrong one is a
    /// gross error, not a quiet one.
    pub hue_sat_map: [Option<Table>; 2],
    /// Applied after the tone curve rather than before, and always a single
    /// table regardless of illuminant.
    pub look_table: Option<Table>,
    /// EV the profile adds to the camera's baseline exposure (DNG
    /// `BaselineExposureOffset`).
    pub baseline_exposure_offset: Option<f32>,
    /// DNG `DefaultBlackRender`: 0 = auto (the renderer's default shadow
    /// lift), 1 = none.
    pub default_black_render: Option<u32>,
}

/// Colour temperature of an EXIF light source code, for the illuminants DCPs
/// are calibrated under: the DNG SDK's own list (as the SDK's `IlluminantToTemperature` has it), so a profile calibrated under any pair of
/// them is blended (#466 COL-20). The fluorescent codes (2 and 12 to 16) and "other" have no single temperature there either, and stay
/// unmapped: such a profile is not blended (its nearer slot is used).
fn illuminant_cct(code: u16) -> Option<f32> {
    Some(match code {
        17 | 3 => 2856.0,        // Standard A, tungsten
        24 => 3200.0,            // ISO studio tungsten
        23 => 5003.0,            // D50
        20 | 1 | 9 | 4 | 18 => 5503.0, // D55, daylight, fine weather, flash, Standard B
        21 | 19 | 10 => 6504.0,  // D65, Standard C, cloudy
        22 | 11 => 7504.0,       // D75, shade
        _ => return None,
    })
}

impl Dcp {
    /// This profile with its two calibrations blended for the shot's light,
    /// as the DNG spec does: the forward and colour matrices and the
    /// hue/saturation maps, interpolated linearly in mireds between the two
    /// calibration illuminants, so slot 0 of the result is the blend.
    /// `daylight_weight` is [`crate::color::daylight_weight`] (0 at Standard
    /// A, 1 at D65). None when the profile has no usable pair.
    pub fn blended_for(&self, daylight_weight: f32) -> Option<Dcp> {
        let mired = |k: f32| 1.0e6 / k;
        // The shot's light, back from the weight.
        let shot = mired(2856.0) + daylight_weight.clamp(0.0, 1.0) * (mired(6504.0) - mired(2856.0));
        let (c0, c1) = (illuminant_cct(self.illuminant[0]?)?, illuminant_cct(self.illuminant[1]?)?);
        let (m0, m1) = (mired(c0), mired(c1));
        if (m0 - m1).abs() < 1.0 {
            return None;
        }
        // Weight of slot 1, clamped to the calibrated range.
        let t = ((shot - m0) / (m1 - m0)).clamp(0.0, 1.0);
        let mix_m = |a: Option<[[f32; 3]; 3]>, b: Option<[[f32; 3]; 3]>| match (a, b) {
            (Some(a), Some(b)) => Some(std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] * (1.0 - t) + b[i][j] * t))),
            (a, b) => if t < 0.5 { a.or(b) } else { b.or(a) },
        };
        let mix_t = |a: &Option<Table>, b: &Option<Table>| match (a, b) {
            (Some(a), Some(b)) if a.dims == b.dims => Some(Table {
                dims: a.dims,
                data: a.data.iter().zip(&b.data).map(|(x, y)| x * (1.0 - t) + y * t).collect(),
            }),
            (a, b) => if t < 0.5 { a.clone().or(b.clone()) } else { b.clone().or(a.clone()) },
        };
        let fm = mix_m(self.forward_matrix[0], self.forward_matrix[1]);
        let cm = mix_m(self.color_matrix[0], self.color_matrix[1]);
        let hsm = mix_t(&self.hue_sat_map[0], &self.hue_sat_map[1]);
        let nearer = if t < 0.5 { self.illuminant[0] } else { self.illuminant[1] };
        Some(Dcp {
            forward_matrix: [fm, fm],
            color_matrix: [cm, cm],
            hue_sat_map: [hsm.clone(), hsm],
            illuminant: [nearer, nearer],
            ..self.clone()
        })
    }

    /// The illuminant slot nearer the shot's light, given its daylight weight
    /// (0 = tungsten, 1 = daylight; [`crate::color::daylight_weight`]). Slot
    /// order varies by profile, so it is read from the calibration
    /// illuminants rather than assumed. The fallback when [`Dcp::blended_for`]
    /// can't blend.
    pub fn slot_for(&self, daylight_weight: f32) -> usize {
        // Both calibration illuminants have a temperature: the slot nearer the shot's light, in mireds (a tie goes to the cooler one, so a
        // weight of 0.5 stays on daylight as it always has). #466 COL-20: this used to know only Standard A and Tungsten as "warm".
        let ccts = (self.illuminant[0].and_then(illuminant_cct), self.illuminant[1].and_then(illuminant_cct));
        if let (Some(c0), Some(c1)) = ccts {
            if c0 == c1 {
                return 0; // the same light twice: nothing to choose
            }
            let mired = |k: f32| 1.0e6 / k;
            let shot = mired(2856.0) + daylight_weight.clamp(0.0, 1.0) * (mired(6504.0) - mired(2856.0));
            let (d0, d1) = ((shot - mired(c0)).abs(), (shot - mired(c1)).abs());
            let tied = (d0 - d1).abs() < 0.01; // a hair of a mired: the midpoint, whatever the rounding
            return if tied { usize::from(c0 < c1) } else if d0 < d1 { 0 } else { 1 };
        }
        // EXIF light sources: 17 Standard A and 3 Tungsten are the warm end.
        let warm = |s: usize| matches!(self.illuminant[s], Some(17) | Some(3));
        let (tungsten, daylight) = match (warm(0), warm(1)) {
            (true, false) => (0, 1),
            (false, true) => (1, 0),
            _ => return 0,
        };
        if daylight_weight >= 0.5 { daylight } else { tungsten }
    }

    /// Camera RGB (already white-balanced) to linear sRGB.
    ///
    /// The forward-matrix route, as the DNG SDK does it:
    /// `CameraToPCS = FM * inv(diag(referenceWhite)) * inv(AB*CC)`. With
    /// AnalogBalance and CameraCalibration at identity — true for every Canon
    /// profile here — and with our pipeline's white balance having already
    /// mapped the scene neutral to (1,1,1), both inverses collapse to identity
    /// and this is simply `FM` followed by PCS→sRGB.
    ///
    /// **No chromatic adaptation.** Adobe performs none on this route; the DNG
    /// spec recommends Bradford only for the *no*-forward-matrix path. Adding
    /// one here is a small error that is invisible in the render but makes the
    /// claim of Adobe fidelity untrue.
    pub fn cam_to_srgb(&self, slot: usize) -> Option<[[f32; 3]; 3]> {
        let fm = self.forward_matrix[slot.min(1)]?;
        let mut out = [[0.0f32; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| PCS_D50_TO_SRGB[i][k] * fm[k][j]).sum();
            }
        }
        out.iter().flatten().all(|v| v.is_finite()).then_some(out)
    }

    /// Camera RGB (white-balanced) all the way to linear sRGB, taste included.
    ///
    /// Order matters and is Adobe's: matrix to the reference space, then the
    /// hue/sat map, then the tone curve, then the look table, then out to sRGB.
    /// The tables operate on the HSV of linear ProPhoto, which is why we detour
    /// through it rather than going straight to sRGB.
    ///
    /// Without the tables this renders visibly FLAT — Adobe's forward matrix is
    /// deliberately conservative and the hue/sat map supplies the saturation
    /// (measured on the R5: scales from 1.000 to 1.634, never below 1). So a
    /// matrices-only rendering is not a smaller version of this, it is a worse
    /// one.
    pub fn render(&self, cam: [f32; 3], slot: usize) -> Option<[f32; 3]> {
        self.look(slot).map(|look| look.apply(cam))
    }

    /// Bundle this profile's taste for the render path, with the matrix steps
    /// pre-multiplied.
    pub fn look(&self, slot: usize) -> Option<Look> {
        let fm = self.forward_matrix[slot.min(1)]?;
        let mut cam_to_prophoto = [[0.0f32; 3]; 3];
        for (i, row) in cam_to_prophoto.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| PCS_D50_TO_PROPHOTO[i][k] * fm[k][j]).sum();
            }
        }
        Some(Look {
            cam_to_prophoto,
            prophoto_to_srgb: PROPHOTO_TO_SRGB,
            hue_sat_map: self.hue_sat_map[slot.min(1)]
                .clone()
                .or_else(|| self.hue_sat_map[0].clone()),
            tone_curve: self.tone_curve.clone(),
            look_table: self.look_table.clone(),
        })
    }

    pub fn has_forward_matrix(&self) -> bool {
        self.forward_matrix.iter().any(Option::is_some)
    }
}

/// Everything a DCP contributes beyond its matrix — the part that makes it
/// look like Adobe rather than like a bare matrix.
#[derive(Clone, Debug)]
pub struct Look {
    /// Camera RGB straight to the reference space, matrix and PCS step folded
    /// into one so the shader does a single multiply.
    pub cam_to_prophoto: [[f32; 3]; 3],
    pub prophoto_to_srgb: [[f32; 3]; 3],
    pub hue_sat_map: Option<Table>,
    pub tone_curve: Option<Vec<[f32; 2]>>,
    pub look_table: Option<Table>,
}

impl Look {
    /// Camera RGB (white-balanced) to linear sRGB, in Adobe's order.
    pub fn apply(&self, cam: [f32; 3]) -> [f32; 3] {
        let mut pp = mul(&self.cam_to_prophoto, cam);
        if let Some(t) = &self.hue_sat_map {
            pp = t.apply(pp);
        }
        if let Some(c) = &self.tone_curve {
            pp = [apply_curve(c, pp[0]), apply_curve(c, pp[1]), apply_curve(c, pp[2])];
        }
        if let Some(t) = &self.look_table {
            pp = t.apply(pp);
        }
        mul(&self.prophoto_to_srgb, pp)
    }
}

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Linear interpolation along the profile's tone curve, which is a sorted list
/// of (x, y) points from (0,0) to (1,1). Values above 1 are left alone rather
/// than clamped — highlight headroom is real and the display stage clamps.
fn apply_curve(curve: &[[f32; 2]], x: f32) -> f32 {
    if x <= curve[0][0] {
        return curve[0][1];
    }
    if x >= curve[curve.len() - 1][0] {
        return x;
    }
    let i = curve.partition_point(|p| p[0] < x).max(1);
    let (a, b) = (curve[i - 1], curve[i]);
    let span = b[0] - a[0];
    if span <= 0.0 {
        return a[1];
    }
    a[1] + (b[1] - a[1]) * (x - a[0]) / span
}

/// The TIFF structure of a `.dcp`: the file read into memory with its private
/// magic (`49 49 52 43`, "II" then 0x4352) rewritten to the TIFF one (`2A 00`),
/// which is the only magic rawler's reader accepts.
pub fn tiff_of(path: &Path) -> Result<GenericTiffReader> {
    let mut bytes = std::fs::read(path)?;
    if bytes.starts_with(&[0x49, 0x49, 0x52, 0x43]) {
        bytes[2..4].copy_from_slice(&[0x2A, 0x00]);
    }
    GenericTiffReader::new_with_buffer(&bytes, 0, 0, None)
        .map_err(|e| anyhow!("{} is not a readable profile: {e:?}", path.display()))
}

/// Parse a `.dcp`.
pub fn read(path: &Path) -> Result<Dcp> {
    let tiff = tiff_of(path)?;
    let ifd = tiff.root_ifd();

    let text = |tag: DngTag| -> Option<String> {
        match ifd.get_entry(tag).map(|e| &e.value) {
            Some(Value::Ascii(a)) => Some(a.strings().first()?.trim_end_matches('\0').to_string()),
            _ => None,
        }
    };
    let floats = |tag: DngTag| -> Option<Vec<f32>> {
        match ifd.get_entry(tag).map(|e| &e.value) {
            Some(Value::SRational(v)) => {
                Some(v.iter().map(|r| r.n as f32 / r.d.max(1) as f32).collect())
            }
            Some(Value::Rational(v)) => {
                Some(v.iter().map(|r| r.n as f32 / r.d.max(1) as f32).collect())
            }
            Some(Value::Float(v)) => Some(v.clone()),
            Some(Value::Double(v)) => Some(v.iter().map(|d| *d as f32).collect()),
            _ => None,
        }
    };
    let short = |tag: DngTag| -> Option<u16> {
        match ifd.get_entry(tag).map(|e| &e.value) {
            Some(Value::Short(v)) => v.first().copied(),
            Some(Value::Long(v)) => v.first().map(|x| *x as u16),
            _ => None,
        }
    };
    let mat = |tag: DngTag| -> Option<[[f32; 3]; 3]> {
        let f = floats(tag)?;
        // Eight installed profiles carry 12-element 3x4 matrices for
        // four-colour cameras (PowerShot A5, A50, G1, Pro70...). Taking the
        // first nine would silently mis-read them, so they are refused.
        if f.len() != 9 || !f.iter().all(|v| v.is_finite()) {
            return None;
        }
        let mut m = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = f[i * 3 + j];
            }
        }
        Some(m)
    };

    let longs = |tag: DngTag| -> Option<Vec<u32>> {
        match ifd.get_entry(tag).map(|e| &e.value) {
            Some(Value::Long(v)) => Some(v.clone()),
            Some(Value::Short(v)) => Some(v.iter().map(|x| *x as u32).collect()),
            _ => None,
        }
    };
    let table = |dims_tag: DngTag, data_tag: DngTag| -> Option<Table> {
        let d = longs(dims_tag)?;
        if d.len() < 3 {
            return None;
        }
        let dims = [d[0] as usize, d[1] as usize, d[2] as usize];
        // Degenerate dimensions are real — 22 installed profiles ship an
        // 8x2x1 map — so only zero is rejected, not "small".
        if dims.iter().any(|n| *n == 0) {
            return None;
        }
        let data = floats(data_tag)?;
        if data.len() != dims[0] * dims[1] * dims[2] * 3 || !data.iter().all(|v| v.is_finite()) {
            return None;
        }
        Some(Table { dims, data })
    };

    let tone_curve = floats(DngTag::ProfileToneCurve).and_then(|f| {
        (f.len() >= 4 && f.len() % 2 == 0)
            .then(|| f.chunks_exact(2).map(|c| [c[0], c[1]]).collect())
    });

    Ok(Dcp {
        name: text(DngTag::ProfileName).unwrap_or_else(|| {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        }),
        camera_model: text(DngTag::UniqueCameraModel).unwrap_or_default(),
        forward_matrix: [mat(DngTag::ForwardMatrix1), mat(DngTag::ForwardMatrix2)],
        color_matrix: [mat(DngTag::ColorMatrix1), mat(DngTag::ColorMatrix2)],
        illuminant: [short(DngTag::CalibrationIlluminant1), short(DngTag::CalibrationIlluminant2)],
        tone_curve,
        hue_sat_map: [
            table(DngTag::ProfileHueSatMapDims, DngTag::ProfileHueSatMapData1),
            table(DngTag::ProfileHueSatMapDims, DngTag::ProfileHueSatMapData2),
        ],
        look_table: table(DngTag::ProfileLookTableDims, DngTag::ProfileLookTableData),
        baseline_exposure_offset: floats(DngTag::BaselineExposureOffset).and_then(|f| f.first().copied()),
        default_black_render: longs(DngTag::DefaultBlackRender).and_then(|v| v.first().copied()),
    })
}

/// Where Adobe's profiles actually live.
///
/// Measured on this machine: the two `CameraRaw\CameraProfiles` directories
/// every guide names are **empty**, and all 4,373 profiles sit in the Lightroom
/// Classic install tree. The documented locations are searched first anyway,
/// because that is where a user's own downloaded profiles go.
pub fn search_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        out.push(PathBuf::from(pd).join("Adobe/CameraRaw/CameraProfiles"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        out.push(PathBuf::from(ad).join("Adobe/CameraRaw/CameraProfiles"));
    }
    for pf in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(p) = std::env::var_os(pf) {
            out.push(
                PathBuf::from(p).join("Adobe/Adobe Lightroom Classic/Resources/CameraProfiles"),
            );
        }
    }
    out
}

/// Every profile whose `UniqueCameraModel` matches, keyed by profile name.
///
/// Matched on the model recorded *inside* the file rather than on the filename,
/// since filenames are inconsistent across Adobe's tree.
/// Profiles available for a camera model, keyed by profile name.
///
/// This is a **cheap lookup** into a process-lifetime index. Discovering the
/// profiles is not cheap — it walks the DCP search paths and fully parses every
/// `.dcp` on the machine (JW's box has ~4,000+ with Lightroom installed) to read
/// each one's camera model. Doing that on *every* `open_image` was the bulk of a
/// ~70 s first-open freeze on 2026-08-16: the walk-and-parse-everything collided
/// with a background sharpness pass on a loaded disk and starved the open on I/O.
/// The install doesn't change during a session, so the scan runs **once** (see
/// [`index`]); [`warm_index`] runs it off the interactive path at startup so no
/// photo open ever waits on it.
pub fn for_camera(model: &str) -> HashMap<String, PathBuf> {
    let want = model.trim().to_ascii_lowercase();
    index().get(&want).cloned().unwrap_or_default()
}

/// The camera's Adobe Standard profile found directly, by the path Adobe
/// installs it at (`<search path>/Adobe Standard/<model> Adobe Standard.dcp`),
/// without the index: one file read, so the default profile never waits for
/// the startup scan of every profile (up to ~70 s cold). Checked against the
/// camera model recorded inside the file, as [`for_camera`] matches.
pub fn adobe_standard_direct(model: &str) -> Option<PathBuf> {
    let want = model.trim().to_ascii_lowercase();
    search_paths().into_iter().find_map(|dir| {
        let p = dir.join("Adobe Standard").join(format!("{} Adobe Standard.dcp", model.trim()));
        let d = read(&p).ok()?;
        (d.camera_model.trim().to_ascii_lowercase() == want).then_some(p)
    })
}

/// Like [`for_camera`], but never waits: `None` while the index is still being
/// built. A photo open uses this when no DCP profile was asked for — the pixels
/// come from the camera's own matrix then, and the index only fills the picker,
/// so the open must not wait on it (principle 4: an action is never implemented
/// by waiting on a chore).
pub fn for_camera_if_ready(model: &str) -> Option<HashMap<String, PathBuf>> {
    let want = model.trim().to_ascii_lowercase();
    INDEX.get().map(|i| i.get(&want).cloned().unwrap_or_default())
}

static INDEX: OnceLock<HashMap<String, HashMap<String, PathBuf>>> = OnceLock::new();

type Index = HashMap<String, HashMap<String, PathBuf>>;

/// The one-time index: lowercased camera model → (profile name → path). Built
/// once per process by [`build_index`], which re-reads only the profiles that
/// changed since the last launch.
fn index() -> &'static Index {
    INDEX.get_or_init(|| build_index_at(&search_paths(), CACHE_FILE.get().map(PathBuf::as_path)).0)
}

static CACHE_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Where the index is remembered between launches (#520): the app says, once, before the index is built (`local_data_dir()/dcp-index.tsv`,
/// which the tests redirect). A process that never says (a test, an example) builds the index in memory and writes no file: this crate
/// has no business knowing the per-user folder (a test that built the index would otherwise write into the real one).
pub fn set_cache_file(path: PathBuf) {
    let _ = CACHE_FILE.set(path);
}

/// What one index build cost — logged by the shell so a slow launch says why.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IndexStats {
    /// `.dcp` files found under the search paths.
    pub files: usize,
    /// How many of them had to be parsed (new or changed since the cache).
    pub parsed: usize,
    pub ms: f32,
}

static INDEX_STATS: OnceLock<IndexStats> = OnceLock::new();

/// Build the DCP index on a background thread so the first photo open finds it
/// ready instead of paying the scan on the interactive path. The thread runs
/// below-normal priority — it's a startup chore, a good neighbour to boot
/// (principle 2) — and nothing waits for it: not the window, not the intro
/// screen, and not a photo open either, unless that photo
/// was deliberately set to a DCP profile. Idempotent: [`index`]'s `OnceLock`
/// collapses a racing caller into the same single build. `on_done` gets the
/// cost, once.
pub fn warm_index(on_done: impl FnOnce(IndexStats) + Send + 'static) {
    storylight_threads::spawn_named("sl-dcp-warm", storylight_threads::Kind::Place(storylight_threads::Place::Upkeep), storylight_threads::Prio::Lower, move || {
            let _ = index();
            on_done(INDEX_STATS.get().copied().unwrap_or_default());
        })
        .ok();
}

/// One profile file as indexed: enough to skip parsing it next launch.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    mtime_ms: u64,
    size: u64,
    /// Lowercased `UniqueCameraModel`; empty for a file that did not parse
    /// (remembered, so a broken file is not re-read every launch either).
    model: String,
    name: String,
}

const CACHE_HEADER: &str = "storylight-dcp-index v1";

/// Index every `.dcp` under `roots`, reusing `cache` for files whose size and
/// modification time are unchanged, and rewriting `cache` if anything changed.
///
/// Why a cache: the profile list never changes between launches unless
/// Lightroom updates, yet the scan read and parsed every file — ~4,400 of them
/// on JW's machine, the bulk of an ~20 s cold scan. Listing the folders is
/// cheap (Windows hands back size and mtime with the listing); reading the
/// files was the cost. Now only new or changed files are read. A missing,
/// unreadable or stale cache just means a full scan, as before.
#[cfg(test)]
fn build_index(roots: &[PathBuf], cache: &Path) -> (Index, IndexStats) {
    build_index_at(roots, Some(cache))
}

/// [`build_index`] with no cache file at all when `cache` is None: everything is read, nothing is remembered or written.
fn build_index_at(roots: &[PathBuf], cache: Option<&Path>) -> (Index, IndexStats) {
    let t = std::time::Instant::now();
    let old = cache.map(load_cache).unwrap_or_default();
    let mut entries: Vec<(PathBuf, Entry)> = Vec::new();
    let mut parsed = 0usize;
    for root in roots {
        walk(root, 0, &mut |p: &Path, md: &std::fs::Metadata| {
            let mtime_ms = md
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let size = md.len();
            let entry = match old.get(p) {
                Some(e) if e.mtime_ms == mtime_ms && e.size == size => e.clone(),
                _ => {
                    parsed += 1;
                    match read(p) {
                        Ok(d) => Entry { mtime_ms, size, model: d.camera_model.trim().to_ascii_lowercase(), name: d.name },
                        // The file could not be READ (locked, a network drive that blinked): that says nothing about the profile, so it is
                        // left out of the index and the cache, and the next build reads it again (#466 COL-22). Only a file that was read
                        // and does not parse is remembered as broken.
                        Err(e) if e.downcast_ref::<std::io::Error>().is_some() => return,
                        Err(_) => Entry { mtime_ms, size, model: String::new(), name: String::new() },
                    }
                }
            };
            entries.push((p.to_path_buf(), entry));
        });
    }
    // Rewrite only when it would say something different: a file was read, or
    // one the cache knew about is gone.
    if let Some(cache) = cache.filter(|_| parsed > 0 || entries.len() != old.len()) {
        save_cache(cache, &entries);
    }
    let mut by_model: Index = HashMap::new();
    for (p, e) in &entries {
        if !e.name.is_empty() {
            by_model.entry(e.model.clone()).or_default().insert(e.name.clone(), p.clone());
        }
    }
    let stats = IndexStats { files: entries.len(), parsed, ms: t.elapsed().as_secs_f32() * 1000.0 };
    let _ = INDEX_STATS.set(stats);
    (by_model, stats)
}

/// Every `.dcp` under `dir` (to the same depth the scan always used), with the
/// metadata the directory listing already carries.
fn walk(dir: &Path, depth: usize, f: &mut impl FnMut(&Path, &std::fs::Metadata)) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            walk(&p, depth + 1, f);
        } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("dcp")) {
            if let Ok(md) = e.metadata() {
                f(&p, &md);
            }
        }
    }
}

/// Lines of `mtime_ms \t size \t model \t name \t path`, under a version
/// header. Path last, so it is the one field allowed to contain anything.
fn load_cache(cache: &Path) -> HashMap<PathBuf, Entry> {
    let Ok(text) = std::fs::read_to_string(cache) else { return HashMap::new() };
    let mut lines = text.lines();
    if lines.next() != Some(CACHE_HEADER) {
        return HashMap::new(); // another version's format: start over
    }
    lines
        .filter_map(|l| {
            let mut f = l.splitn(5, '\t');
            let mtime_ms = f.next()?.parse().ok()?;
            let size = f.next()?.parse().ok()?;
            let model = f.next()?.to_string();
            let name = f.next()?.to_string();
            let path = PathBuf::from(f.next()?);
            Some((path, Entry { mtime_ms, size, model, name }))
        })
        .collect()
}

/// Best-effort and atomic (temp + rename): a failed write only costs the next
/// launch a full scan.
fn save_cache(cache: &Path, entries: &[(PathBuf, Entry)]) {
    let mut out = String::from(CACHE_HEADER);
    out.push('\n');
    for (p, e) in entries {
        // A tab or newline in a model or name would break the line; such a
        // file is simply left out and re-read next launch.
        if [&e.model, &e.name].iter().any(|s| s.contains(['\t', '\n', '\r'])) {
            continue;
        }
        out.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", e.mtime_ms, e.size, e.model, e.name, p.display()));
    }
    if let Some(dir) = cache.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = cache.with_extension(format!("tsv.tmp.{}", std::process::id()));
    if std::fs::write(&tmp, out).is_ok() && std::fs::rename(&tmp, cache).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tungsten/daylight pair blends smoothly with the light, so two shots
    /// either side of the halfway point don't jump in colour (review of
    /// 0d74819 #4).
    #[test]
    fn calibrations_blend_with_the_light() {
        let m = |v: f32| [[v, 0.0, 0.0], [0.0, v, 0.0], [0.0, 0.0, v]];
        let table = |v: f32| Some(Table { dims: [1, 1, 1], data: vec![v, v, v] });
        let d = Dcp {
            illuminant: [Some(17), Some(21)],
            forward_matrix: [Some(m(1.0)), Some(m(2.0))],
            hue_sat_map: [table(0.0), table(10.0)],
            ..Default::default()
        };
        let at = |w: f32| {
            let b = d.blended_for(w).expect("a pair blends");
            (b.forward_matrix[0].unwrap()[0][0], b.hue_sat_map[0].as_ref().unwrap().data[0])
        };
        assert_eq!(at(0.0), (1.0, 0.0), "tungsten is the tungsten calibration");
        assert_eq!(at(1.0), (2.0, 10.0), "daylight is the daylight one");
        let (f, h) = at(0.5);
        assert!(f > 1.0 && f < 2.0 && h > 0.0 && h < 10.0, "in between: {f} {h}");
        // Continuous across the old hard switch at 0.5.
        let (a, b) = (at(0.49).0, at(0.51).0);
        assert!((b - a).abs() < 0.05, "{a} -> {b}");
    }

    /// Finds a real Adobe profile if Lightroom is installed, so the tests below
    /// can skip cleanly on a machine without one rather than fail.
    fn any_profile() -> Option<PathBuf> {
        for root in search_paths() {
            let mut found = None;
            fn walk(d: &Path, out: &mut Option<PathBuf>, depth: usize) {
                if out.is_some() || depth > 3 {
                    return;
                }
                let Ok(rd) = std::fs::read_dir(d) else { return };
                for e in rd.filter_map(|e| e.ok()) {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out, depth + 1);
                    } else if p.extension().and_then(|x| x.to_str()) == Some("dcp") {
                        *out = Some(p);
                        return;
                    }
                }
            }
            walk(&root, &mut found, 0);
            if found.is_some() {
                return found;
            }
        }
        None
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-dcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// No Lightroom, no Camera Raw: the search paths do not exist. The index is
    /// empty, built at once, and the picker offers only the camera's own
    /// profile — which is what renders the photo anyway.
    #[test]
    fn no_adobe_install_means_an_empty_index_not_an_error() {
        let d = temp_dir("none");
        let (idx, stats) = build_index(&[d.join("missing"), d.join("also-missing")], &d.join("cache.tsv"));
        assert!(idx.is_empty());
        assert_eq!((stats.files, stats.parsed), (0, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The cache: a second launch parses nothing, a changed file is re-read,
    /// a removed one drops out — and the index is the same either way.
    #[test]
    fn the_index_cache_skips_unchanged_profiles() {
        let Some(real) = any_profile() else { return };
        let d = temp_dir("cache");
        let root = d.join("profiles");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::copy(&real, root.join("a.dcp")).unwrap();
        std::fs::copy(&real, root.join("sub/b.dcp")).unwrap();
        std::fs::write(root.join("broken.dcp"), b"not a profile").unwrap();
        let cache = d.join("cache.tsv");

        let (first, s1) = build_index(&[root.clone()], &cache);
        assert_eq!((s1.files, s1.parsed), (3, 3), "first launch reads everything");
        assert!(!first.is_empty(), "the real profile is indexed");

        let (second, s2) = build_index(&[root.clone()], &cache);
        assert_eq!((s2.files, s2.parsed), (3, 0), "nothing changed, nothing read — the broken file included");
        assert_eq!(first, second);

        // Change one file (different size, so it counts even within one mtime tick).
        let mut bytes = std::fs::read(root.join("a.dcp")).unwrap();
        bytes.push(0);
        std::fs::write(root.join("a.dcp"), bytes).unwrap();
        let (_, s3) = build_index(&[root.clone()], &cache);
        assert_eq!(s3.parsed, 1, "only the changed file is re-read");

        std::fs::remove_file(root.join("sub/b.dcp")).unwrap();
        let (_, s4) = build_index(&[root.clone()], &cache);
        assert_eq!((s4.files, s4.parsed), (2, 0), "a removed file drops out");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #466 COL-22: a profile that could not be READ (here: another program holds it open) is not remembered as a broken one: once it can be
    /// read it is read, where a file that was read and does not parse stays remembered (nothing re-read).
    #[cfg(windows)]
    #[test]
    fn a_profile_that_could_not_be_read_is_not_remembered_as_broken() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = temp_dir("unreadable");
        let root = d.join("profiles");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("locked.dcp"), b"not a profile").unwrap();
        let cache = d.join("cache.tsv");
        {
            let _hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(root.join("locked.dcp")).unwrap();
            let (_, s1) = build_index(&[root.clone()], &cache);
            assert_eq!(s1.parsed, 1, "it was tried");
        }
        let (_, s2) = build_index(&[root.clone()], &cache);
        assert_eq!(s2.parsed, 1, "the failed READ was not remembered: the file is read again once it can be");
        let (_, s3) = build_index(&[root.clone()], &cache);
        assert_eq!(s3.parsed, 0, "a file that was read and does not parse IS remembered");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #466 COL-20: a profile calibrated under ANY two of the SDK's light sources is blended for the shot's light and falls back to its nearer
    /// slot by temperature, not only the Standard A and D65 pair. Five of the 4,439 profiles Adobe ships are calibrated under Flash.
    #[test]
    fn a_profile_calibrated_under_any_listed_pair_is_blended_and_picks_its_nearer_slot() {
        let id = |v: f32| [[v, 0.0, 0.0], [0.0, v, 0.0], [0.0, 0.0, v]];
        let dcp = |a: u16, b: u16| Dcp { illuminant: [Some(a), Some(b)], forward_matrix: [Some(id(1.0)), Some(id(3.0))], ..Default::default() };
        for (code, k) in [(4u16, 5503.0), (9, 5503.0), (10, 6504.0), (11, 7504.0), (18, 5503.0), (19, 6504.0), (24, 3200.0), (17, 2856.0), (21, 6504.0)] {
            assert_eq!(illuminant_cct(code), Some(k), "code {code}");
        }
        for code in [2u16, 12, 13, 14, 15, 16, 255] {
            assert_eq!(illuminant_cct(code), None, "code {code}: fluorescent and other have no single temperature");
        }
        // Flash (slot 0) and Tungsten (slot 1): daylight past the cool end keeps slot 0's matrix, tungsten slot 1's, the light between is a mix
        let flash_tungsten = dcp(4, 3);
        let at = |w: f32| flash_tungsten.blended_for(w).expect("flash and tungsten blend").forward_matrix[0].unwrap()[0][0];
        assert_eq!(at(1.0), 1.0);
        assert_eq!(at(0.0), 3.0);
        assert!(at(0.5) > 1.0 && at(0.5) < 3.0, "a mix in between: {}", at(0.5));
        assert_eq!((flash_tungsten.slot_for(1.0), flash_tungsten.slot_for(0.0)), (0, 1), "the nearer slot by temperature");
        // the pair every Canon profile has, unchanged: tungsten first, and a weight of one half stays on daylight
        let standard = dcp(17, 21);
        assert_eq!((standard.slot_for(1.0), standard.slot_for(0.0), standard.slot_for(0.5)), (1, 0, 1));
        let swapped = dcp(21, 17);
        assert_eq!((swapped.slot_for(1.0), swapped.slot_for(0.0), swapped.slot_for(0.5)), (0, 1, 0));
        // two light sources of one temperature (D65 and cloudy): nothing to blend, slot 0
        assert!(dcp(21, 10).blended_for(0.5).is_none());
        assert_eq!(dcp(21, 10).slot_for(0.0), 0);
        // fluorescent has no temperature: no blend, and the old rule (Standard A and Tungsten are the warm end) still picks the slot
        let fluorescent = dcp(2, 3);
        assert!(fluorescent.blended_for(0.5).is_none());
        assert_eq!((fluorescent.slot_for(1.0), fluorescent.slot_for(0.0)), (0, 1));
    }

    /// #520: with no cache file (a process nobody called `set_cache_file` in: every test, every example) the index is built in memory:
    /// everything is read every time and nothing is written anywhere, the per-user folder included.
    #[test]
    fn an_index_with_no_cache_file_writes_nothing() {
        let d = temp_dir("nocache");
        let root = d.join("profiles");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("broken.dcp"), b"not a profile").unwrap();
        let real_cache = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("APPDATA")).ok().map(|b| PathBuf::from(b).join("Storylight").join("dcp-index.tsv"));
        let before = real_cache.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
        for _ in 0..2 {
            let (_, s) = build_index_at(&[root.clone()], None);
            assert_eq!((s.files, s.parsed), (1, 1), "nothing is remembered, so every build reads the file");
        }
        let after = real_cache.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
        assert_eq!(before, after, "the per-user dcp-index.tsv was not touched");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no cache file appeared beside the profiles");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "...nor in the profile folder");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Measure the real install: a full scan, then a cached one. Run with
    /// `cargo test -p storylight-pipeline --lib real_index -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_index_full_then_cached() {
        let d = temp_dir("real");
        let cache = d.join("cache.tsv");
        let (a, s1) = build_index(&search_paths(), &cache);
        let (b, s2) = build_index(&search_paths(), &cache);
        eprintln!("full:   {s1:?}\ncached: {s2:?}\nmodels: {}", a.len());
        assert_eq!(a, b);
        assert_eq!(s2.parsed, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn r5_adobe_standard() -> Option<Dcp> {
        for root in search_paths() {
            let p = root.join("Adobe Standard/Canon EOS R5 Adobe Standard.dcp");
            if p.is_file() {
                return read(&p).ok();
            }
        }
        None
    }

    /// The universal invariant across all 4,373 installed profiles: value scale
    /// is exactly 1 at saturation index 0.
    ///
    /// NOT `satScale == 1` there, which is the obvious-looking assertion and is
    /// false in 28% of real look tables. Neutrality is preserved because
    /// `s * satScale` is zero when s is zero, not because satScale is one.
    #[test]
    fn value_scale_is_one_at_zero_saturation() {
        let Some(d) = r5_adobe_standard() else { return };
        for t in [d.hue_sat_map[0].as_ref(), d.look_table.as_ref()].into_iter().flatten() {
            let [h, s, v] = t.dims;
            for vi in 0..v {
                for hi in 0..h {
                    let e = t.at(hi, 0, vi);
                    assert!(
                        (e[2] - 1.0).abs() < 1e-6,
                        "dims {:?}: valScale {} at h={hi} s=0 v={vi}",
                        t.dims,
                        e[2]
                    );
                }
            }
            let _ = s;
        }
    }

    /// Sampling exactly on a grid point must return that grid point. A
    /// transposed index order still returns *a* value, so only this catches it
    /// — and the failure mode is subtly wrong colour, never a crash.
    #[test]
    fn sampling_a_grid_point_returns_that_grid_point() {
        let Some(d) = r5_adobe_standard() else { return };
        let Some(t) = d.hue_sat_map[0].as_ref() else { return };
        let [h, s, v] = t.dims;
        for (hi, si, vi) in [(0, 0, 0), (h / 3, s / 2, 0), (h - 1, s - 1, v - 1)] {
            let want = t.at(hi, si, vi);
            let hue = hi as f32 / h as f32 * 6.0;
            let sat = if s > 1 { si as f32 / (s - 1) as f32 } else { 0.0 };
            let val = if v > 1 { vi as f32 / (v - 1) as f32 } else { 0.0 };
            let got = t.sample(hue, sat, val);
            for c in 0..3 {
                assert!(
                    (got[c] - want[c]).abs() < 1e-3,
                    "grid ({hi},{si},{vi}) channel {c}: sampled {} want {} — index order is likely transposed",
                    got[c],
                    want[c]
                );
            }
        }
    }

    /// The whole point of the taste layer: it must add saturation, since
    /// Adobe's forward matrix is deliberately conservative without it.
    #[test]
    fn the_taste_layer_adds_saturation_rather_than_removing_it() {
        let Some(d) = r5_adobe_standard() else { return };
        let Some(t) = d.hue_sat_map[0].as_ref() else { return };
        let min_sat = t.data.chunks_exact(3).map(|c| c[1]).fold(f32::MAX, f32::min);
        let max_sat = t.data.chunks_exact(3).map(|c| c[1]).fold(f32::MIN, f32::max);
        assert!(min_sat >= 1.0 - 1e-6, "saturation scale dips to {min_sat}");
        assert!(max_sat > 1.2, "saturation scale only reaches {max_sat}; taste would be a no-op");
    }

    /// Through the entire chain — matrix, hue/sat map, tone curve, look table —
    /// a neutral must stay neutral. This is the one failure a user would see on
    /// every single photo.
    #[test]
    fn the_full_chain_keeps_neutral_neutral() {
        let Some(d) = r5_adobe_standard() else { return };
        for level in [0.05f32, 0.18, 0.5, 0.9] {
            let out = d.render([level, level, level], 0).expect("forward matrix");
            let spread = out.iter().fold(f32::MIN, |a, b| a.max(*b))
                - out.iter().fold(f32::MAX, |a, b| a.min(*b));
            assert!(spread < 2e-3, "neutral {level} rendered as {out:?}, spread {spread}");
        }
    }

    /// Guards the magic rewrite in [`tiff_of`]. If rawler's TIFF reader stops
    /// parsing the rewritten header, profile loading breaks silently — this
    /// makes it break loudly instead.
    #[test]
    fn parses_a_real_adobe_profile() {
        let Some(p) = any_profile() else {
            eprintln!("no Adobe profiles installed; skipping");
            return;
        };
        let d = read(&p).expect("rawler should parse a DCP despite its 0x4352 magic");
        assert!(!d.camera_model.is_empty(), "no UniqueCameraModel in {}", p.display());
        assert!(!d.name.is_empty(), "no ProfileName in {}", p.display());
        assert!(
            d.has_forward_matrix() || d.color_matrix.iter().any(Option::is_some),
            "a profile with no usable matrix at all: {}",
            p.display()
        );
    }

    /// A DCP in miniature, so the magic rewrite is tested where no Adobe
    /// profile is installed: the private magic, one IFD, two inline strings.
    #[test]
    fn a_dcp_with_adobes_private_magic_parses_without_an_adobe_install() {
        let mut b: Vec<u8> = vec![0x49, 0x49, 0x52, 0x43, 8, 0, 0, 0];
        b.extend(2u16.to_le_bytes());
        // (tag, ASCII count, inline text), in tag order: UniqueCameraModel, ProfileName.
        for (tag, count, text) in [(50708u16, 3u32, *b"R5\0\0"), (50936, 4, *b"Std\0")] {
            b.extend(tag.to_le_bytes());
            b.extend(2u16.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(text);
        }
        b.extend(0u32.to_le_bytes());
        let dir = temp_dir("magic");
        let p = dir.join("Tiny.dcp");
        std::fs::write(&p, &b).unwrap();
        let d = read(&p);
        std::fs::remove_dir_all(&dir).ok();
        let d = d.expect("a DCP's private magic must not stop it parsing");
        assert_eq!((d.camera_model.as_str(), d.name.as_str()), ("R5", "Std"));
    }

    /// The composed matrix must keep a white-balanced neutral neutral, or every
    /// photo takes a colour cast. Checked on real profiles, not a literal.
    #[test]
    fn composed_profile_keeps_neutral_neutral() {
        let Some(p) = any_profile() else { return };
        let d = read(&p).expect("parse");
        let Some(m) = d.cam_to_srgb(0) else { return };
        for (i, row) in m.iter().enumerate() {
            let sum: f32 = row.iter().sum();
            assert!(
                (sum - 1.0).abs() < 2e-2,
                "{}: row {i} sums to {sum}; a neutral would come out tinted",
                p.display()
            );
        }
    }
}

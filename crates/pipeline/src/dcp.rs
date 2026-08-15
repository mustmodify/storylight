//! Reading Adobe DCP camera profiles.
//!
//! A `.dcp` is a TIFF container with a private magic number (0x4352), one IFD
//! and no image data. rawler's TIFF reader parses one as-is — see the warning
//! below — and rawler's `DngTag` enum already names every tag we need, so this
//! costs no new dependency.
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
//! ## ⚠ This depends on a commented-out line in rawler
//!
//! `formats/tiff/reader.rs:131-134` reads the TIFF magic and then does *not*
//! act on it — the `return Err(...)` is commented out. That is the only reason
//! a DCP (magic 0x4352, not 42) parses. A rawler upgrade that uncomments it
//! breaks profile loading silently, so `parses_a_real_adobe_profile` exists to
//! fail loudly instead. If it ever does break, the fix is one line: read the
//! file into memory, overwrite bytes 2..4 with `2A 00`, and parse the buffer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use rawler::formats::tiff::{reader::TiffReader, GenericTiffReader, Value};
use rawler::tags::DngTag;

/// Adobe's PCS (D50) to linear sRGB.
///
/// Not a Bradford adaptation of the usual sRGB matrix. Adobe composes this from
/// a fixed four-decimal primaries seed, diagonal-normalised so that the output
/// space's own white maps to the PCS white (`dng_color_space::SetMatrixToPCS`).
/// Reproducing that exactly is what makes our render match theirs; a Bradford
/// step here is what a previous derivation got wrong.
const PCS_D50_TO_SRGB: [[f32; 3]; 3] = [
    [3.133_616_6, -1.616_821_4, -0.490_739_7],
    [-0.978_654_7, 1.916_061_0, 0.033_512_7],
    [0.072_076_9, -0.229_065_5, 1.405_351_7],
];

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
}

impl Dcp {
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

    pub fn has_forward_matrix(&self) -> bool {
        self.forward_matrix.iter().any(Option::is_some)
    }
}

/// Parse a `.dcp`.
pub fn read(path: &Path) -> Result<Dcp> {
    let mut file = std::fs::File::open(path)?;
    let tiff = GenericTiffReader::new(&mut file, 0, 0, None, &[])
        .map_err(|e| anyhow!("{} is not a readable profile: {e:?}", path.display()))?;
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
        if f.len() < 9 || !f.iter().all(|v| v.is_finite()) {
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
pub fn for_camera(model: &str) -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    let want = model.trim().to_ascii_lowercase();
    for root in search_paths() {
        collect(&root, &want, &mut found, 0);
    }
    found
}

fn collect(dir: &Path, want: &str, out: &mut HashMap<String, PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() {
            collect(&p, want, out, depth + 1);
        } else if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("dcp"))
            == Some(true)
        {
            if let Ok(d) = read(&p) {
                if d.camera_model.trim().to_ascii_lowercase() == want {
                    out.insert(d.name.clone(), p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Guards the commented-out magic check in rawler's TIFF reader. If a
    /// rawler upgrade restores it, profile loading breaks silently — this makes
    /// it break loudly instead.
    #[test]
    fn parses_a_real_adobe_profile() {
        let Some(p) = any_profile() else {
            eprintln!("no Adobe profiles installed; skipping");
            return;
        };
        let d = read(&p).expect("rawler should still parse a DCP despite its 0x4352 magic");
        assert!(!d.camera_model.is_empty(), "no UniqueCameraModel in {}", p.display());
        assert!(!d.name.is_empty(), "no ProfileName in {}", p.display());
        assert!(
            d.has_forward_matrix() || d.color_matrix.iter().any(Option::is_some),
            "a profile with no usable matrix at all: {}",
            p.display()
        );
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

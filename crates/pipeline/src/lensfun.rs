//! Reader and lens matcher for lensfun-format lens profiles (#604).
//!
//! The profiles are the user's own: a folder of lensfun `*.xml` files they
//! supply (the database is CC BY-SA 3.0, so none of it is bundled or copied into
//! this repository). This module only reads that format and answers "which
//! calibration belongs to this camera and lens, at this focal length, aperture
//! and focus distance". Applying the numbers is the display shader's job.
//!
//! The formulas are lensfun's, in its own normalised radius (r = 1 at half the
//! shorter side, scaled by the crop factor); the shader step documents how that
//! maps onto the frame.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

/// Which distortion formula the three numbers in [`Distortion::k`] belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistModel {
    /// `Rd = Rs * (1 - k1 + k1 * Rs^2)`; `k = [k1, 0, 0]`.
    Poly3,
    /// `Rd = Rs * (1 + k1 * Rs^2 + k2 * Rs^4)`; `k = [k1, k2, 0]`.
    Poly5,
    /// `Rd = Rs * (a * Rs^3 + b * Rs^2 + c * Rs + 1 - a - b - c)`; `k = [a, b, c]`.
    PtLens,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Distortion {
    pub focal: f32,
    pub model: DistModel,
    pub k: [f32; 3],
}

/// Lateral chromatic aberration as a per-channel radial scale
/// `Rd = Rs * (v + c * Rs + b * Rs^2)`, red and blue against green.
/// lensfun's `linear` model (`kr`, `kb`) is stored as `v` with `c = b = 0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tca {
    pub focal: f32,
    /// `[v, c, b]` for the red channel.
    pub red: [f32; 3],
    /// `[v, c, b]` for the blue channel.
    pub blue: [f32; 3],
}

/// lensfun's `pa` vignetting: gain `1 + k1 * r^2 + k2 * r^4 + k3 * r^6`
/// at the aperture and focus distance it was measured at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vignetting {
    pub focal: f32,
    pub aperture: f32,
    pub distance: f32,
    pub k: [f32; 3],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lens {
    pub maker: String,
    pub model: String,
    pub mounts: Vec<String>,
    pub crop: f32,
    /// Each list is sorted by focal length.
    pub distortion: Vec<Distortion>,
    pub tca: Vec<Tca>,
    pub vignetting: Vec<Vignetting>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Camera {
    pub maker: String,
    pub model: String,
    pub mount: String,
    pub crop: f32,
}

/// Every profile found in a database folder.
#[derive(Debug, Clone, Default)]
pub struct LensDb {
    cameras: Vec<Camera>,
    lenses: Vec<Lens>,
    /// Mount name -> the other mounts a body of that mount takes lenses of
    /// (a Canon RF body on an EF adapter).
    compat: HashMap<String, Vec<String>>,
}

/// The correction a photo's lens gets on its camera body: what the Viewport turns
/// into shader rows once it knows the picture's shape ([`crate::lens::LensCorrection`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LensProfile {
    pub correction: Correction,
    pub lens_crop: f32,
    pub camera_crop: f32,
}

/// What a lens does at one focal length, aperture and focus distance.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Correction {
    pub distortion: Option<Distortion>,
    pub tca: Option<Tca>,
    pub vignetting: Option<Vignetting>,
}

impl LensDb {
    /// Read one lensfun XML document.
    pub fn parse(xml: &str) -> Result<LensDb> {
        parse_xml(xml)
    }

    /// Read every `*.xml` directly inside `dir` (lensfun ships one file per
    /// maker and mount). A file that does not parse is skipped and named in the
    /// second return value; the rest still load.
    pub fn load_dir(dir: &Path) -> Result<(LensDb, Vec<String>)> {
        // The lensfun repository keeps its files in `data/db`: pointing at the repository itself works too.
        let nested = dir.join("data").join("db");
        let dir = if nested.is_dir() { nested.as_path() } else { dir };
        let mut db = LensDb::default();
        let mut skipped = Vec::new();
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .with_context(|| format!("read {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")))
            .collect();
        files.sort();
        for path in files {
            let one = std::fs::read_to_string(&path)
                .map_err(|e| anyhow!(e))
                .and_then(|s| LensDb::parse(&s));
            match one {
                Ok(other) => db.merge(other),
                Err(e) => skipped.push(format!("{}: {e}", path.display())),
            }
        }
        Ok((db, skipped))
    }

    pub fn merge(&mut self, other: LensDb) {
        self.cameras.extend(other.cameras);
        self.lenses.extend(other.lenses);
        for (mount, more) in other.compat {
            self.compat.entry(mount).or_default().extend(more);
        }
    }

    pub fn lens_count(&self) -> usize {
        self.lenses.len()
    }

    /// The lens profile for an EXIF camera model and lens model, or `None` when
    /// the camera is not in the database or no lens of that name fits its mount
    /// and sensor size. Names compare ignoring case, spaces and punctuation, so
    /// EXIF's "RF15-35mm F2.8 L IS USM" meets lensfun's "RF 15-35mm f/2.8L IS USM".
    pub fn find_lens(&self, camera_model: &str, lens_model: &str) -> Option<&Lens> {
        self.find(camera_model, lens_model).map(|(_, lens)| lens)
    }

    /// The database's name for the lens a photo's EXIF names ("Canon RF 15-35mm f/2.8L IS USM"), when it has one.
    pub fn lens_name(&self, camera_model: &str, lens_model: &str) -> Option<String> {
        self.find_lens(camera_model, lens_model).map(|l| if l.model.starts_with(&l.maker) || l.maker.is_empty() { l.model.clone() } else { format!("{} {}", l.maker, l.model) })
    }

    /// The database's camera for an EXIF camera model, names compared as `find` compares them.
    pub fn camera_for(&self, camera_model: &str) -> Option<&Camera> {
        let cam_key = name_key(camera_model);
        // lensfun's model often repeats the maker ("Canon EOS R5") that EXIF's model drops ("EOS R5"): compare without it.
        let bare_cam = |maker: &str, k: &str| k.strip_prefix(name_key(maker).as_str()).unwrap_or(k).to_string();
        self.cameras.iter().find(|c| {
            name_key(&c.model) == cam_key
                || name_key(&format!("{} {}", c.maker, c.model)) == cam_key
                || bare_cam(&c.maker, &name_key(&c.model)) == bare_cam(&c.maker, &cam_key)
        })
    }

    /// [`LensDb::find_lens`] with the camera it was matched against (its crop factor).
    pub fn find(&self, camera_model: &str, lens_model: &str) -> Option<(&Camera, &Lens)> {
        let camera = self.camera_for(camera_model)?;
        let lens_key = name_key(lens_model);
        if lens_key.is_empty() {
            return None;
        }
        self.lenses
            .iter()
            .filter(|l| self.fits(camera, l))
            .find(|l| {
                // EXIF often drops the maker ("RF15-35mm...") that lensfun's model
                // repeats ("Canon RF 15-35mm..."), or the reverse: compare without it.
                let maker = name_key(&l.maker);
                let bare = |k: &str| k.strip_prefix(maker.as_str()).unwrap_or(k).to_string();
                bare(&name_key(&l.model)) == bare(&lens_key)
            })
            .map(|lens| (camera, lens))
    }

    /// The correction for a photo: the lens matched from its EXIF camera and lens
    /// names, at its focal length and aperture. The focus distance is not in the
    /// catalog's camera facts, so vignetting takes the farthest calibrated
    /// distance (lensfun writes infinity as 1000 m).
    pub fn profile_for(&self, camera_model: &str, lens_model: &str, focal: f32, aperture: f32) -> Option<LensProfile> {
        let (camera, lens) = self.find(camera_model, lens_model)?;
        let correction = lens.at(focal, aperture, 1000.0);
        (correction.distortion.is_some() || correction.tca.is_some() || correction.vignetting.is_some())
            .then_some(LensProfile { correction, lens_crop: lens.crop, camera_crop: camera.crop })
    }

    /// Whether `lens` can be used on `camera`: its mount is the camera's, or one
    /// the camera's mount takes through an adapter, and its calibration sensor is
    /// no smaller than the camera's.
    fn fits(&self, camera: &Camera, lens: &Lens) -> bool {
        let mount_ok = lens.mounts.iter().any(|m| {
            m == &camera.mount || self.compat.get(&camera.mount).is_some_and(|c| c.contains(m))
        });
        mount_ok && lens.crop <= camera.crop * 1.01
    }
}

impl Lens {
    /// The corrections at `focal` (mm), `aperture` (f-number) and `distance`
    /// (metres). Distortion and TCA interpolate linearly in focal length and hold
    /// the end values beyond the measured range; vignetting interpolates the same
    /// way between the two nearest focal lengths, taking at each the entry
    /// nearest in aperture and then in distance.
    pub fn at(&self, focal: f32, aperture: f32, distance: f32) -> Correction {
        Correction {
            distortion: interpolate(&self.distortion, focal, |d| d.focal, lerp_distortion),
            tca: interpolate(&self.tca, focal, |t| t.focal, lerp_tca),
            vignetting: self.vignetting_at(focal, aperture, distance),
        }
    }

    fn vignetting_at(&self, focal: f32, aperture: f32, distance: f32) -> Option<Vignetting> {
        let mut focals: Vec<f32> = self.vignetting.iter().map(|v| v.focal).collect();
        focals.dedup();
        let pick = |f: f32| {
            self.vignetting
                .iter()
                .filter(|v| v.focal == f)
                .min_by(|a, b| {
                    let key = |v: &&Vignetting| ((v.aperture - aperture).abs(), (v.distance - distance).abs());
                    key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
                })
                .copied()
        };
        let one_per_focal: Vec<Vignetting> = focals.into_iter().filter_map(pick).collect();
        interpolate(&one_per_focal, focal, |v| v.focal, |a, b, t| Vignetting {
            focal: lerp(a.focal, b.focal, t),
            aperture: lerp(a.aperture, b.aperture, t),
            distance: lerp(a.distance, b.distance, t),
            k: lerp3(a.k, b.k, t),
        })
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

/// Blend two distortion entries of the same model; between different models
/// there is no honest blend, so the nearer focal length's entry stands.
fn lerp_distortion(a: &Distortion, b: &Distortion, t: f32) -> Distortion {
    if a.model != b.model {
        return if t < 0.5 { *a } else { *b };
    }
    Distortion { focal: lerp(a.focal, b.focal, t), model: a.model, k: lerp3(a.k, b.k, t) }
}

fn lerp_tca(a: &Tca, b: &Tca, t: f32) -> Tca {
    Tca { focal: lerp(a.focal, b.focal, t), red: lerp3(a.red, b.red, t), blue: lerp3(a.blue, b.blue, t) }
}

/// `entries` sorted by `focal_of`: the entry at `focal`, blending the bracketing
/// pair and holding the end entries outside the range.
fn interpolate<T: Copy>(entries: &[T], focal: f32, focal_of: impl Fn(&T) -> f32, blend: impl Fn(&T, &T, f32) -> T) -> Option<T> {
    let first = entries.first()?;
    let last = entries.last()?;
    if focal <= focal_of(first) {
        return Some(*first);
    }
    if focal >= focal_of(last) {
        return Some(*last);
    }
    let hi = entries.iter().position(|e| focal_of(e) >= focal)?;
    let (a, b) = (&entries[hi - 1], &entries[hi]);
    let span = focal_of(b) - focal_of(a);
    let t = if span > 0.0 { (focal - focal_of(a)) / span } else { 0.0 };
    Some(blend(a, b, t))
}

/// Lower-case letters and digits only, so "f/2.8L" and "F2.8 L" compare equal.
/// The dot stays: "2.8" and "28" are different apertures.
fn name_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || *c == '.').flat_map(|c| c.to_lowercase()).collect()
}

fn parse_xml(xml: &str) -> Result<LensDb> {
    let mut reader = Reader::from_str(xml);
    let mut db = LensDb::default();
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut camera = Camera::default();
    let mut lens = Lens::default();
    let mut mount_name = String::new();
    let mut mount_compat: Vec<String> = Vec::new();
    let mut saw_root = false;

    loop {
        match reader.read_event().context("parse lensfun xml")? {
            Event::Eof => break,
            Event::Start(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if path.is_empty() {
                    if name != "lensdatabase" {
                        return Err(anyhow!("not a lensfun database: root element is <{name}>"));
                    }
                    saw_root = true;
                }
                match (path.last().map(String::as_str), name.as_str()) {
                    (Some("lensdatabase"), "camera") => camera = Camera { crop: 1.0, ..Camera::default() },
                    (Some("lensdatabase"), "lens") => lens = Lens { crop: 1.0, ..Lens::default() },
                    (Some("lensdatabase"), "mount") => {
                        mount_name.clear();
                        mount_compat.clear();
                    }
                    // A model with a lang attribute is a translation; the plain one is the name.
                    (Some("camera" | "lens"), "model") => {
                        if lang_of(&e).is_some() {
                            path.push("model-lang".into());
                            text.clear();
                            continue;
                        }
                    }
                    _ => {}
                }
                path.push(name);
                text.clear();
            }
            Event::Empty(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if path.last().map(String::as_str) == Some("calibration") {
                    calibration_entry(&name, &e, &mut lens);
                }
            }
            Event::Text(t) => text.push_str(&t.decode().context("decode text")?),
            Event::GeneralRef(r) => {
                let name = r.decode().context("decode entity")?;
                match name.as_ref() {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" => text.push('\''),
                    _ => {}
                }
            }
            Event::End(_) => {
                let Some(name) = path.pop() else { continue };
                let value = text.trim().to_string();
                let parent = path.last().map(String::as_str);
                match (parent, name.as_str()) {
                    (Some("camera"), "maker") => camera.maker = value,
                    (Some("camera"), "model") => camera.model = value,
                    (Some("camera"), "mount") => camera.mount = value,
                    (Some("camera"), "cropfactor") => camera.crop = value.parse().unwrap_or(1.0),
                    (Some("lens"), "maker") => lens.maker = value,
                    (Some("lens"), "model") => lens.model = value,
                    (Some("lens"), "mount") => lens.mounts.push(value),
                    (Some("lens"), "cropfactor") => lens.crop = value.parse().unwrap_or(1.0),
                    (Some("mount"), "name") => mount_name = value,
                    (Some("mount"), "compat") => mount_compat.push(value),
                    (Some("lensdatabase"), "camera") => db.cameras.push(std::mem::take(&mut camera)),
                    (Some("lensdatabase"), "lens") => {
                        let mut done = std::mem::take(&mut lens);
                        done.distortion.sort_by(|a, b| a.focal.total_cmp(&b.focal));
                        done.tca.sort_by(|a, b| a.focal.total_cmp(&b.focal));
                        done.vignetting.sort_by(|a, b| a.focal.total_cmp(&b.focal));
                        db.lenses.push(done);
                    }
                    (Some("lensdatabase"), "mount") if !mount_name.is_empty() => {
                        db.compat.entry(std::mem::take(&mut mount_name)).or_default().append(&mut mount_compat);
                    }
                    _ => {}
                }
                text.clear();
            }
            _ => {}
        }
    }
    if !saw_root {
        return Err(anyhow!("not a lensfun database: no <lensdatabase> element"));
    }
    Ok(db)
}

fn lang_of(e: &quick_xml::events::BytesStart) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == b"lang")
        .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

/// One `<distortion/>`, `<tca/>` or `<vignetting/>` line of a lens's calibration.
/// An entry with a missing or unknown model, or a missing number, is dropped.
fn calibration_entry(kind: &str, e: &quick_xml::events::BytesStart, lens: &mut Lens) {
    let attrs: HashMap<String, String> = e
        .attributes()
        .flatten()
        .filter_map(|a| {
            let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
            let value = a.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned();
            Some((key, value))
        })
        .collect();
    let num = |k: &str| attrs.get(k).and_then(|v| v.trim().parse::<f32>().ok());
    let model = attrs.get("model").map(String::as_str).unwrap_or("");
    let Some(focal) = num("focal") else { return };
    match (kind, model) {
        ("distortion", "poly3") => {
            if let Some(k1) = num("k1") {
                lens.distortion.push(Distortion { focal, model: DistModel::Poly3, k: [k1, 0.0, 0.0] });
            }
        }
        ("distortion", "poly5") => {
            if let (Some(k1), Some(k2)) = (num("k1"), num("k2")) {
                lens.distortion.push(Distortion { focal, model: DistModel::Poly5, k: [k1, k2, 0.0] });
            }
        }
        ("distortion", "ptlens") => {
            if let (Some(a), Some(b), Some(c)) = (num("a"), num("b"), num("c")) {
                lens.distortion.push(Distortion { focal, model: DistModel::PtLens, k: [a, b, c] });
            }
        }
        ("tca", "linear") => {
            if let (Some(kr), Some(kb)) = (num("kr"), num("kb")) {
                lens.tca.push(Tca { focal, red: [kr, 0.0, 0.0], blue: [kb, 0.0, 0.0] });
            }
        }
        ("tca", "poly3") => {
            let channel = |v: &str, c: &str, b: &str| Some([num(v)?, num(c).unwrap_or(0.0), num(b).unwrap_or(0.0)]);
            if let (Some(red), Some(blue)) = (channel("vr", "cr", "br"), channel("vb", "cb", "bb")) {
                lens.tca.push(Tca { focal, red, blue });
            }
        }
        ("vignetting", "pa") => {
            if let (Some(aperture), Some(distance), Some(k1), Some(k2), Some(k3)) =
                (num("aperture"), num("distance"), num("k1"), num("k2"), num("k3"))
            {
                lens.vignetting.push(Vignetting { focal, aperture, distance, k: [k1, k2, k3] });
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Invented numbers in lensfun's file format; nothing here comes from the
    // lensfun database.
    const XML: &str = r#"<?xml version="1.0"?>
<lensdatabase version="2">
  <mount>
    <name>Canon RF</name>
    <compat>Canon EF</compat>
  </mount>
  <mount>
    <name>Canon EF</name>
  </mount>
  <camera>
    <maker>Canon</maker>
    <model>Canon EOS R5</model>
    <model lang="de">Canon EOS R5 (de)</model>
    <mount>Canon RF</mount>
    <cropfactor>1</cropfactor>
  </camera>
  <camera>
    <maker>Canon</maker>
    <model>Canon EOS R7</model>
    <mount>Canon RF</mount>
    <cropfactor>1.6</cropfactor>
  </camera>
  <camera>
    <maker>Nikon</maker>
    <model>Nikon Z 7</model>
    <mount>Nikon Z</mount>
    <cropfactor>1</cropfactor>
  </camera>
  <lens>
    <maker>Canon</maker>
    <model>Canon RF 15-35mm f/2.8L IS USM</model>
    <model lang="en">Canon RF 15-35mm F2.8 L IS USM (en)</model>
    <mount>Canon RF</mount>
    <cropfactor>1</cropfactor>
    <calibration>
      <distortion model="ptlens" focal="35" a="0.01" b="-0.02" c="0.03"/>
      <distortion model="ptlens" focal="15" a="0.02" b="-0.04" c="0.05"/>
      <tca model="poly3" focal="15" vr="1.0004" vb="0.9998" cr="0.0001" cb="-0.0002" br="0" bb="0"/>
      <tca model="linear" focal="35" kr="1.0002" kb="0.9999"/>
      <vignetting model="pa" focal="15" aperture="2.8" distance="1000" k1="-0.5" k2="-0.2" k3="0.1"/>
      <vignetting model="pa" focal="15" aperture="8" distance="1000" k1="-0.2" k2="-0.1" k3="0.05"/>
      <vignetting model="pa" focal="35" aperture="2.8" distance="1000" k1="-0.3" k2="0" k3="0"/>
    </calibration>
  </lens>
  <lens>
    <maker>Canon</maker>
    <model>Canon EF 70-200mm f/4L IS USM</model>
    <mount>Canon EF</mount>
    <cropfactor>1.6</cropfactor>
    <calibration>
      <distortion model="poly3" focal="70" k1="0.01"/>
    </calibration>
  </lens>
  <lens>
    <maker>Canon</maker>
    <model>Canon EF 100mm f/2.8 Macro &amp; Friends</model>
    <mount>Canon EF</mount>
    <cropfactor>1</cropfactor>
    <calibration>
      <distortion model="poly5" focal="100" k1="0.004" k2="-0.001"/>
      <distortion model="poly3" focal="999"/>
      <tca model="mystery" focal="100"/>
    </calibration>
  </lens>
</lensdatabase>"#;

    fn db() -> LensDb {
        LensDb::parse(XML).unwrap()
    }

    #[test]
    fn a_lens_reads_with_its_calibration_sorted_by_focal_length() {
        let db = db();
        assert_eq!(db.lens_count(), 3);
        let lens = db.find_lens("Canon EOS R5", "Canon RF 15-35mm f/2.8L IS USM").unwrap();
        assert_eq!(lens.model, "Canon RF 15-35mm f/2.8L IS USM", "the plain model, not the lang translation");
        assert_eq!(lens.distortion.iter().map(|d| d.focal).collect::<Vec<_>>(), [15.0, 35.0]);
        assert_eq!(lens.distortion[0], Distortion { focal: 15.0, model: DistModel::PtLens, k: [0.02, -0.04, 0.05] });
        assert_eq!(lens.tca[0].red, [1.0004, 0.0001, 0.0]);
        assert_eq!(lens.tca[0].blue, [0.9998, -0.0002, 0.0]);
        assert_eq!(lens.tca[1].red, [1.0002, 0.0, 0.0], "linear TCA is a bare scale");
        assert_eq!(lens.vignetting.len(), 3);
    }

    #[test]
    fn exif_names_find_the_lens_whatever_their_spacing_and_case() {
        let db = db();
        for exif in ["RF15-35mm F2.8 L IS USM", "Canon RF15-35mm F2.8 L IS USM", "canon rf 15-35mm f/2.8l is usm"] {
            let lens = db.find_lens("Canon EOS R5", exif);
            assert!(lens.is_some(), "{exif}");
        }
        assert!(db.find_lens("Canon EOS R5", "RF15-35mm F2.8 L IS").is_none(), "a different lens");
        assert!(db.find_lens("Canon EOS R5", "").is_none());
        assert!(db.find_lens("Canon EOS R5", "RF15-35mm F28 L IS USM").is_none(), "2.8 is not 28");
    }

    /// #1117: the names as they are for JW's R5: EXIF's camera and lens as `read_exif` gives them (and the lens as the
    /// raw's bytes spell it), against the camera and lens names lensfun uses. Names only; the numbers are invented.
    #[test]
    fn an_r5_with_the_rf_15_35_finds_lensfuns_entry_by_the_real_names() {
        let db = LensDb::parse(
            r#"<lensdatabase version="2">
  <camera><maker>Canon</maker><model>Canon EOS R5</model><model lang="en">EOS R5</model><mount>Canon RF</mount><cropfactor>1</cropfactor></camera>
  <lens><maker>Canon</maker><model>Canon RF 15-35mm F2.8L IS USM</model><mount>Canon RF</mount><cropfactor>1.0</cropfactor>
    <calibration><distortion model="ptlens" focal="35" a="0.01" b="-0.02" c="0.03"/></calibration></lens>
</lensdatabase>"#,
        )
        .unwrap();
        for exif in ["RF 15-35mm F2.8L IS USM", "RF15-35mm F2.8 L IS USM"] {
            assert!(db.profile_for("EOS R5", exif, 35.0, 4.0).is_some(), "{exif}");
        }
    }

    #[test]
    fn a_camera_model_without_its_maker_finds_the_lens() {
        // Canon's EXIF model is "EOS R5"; lensfun's is "Canon EOS R5".
        let db = db();
        assert!(db.find_lens("EOS R5", "RF15-35mm F2.8 L IS USM").is_some());
        assert!(db.find_lens("EOS R99", "RF15-35mm F2.8 L IS USM").is_none());
    }

    #[test]
    fn an_entity_in_a_name_is_read() {
        let lens = db().find_lens("Canon EOS R5", "Canon EF 100mm f/2.8 Macro & Friends").cloned();
        assert!(lens.is_some());
    }

    #[test]
    fn an_ef_lens_fits_an_rf_body_through_the_adapter_but_not_a_nikon_z() {
        let db = db();
        let ef = "Canon EF 100mm f/2.8 Macro & Friends";
        assert!(db.find_lens("Canon EOS R5", ef).is_some(), "RF lists EF as compatible");
        assert!(db.find_lens("Nikon Z 7", ef).is_none());
        assert!(db.find_lens("Nikon Z 7", "Canon RF 15-35mm f/2.8L IS USM").is_none());
    }

    #[test]
    fn a_lens_measured_on_a_smaller_sensor_does_not_fit_a_bigger_one() {
        let db = db();
        assert!(db.find_lens("Canon EOS R5", "Canon EF 70-200mm f/4L IS USM").is_none(), "crop 1.6 lens, crop 1 body");
        assert!(db.find_lens("Canon EOS R7", "Canon EF 70-200mm f/4L IS USM").is_some(), "crop 1.6 body takes it");
        assert!(db.find_lens("Canon EOS R7", "Canon RF 15-35mm f/2.8L IS USM").is_some(), "a full-frame lens on a crop body");
    }

    #[test]
    fn an_unknown_camera_finds_no_lens() {
        assert!(db().find_lens("Canon EOS R99", "Canon RF 15-35mm f/2.8L IS USM").is_none());
    }

    #[test]
    fn entries_with_a_missing_number_or_an_unknown_model_are_dropped() {
        let lens = db().find_lens("Canon EOS R5", "Canon EF 100mm f/2.8 Macro & Friends").cloned().unwrap();
        assert_eq!(lens.distortion.len(), 1, "poly3 without k1 is dropped");
        assert_eq!(lens.distortion[0].model, DistModel::Poly5);
        assert!(lens.tca.is_empty(), "an unknown TCA model is dropped");
    }

    #[test]
    fn distortion_and_tca_blend_between_focal_lengths_and_hold_beyond_them() {
        let db = db();
        let lens = db.find_lens("Canon EOS R5", "Canon RF 15-35mm f/2.8L IS USM").unwrap();
        let mid = lens.at(25.0, 2.8, 1000.0).distortion.unwrap();
        assert_eq!(mid.model, DistModel::PtLens);
        for (got, want) in mid.k.iter().zip([0.015, -0.03, 0.04]) {
            assert!((got - want).abs() < 1e-6, "{got} vs {want}");
        }
        assert_eq!(lens.at(10.0, 2.8, 1000.0).distortion.unwrap().k, [0.02, -0.04, 0.05]);
        assert_eq!(lens.at(80.0, 2.8, 1000.0).distortion.unwrap().k, [0.01, -0.02, 0.03]);
        let tca = lens.at(25.0, 2.8, 1000.0).tca.unwrap();
        assert!((tca.red[0] - 1.0003).abs() < 1e-6);
        assert!((tca.blue[0] - 0.99985).abs() < 1e-6);
    }

    #[test]
    fn vignetting_takes_the_nearest_aperture_at_each_focal_length_then_blends() {
        let db = db();
        let lens = db.find_lens("Canon EOS R5", "Canon RF 15-35mm f/2.8L IS USM").unwrap();
        let wide_open = lens.at(15.0, 3.2, 1000.0).vignetting.unwrap();
        assert_eq!(wide_open.k, [-0.5, -0.2, 0.1], "f/3.2 is nearer f/2.8 than f/8");
        let stopped_down = lens.at(15.0, 11.0, 1000.0).vignetting.unwrap();
        assert_eq!(stopped_down.k, [-0.2, -0.1, 0.05]);
        let mid = lens.at(25.0, 2.8, 1000.0).vignetting.unwrap();
        assert!((mid.k[0] - (-0.4)).abs() < 1e-6, "halfway between -0.5 and -0.3: {}", mid.k[0]);
    }

    #[test]
    fn a_lens_with_no_calibration_of_a_kind_corrects_nothing_of_that_kind() {
        let db = db();
        let lens = db.find_lens("Canon EOS R7", "Canon EF 70-200mm f/4L IS USM").unwrap();
        let c = lens.at(100.0, 4.0, 10.0);
        assert!(c.distortion.is_some());
        assert!(c.tca.is_none());
        assert!(c.vignetting.is_none());
    }

    #[test]
    fn a_document_that_is_not_lensfun_is_an_error() {
        assert!(LensDb::parse("<html><body/></html>").is_err());
        assert!(LensDb::parse("").is_err());
        assert!(LensDb::parse("<lensdatabase><lens></lensdatabase>").is_err(), "unbalanced");
    }

    #[test]
    fn a_folder_loads_every_xml_and_names_the_ones_it_skipped() {
        let dir = std::env::temp_dir().join(format!("sl-lensfun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.xml"), XML).unwrap();
        std::fs::write(dir.join("b.xml"), "<nope/>").unwrap();
        std::fs::write(dir.join("notes.txt"), "not xml").unwrap();
        let (db, skipped) = LensDb::load_dir(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(db.lens_count(), 3);
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].contains("b.xml"), "{skipped:?}");
        assert!(db.find_lens("Canon EOS R5", "RF15-35mm F2.8 L IS USM").is_some());
    }

    #[test]
    fn the_repository_folder_loads_its_data_db() {
        let dir = std::env::temp_dir().join(format!("sl-lensfun-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data").join("db")).unwrap();
        std::fs::write(dir.join("data").join("db").join("a.xml"), XML).unwrap();
        let (db, _) = LensDb::load_dir(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(db.lens_count(), 3);
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        assert!(LensDb::load_dir(Path::new("C:/definitely/not/here")).is_err());
    }

    #[test]
    fn a_photos_profile_is_its_lens_at_its_focal_length_with_both_crop_factors() {
        let db = db();
        let p = db.profile_for("Canon EOS R5", "RF15-35mm F2.8 L IS USM", 25.0, 2.8).unwrap();
        assert_eq!((p.lens_crop, p.camera_crop), (1.0, 1.0));
        assert!((p.correction.distortion.unwrap().k[0] - 0.015).abs() < 1e-6, "{p:?}");
        assert!(p.correction.vignetting.is_some());
        let on_crop_body = db.profile_for("Canon EOS R7", "RF15-35mm F2.8 L IS USM", 25.0, 2.8).unwrap();
        assert_eq!((on_crop_body.lens_crop, on_crop_body.camera_crop), (1.0, 1.6));
        assert!(db.profile_for("Canon EOS R5", "RF 28-70mm F2 L USM", 50.0, 2.0).is_none(), "a lens the database lacks");
        assert!(db.profile_for("Canon EOS R99", "RF15-35mm F2.8 L IS USM", 25.0, 2.8).is_none(), "a camera it lacks");
    }

    /// A look at a real lensfun database, for whoever has one: not run by default.
    /// `STORYLIGHT_LENSFUN_DIR=<data/db> cargo test -p storylight-pipeline --lib
    /// the_real_database -- --ignored --nocapture`. Read-only; nothing is copied.
    #[test]
    #[ignore = "needs a lensfun database folder in STORYLIGHT_LENSFUN_DIR"]
    fn the_real_database_finds_the_lenses_on_an_r5() {
        let Some(dir) = std::env::var_os("STORYLIGHT_LENSFUN_DIR") else {
            eprintln!("STORYLIGHT_LENSFUN_DIR is not set");
            return;
        };
        let (db, skipped) = LensDb::load_dir(Path::new(&dir)).expect("read the folder");
        eprintln!("{} lenses, {} files skipped {skipped:?}", db.lens_count(), skipped.len());
        for exif in ["RF15-35mm F2.8 L IS USM", "RF100-500mm F4.5-7.1 L IS USM +RF2x", "RF100-500mm F4.5-7.1 L IS USM", "RF24-105mm F4 L IS USM", "EF70-200mm f/4L IS USM", "EF70-200mm f/4L USM"] {
            match db.find_lens("Canon EOS R5", exif) {
                Some(l) => eprintln!(
                    "{exif}: {} (crop {}, {} distortion, {} tca, {} vignetting)",
                    l.model, l.crop, l.distortion.len(), l.tca.len(), l.vignetting.len()
                ),
                None => eprintln!("{exif}: no match"),
            }
        }
        for l in db.lenses.iter().filter(|l| l.model.contains("70-200") && l.model.contains("4") && l.maker.contains("Canon")) {
            eprintln!("candidate: {} mounts {:?} crop {} dist {} tca {} vig {}", l.model, l.mounts, l.crop, l.distortion.len(), l.tca.len(), l.vignetting.len());
        }
    }
}

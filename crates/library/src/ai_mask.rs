//! AI masks (#151): where a model says the sky, the plants, the water, the ground or a building is,
//! as a raster the edit stores (docs/design/masking-trial.md, "A mask is an edit").
//!
//! The small semantic model (EfficientViT-Seg B1 on ADE20K) labels the picture; the classes of the
//! group asked for are summed to a soft map; the guided filter, guided by the picture at a 2048 px
//! working size, snaps that map's edges to the picture's own (leaves and twigs come out, the sky
//! between them stays in). The raster is in the EXIF-oriented picture's own space, so it lines up with
//! the pipeline's `Kind::Raster`. It is made once and stored: re-rendering never runs the model.
//!
//! What made a raster is written into [`AiRaster::source`], the model file's name, the group and the
//! refinement's numbers, so a stored mask says how it came to be.

use std::path::Path;
use std::sync::Mutex;

use image::{imageops, RgbImage};
use storylight_vision::ade20k::{group_of_class, GROUPS};
use storylight_vision::provider::{OpenOptions, Want};
use storylight_vision::refine::{work_size, Guide, Guided};
use storylight_vision::segment::{group_probs, Map, Scores, Semantic};

/// The groups a mask can select by, in the words the app and the Claude tool use.
pub const GROUP_NAMES: [&str; 6] = ["sky", "plants", "person", "water", "building", "ground"];

/// The raster is stored with its long side this many pixels (the pipeline resamples it to its own square).
pub const RASTER_LONG: u32 = 1024;

const LANDSCAPE_MODEL: &str = "efficientvit_seg_b1_ade20k_512x768.onnx";
const PORTRAIT_MODEL: &str = "efficientvit_seg_b1_ade20k_768x512.onnx";
// (The files are named for height x width of the export: the 512x768 one takes a 768-wide, 512-high picture.)

/// What the model labelled, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiRaster {
    pub w: u32,
    pub h: u32,
    /// One byte per pixel, row by row, over the EXIF-oriented picture.
    pub alpha: Vec<u8>,
    /// What made it, as text.
    pub source: String,
}

static SESSIONS: Mutex<Vec<(bool, Semantic)>> = Mutex::new(Vec::new());

/// Is `name` a group a mask can select by? The error names the choices.
pub fn check_group(name: &str) -> Result<(), String> {
    group_index(name).map(|_| ())
}

fn group_index(name: &str) -> Result<usize, String> {
    GROUPS
        .iter()
        .position(|g| g.name == name || (name == "plants" && g.name == "foliage"))
        .ok_or_else(|| format!("no group called {name:?}; the groups are {}", GROUP_NAMES.join(", ")))
}

/// The raster of `group` for the picture at `path`: decoded, oriented, labelled, refined.
pub fn make(path: &str, group: &str) -> Result<AiRaster, String> {
    let g = group_index(group)?;
    let dir = crate::subjects::models_dir()?;
    let picture = picture(path)?;
    let map = label(&dir, &picture, g)?;
    let (w, h, alpha) = refine_to_raster(&picture, &map);
    let model = if picture.width() >= picture.height() { LANDSCAPE_MODEL } else { PORTRAIT_MODEL };
    let gd = Guided::default();
    Ok(AiRaster {
        w,
        h,
        alpha,
        source: format!(
            "model={model} group={} guided radius={} eps={} work={} raster={RASTER_LONG} v1",
            GROUPS[g].name, gd.radius, gd.eps, gd.work_long
        ),
    })
}

impl AiRaster {
    /// The raster's id in the catalog: its content, so the same raster is the same row.
    pub fn id(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(&self.w.to_le_bytes());
        h.update(&self.h.to_le_bytes());
        h.update(&self.alpha);
        format!("r{}", &h.finalize().to_hex()[..20])
    }
}

/// The picture at `path` the way the masks see it: the embedded preview (or the image), upright for its
/// EXIF orientation, at most the working size on its long side.
pub fn picture(path: &str) -> Result<RgbImage, String> {
    let canon = storylight_ingest::pathkey::from_path(Path::new(path));
    let rgb = crate::guarded_decode(&canon, crate::preview_full_rgb_inner).ok_or_else(|| format!("{path} could not be decoded"))?;
    let o = storylight_ingest::orientation_of(Path::new(&canon));
    Ok(crate::subjects::upright(shrink(&rgb, Guided::default().work_long), o))
}

/// `img` with its long side at most `long`.
fn shrink(img: &RgbImage, long: u32) -> RgbImage {
    let (w, h) = work_size(img.width(), img.height(), long);
    if (w, h) == img.dimensions() {
        img.clone()
    } else {
        imageops::resize(img, w, h, imageops::FilterType::Triangle)
    }
}

/// The soft map of group `g` over `picture`, at the model's output size.
fn label(dir: &Path, picture: &RgbImage, g: usize) -> Result<Map, String> {
    let landscape = picture.width() >= picture.height();
    let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    if !sessions.iter().any(|(l, _)| *l == landscape) {
        let (file, size) = if landscape { (LANDSCAPE_MODEL, (768, 512)) } else { (PORTRAIT_MODEL, (512, 768)) };
        let s = std::panic::catch_unwind(|| Semantic::open(&dir.join(file), Want::from_env(), OpenOptions::default(), Scores::Logits, size, &[]))
            .map_err(|_| "opening the segmentation model panicked".to_string())?
            .map_err(|e| format!("opening {file}: {e}"))?;
        sessions.push((landscape, s));
    }
    let s = &mut sessions.iter_mut().find(|(l, _)| *l == landscape).expect("just opened").1;
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.run(picture)))
        .map_err(|_| "the segmentation model panicked".to_string())?
        .map_err(|e| format!("running the segmentation model: {e}"))?;
    let mut maps = group_probs(&out.scores, out.classes, out.w, out.h, s.kind, &group_of_class(), GROUPS.len());
    Ok(maps.swap_remove(g))
}

/// The labelled map snapped to the picture's edges by the guided filter and cut to a stored raster.
pub fn refine_to_raster(picture: &RgbImage, map: &Map) -> (u32, u32, Vec<u8>) {
    let guide = Guide::new(picture, Guided::default());
    let refined = guide.apply_work(&guide.coeffs(map));
    let (w, h) = work_size(picture.width(), picture.height(), RASTER_LONG);
    let small = storylight_vision::refine::resize_bilinear(&refined, w as usize, h as usize);
    let alpha = small.v.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
    (w, h, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_names_are_the_trials_and_plants_is_foliage() {
        for n in GROUP_NAMES {
            assert!(group_index(n).is_ok(), "{n}");
        }
        assert_eq!(group_index("plants"), group_index("foliage"));
        let a = AiRaster { w: 2, h: 1, alpha: vec![1, 2], source: String::new() };
        assert_eq!(a.id(), AiRaster { source: "other".into(), ..a.clone() }.id(), "the id is the raster's content");
        assert_ne!(a.id(), AiRaster { alpha: vec![1, 3], ..a.clone() }.id());
        assert!(group_index("cat").unwrap_err().contains("sky"), "the error names the choices");
        assert_eq!(GROUPS.len(), GROUP_NAMES.len());
    }

    /// A blue-over-green picture whose label has its edge a few rows low (the model's map is coarse): the
    /// raster follows the picture's edge, not the label's, and keeps the picture's shape. (The guided filter
    /// moves an edge that is near the picture's own, within its radius; a label wrong over a whole flat area
    /// it cannot fix, and the model is not asked to be.)
    #[test]
    fn the_raster_follows_the_pictures_edge_not_the_labels() {
        let (w, h) = (300u32, 200u32);
        // the picture's real sky/ground edge is at row 100
        let picture = RgbImage::from_fn(w, h, |_, y| if y < 100 { image::Rgb([90, 140, 230]) } else { image::Rgb([60, 140, 50]) });
        // the label, at the picture's size, puts the edge at row 105
        let mut map = Map::new(w as usize, h as usize, 0.0);
        for y in 0..105usize {
            for x in 0..w as usize {
                map.v[y * w as usize + x] = 1.0;
            }
        }
        let (rw, rh, alpha) = refine_to_raster(&picture, &map);
        assert_eq!((rw, rh), (300, 200), "a picture under the long side keeps its size");
        assert_eq!(alpha.len(), (rw * rh) as usize);
        let at = |x: u32, y: u32| alpha[(y * rw + x) as usize];
        assert!(at(150, 20) > 240, "sky is in: {}", at(150, 20));
        assert!(at(150, 180) < 15, "ground is out: {}", at(150, 180));
        assert!(at(150, 96) > 190, "sky just above the picture's edge is in: {}", at(150, 96));
        // the label says 255 down to row 104; the picture's edge is at 100, and the raster is pulled toward it
        assert!(at(150, 101) < 200, "ground just below the edge is drawn down from the label's full sky: {}", at(150, 101));
        assert!(at(150, 101) < at(150, 96), "and the sky above stays more selected than the ground below");
        assert!(at(150, 125) < 15, "further below it (past the filter's radius) is out: {}", at(150, 125));
    }

    #[test]
    fn a_big_picture_is_cut_to_the_stored_long_side() {
        let picture = RgbImage::from_fn(2048, 1024, |_, _| image::Rgb([100, 100, 100]));
        let map = Map::new(8, 4, 1.0);
        let (w, h, alpha) = refine_to_raster(&picture, &map);
        assert_eq!((w, h), (RASTER_LONG, 512));
        assert_eq!(alpha.len(), (w * h) as usize);
    }
}
